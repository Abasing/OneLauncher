//! Client for the OneClient report service that files bug, crash, and feedback
//! reports as GitHub issues.
//!
//! The service is a Cloudflare Worker (`onelauncher-reporter`); its endpoint is
//! baked in at build time with `ONECLIENT_REPORT_ENDPOINT`. Builds without that
//! variable report `endpoint() == None` and the UI hides the report actions.

use std::backtrace::Backtrace;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, SystemTime};

use regex::Regex;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Hard limits mirroring the service's own validation so the client rejects
/// oversized content before spending a request.
pub const MAX_TITLE_CHARS: usize = 180;
pub const MAX_DESCRIPTION_CHARS: usize = 12_000;
pub const MAX_DIAGNOSTICS_CHARS: usize = 24_000;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const PENDING_CRASH_FILE: &str = "crash-report-pending.json";
const INSTALLATION_FILE: &str = "installation.json";
/// Backtrace portion reserved in diagnostics; the rest goes to the log tail.
const MAX_BACKTRACE_CHARS: usize = 4_000;
const MAX_LOG_TAIL_CHARS: usize = 16_000;
/// Slack allowed between the recorded crash time and the crashed run's log
/// file modification time, because the panic hook keeps logging after the
/// crash record is written.
const CRASH_LOG_SLACK: Duration = Duration::from_secs(120);

/// Marker used by [`redact_secrets`] in place of matched material.
const REDACTED: &str = "[redacted]";

/// Material that must never leave the device in attached log tails. The list
/// is deliberately conservative; over-redaction of ordinary log text is
/// preferable to leaking a credential.
static SECRET_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // JSON Web Tokens: three base64url segments.
        "eyJ[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}",
        // GitHub tokens: classic and fine-grained.
        "gh[pousr]_[A-Za-z0-9]{20,}",
        "github_pat_[A-Za-z0-9_]{20,}",
        // Authorization headers.
        "(?i)bearer\\s+[A-Za-z0-9._~+/-]{8,}={0,2}",
        // Credential-bearing key/value pairs, JSON or plain.
        // Runs after the bearer pattern so `authorization: Bearer x` is
        // fully covered.
        "(?i)\"?(access_token|refresh_token|id_token|client_secret|session_token|api_key|apikey|authorization|password)\"?\\s*[:=]\\s*\"?[^\\s\"',;]{6,}\"?",
        // Long bare hexadecimal runs: session identifiers and digests.
        "\\b[0-9a-fA-F]{32,}\\b",
    ]
    .into_iter()
    .map(|pattern| Regex::new(pattern).expect("valid redaction pattern"))
    .collect()
});

/// Replaces credentials and token-like material with a marker so attached
/// diagnostics never carry secrets.
pub fn redact_secrets(text: &str) -> String {
    let mut redacted = text.to_string();
    for pattern in SECRET_PATTERNS.iter() {
        redacted = pattern.replace_all(&redacted, REDACTED).into_owned();
    }
    redacted
}

#[derive(Debug, Error)]
pub enum ReportError {
    /// The service is not baked into this build.
    #[error("report service is not configured in this build")]
    NotConfigured,
    /// The service rejected the report; the message comes from the service.
    #[error("{0}")]
    Service(String),
    #[error("could not reach the report service: {0}")]
    Network(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportKind {
    Bug,
    Crash,
    Feedback,
}

impl ReportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            ReportKind::Bug => "bug",
            ReportKind::Crash => "crash",
            ReportKind::Feedback => "feedback",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReportDraft {
    pub kind: ReportKind,
    pub title: String,
    pub description: String,
    pub diagnostics: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SubmittedReport {
    pub created: bool,
    pub already_reported: bool,
    pub issue_number: u64,
    pub issue_url: String,
    pub unique_reporters: u32,
}

/// The report endpoint baked in at build time, if it is a usable HTTPS URL.
pub fn endpoint() -> Option<&'static str> {
    static ENDPOINT: OnceLock<Option<&'static str>> = OnceLock::new();
    *ENDPOINT.get_or_init(|| validate_endpoint(option_env!("ONECLIENT_REPORT_ENDPOINT")?))
}

/// Build-time validation of the endpoint so a stray value cannot silently
/// downgrade the connection.
fn validate_endpoint(candidate: &str) -> Option<&'static str> {
    let trimmed = candidate.trim();
    if trimmed.is_empty()
        || !trimmed.starts_with("https://")
        || trimmed.len() > 200
        || trimmed.contains(char::is_whitespace)
    {
        tracing::warn!(
            "ONECLIENT_REPORT_ENDPOINT is set but not a usable HTTPS URL; report actions are disabled"
        );
        return None;
    }
    // Leak once at startup: the endpoint is fixed for the process lifetime.
    let leaked: &'static str = Box::leak(trimmed.to_string().into_boxed_str());
    Some(leaked.trim_end_matches('/'))
}

fn platform() -> &'static str {
    std::env::consts::OS
}

#[derive(Debug, Serialize)]
struct ReportBody {
    kind: &'static str,
    title: String,
    description: String,
    diagnostics: Option<String>,
    platform: &'static str,
    #[serde(rename = "appVersion")]
    app_version: String,
    #[serde(rename = "osVersion")]
    os_version: String,
    #[serde(rename = "installationId")]
    installation_id: String,
}

#[derive(Debug, Deserialize)]
struct ReportResponse {
    #[serde(default)]
    created: bool,
    #[serde(default, rename = "alreadyReported")]
    already_reported: bool,
    #[serde(default)]
    issue: Option<IssueRef>,
    #[serde(default, rename = "uniqueReporters")]
    unique_reporters: u32,
}

#[derive(Debug, Deserialize)]
struct IssueRef {
    number: u64,
    url: String,
}

#[derive(Debug, Deserialize)]
struct ErrorResponse {
    #[serde(default)]
    error: Option<String>,
}

/// Submits a report to the configured service and returns the filed issue.
pub async fn submit(
    draft: &ReportDraft,
    app_version: &str,
) -> Result<SubmittedReport, ReportError> {
    let Some(endpoint) = endpoint() else {
        return Err(ReportError::NotConfigured);
    };

    let installation_id = installation_id();
    let os_version = sysinfo::System::kernel_long_version();
    let body = ReportBody {
        kind: draft.kind.as_str(),
        title: clamp_chars(&draft.title, MAX_TITLE_CHARS),
        description: clamp_chars(&draft.description, MAX_DESCRIPTION_CHARS),
        diagnostics: draft
            .diagnostics
            .as_deref()
            .map(|text| clamp_chars(text, MAX_DIAGNOSTICS_CHARS)),
        platform: platform(),
        app_version: app_version.to_string(),
        os_version,
        installation_id,
    };

    let response = reqwest::Client::new()
        .post(format!("{endpoint}/report"))
        .timeout(REQUEST_TIMEOUT)
        .json(&body)
        .send()
        .await
        .map_err(|err| ReportError::Network(err.to_string()))?;

    let status = response.status();
    if !status.is_success() {
        let message = response
            .json::<ErrorResponse>()
            .await
            .ok()
            .and_then(|body| body.error)
            .unwrap_or_else(|| format!("the report service returned HTTP {status}"));
        return Err(ReportError::Service(message));
    }

    let parsed: ReportResponse = response
        .json()
        .await
        .map_err(|err| ReportError::Network(format!("unreadable response: {err}")))?;

    let (issue_number, issue_url) = parsed
        .issue
        .map(|issue| (issue.number, issue.url))
        .unwrap_or_default();

    Ok(SubmittedReport {
        created: parsed.created,
        already_reported: parsed.already_reported,
        issue_number,
        issue_url,
        unique_reporters: parsed.unique_reporters,
    })
}

/// Truncates to a character boundary so no multi-byte character is split.
fn clamp_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    text.chars().take(max).collect()
}

#[derive(Debug, Serialize, Deserialize)]
struct InstallationFile {
    installation_id: String,
}

/// Pseudonymous, persisted-per-install identifier used by the service to
/// suppress duplicate reports. Falls back to a per-session identifier when the
/// config directory cannot be written.
pub fn installation_id() -> String {
    let file = match oneclient_common::paths::config_dir() {
        Ok(dir) => dir.join(INSTALLATION_FILE),
        Err(_) => return Uuid::new_v4().to_string(),
    };

    if let Ok(raw) = std::fs::read_to_string(&file)
        && let Ok(parsed) = serde_json::from_str::<InstallationFile>(&raw)
        && Uuid::parse_str(&parsed.installation_id).is_ok()
    {
        return parsed.installation_id;
    }

    let id = Uuid::new_v4().to_string();
    if let Ok(raw) = serde_json::to_string_pretty(&InstallationFile {
        installation_id: id.clone(),
    }) {
        let _ = std::fs::write(&file, raw);
    }
    id
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingCrash {
    /// First line of the panic message plus its location.
    pub summary: String,
    /// Force-captured backtrace, capped.
    pub backtrace: String,
    /// Local timestamp in seconds since the Unix epoch.
    pub recorded_at: u64,
}

fn pending_crash_path() -> Option<PathBuf> {
    oneclient_common::paths::logs_dir()
        .ok()
        .map(|dir| dir.join(PENDING_CRASH_FILE))
}

fn write_pending_crash(path: &PathBuf, pending: &PendingCrash) {
    if let Ok(raw) = serde_json::to_vec(pending) {
        let _ = std::fs::write(path, raw);
    }
}

fn read_pending_crash(path: &PathBuf) -> Option<PendingCrash> {
    let raw = std::fs::read(path).ok()?;
    serde_json::from_slice(&raw).ok()
}

/// Called by the panic hook with a single-line panic summary; must never panic
/// and never block meaningfully. Failures are silent because there is nowhere
/// to report them to.
pub fn record_pending_crash(summary: &str) {
    let Some(path) = pending_crash_path() else {
        return;
    };

    let backtrace = clamp_chars(&Backtrace::force_capture().to_string(), MAX_BACKTRACE_CHARS);
    write_pending_crash(
        &path,
        &PendingCrash {
            summary: clamp_chars(summary, 300),
            backtrace,
            recorded_at: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_secs())
                .unwrap_or_default(),
        },
    );
}

/// The crash recorded by the previous run, if any. Does not clear it; callers
/// clear with [`clear_pending_crash`] after the report was handled.
pub fn read_pending_crash_report() -> Option<PendingCrash> {
    read_pending_crash(&pending_crash_path()?)
}

/// Removes the recorded crash once it was sent or explicitly dismissed.
pub fn clear_pending_crash() {
    if let Some(path) = pending_crash_path() {
        let _ = std::fs::remove_file(path);
    }
}

/// Installs a panic hook that records the crash to the logs directory before
/// the previous hook runs, so the next launch can offer to send it.
pub fn install_crash_marker_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        record_pending_crash(&panic_summary(info));
        previous(info);
    }));
}

/// Single-line panic summary: message plus `file:line`.
fn panic_summary(info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = if let Some(payload) = info.payload().downcast_ref::<&str>() {
        (*payload).to_string()
    } else if let Some(payload) = info.payload().downcast_ref::<String>() {
        payload.clone()
    } else {
        "non-string panic payload".to_string()
    };
    let location = info
        .location()
        .map(|location| format!(" (at {}:{})", location.file(), location.line()))
        .unwrap_or_default();
    let first_line = message.lines().next().unwrap_or("panic");
    format!("{first_line}{location}")
}

/// Log files in a directory, newest first (modification time, then path for a
/// stable order).
fn log_files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.ok())
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "log")
        })
        .filter_map(|entry| {
            let modified = entry.metadata().ok()?.modified().ok()?;
            Some((modified, entry.path()))
        })
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    files.into_iter().map(|(_, path)| path).collect()
}

/// Tail of the launcher log for attaching as diagnostics: the log file the
/// current run writes. Release builds name log files per run with a
/// timestamp, so the newest file is the current one.
pub fn log_tail() -> Option<String> {
    let dir = oneclient_common::paths::logs_dir().ok()?;
    let newest = log_files_in(&dir).into_iter().next()?;
    tail_of_file(&newest, MAX_LOG_TAIL_CHARS)
}

fn tail_of_file(path: &PathBuf, max_chars: usize) -> Option<String> {
    let raw = std::fs::read(path).ok()?;
    if raw.is_empty() {
        return None;
    }
    // Large logs: only the last chunk is useful.
    const CHUNK: usize = 256 * 1024;
    let start = raw.len().saturating_sub(CHUNK);
    let text = String::from_utf8_lossy(&raw[start..]);
    Some(redact_secrets(&clamp_chars(&text, max_chars)))
}

/// Diagnostics payload for a crash report: backtrace plus the log of the run
/// that crashed. At the startup prompt the current run has already opened its
/// own log file, so the crashed run is the newest file written around or
/// before the recorded crash time.
pub fn crash_diagnostics(pending: &PendingCrash) -> String {
    let mut diagnostics = String::with_capacity(MAX_DIAGNOSTICS_CHARS);
    diagnostics.push_str("Panic message:\n");
    diagnostics.push_str(&pending.summary);
    if !pending.backtrace.is_empty() {
        diagnostics.push_str("\n\nBacktrace:\n");
        diagnostics.push_str(&pending.backtrace);
    }
    if let Some(tail) = crashed_run_log_tail(pending) {
        diagnostics.push_str("\n\nLauncher log (tail):\n");
        diagnostics.push_str(&tail);
    }
    clamp_chars(&diagnostics, MAX_DIAGNOSTICS_CHARS)
}

fn crashed_run_log_tail(pending: &PendingCrash) -> Option<String> {
    let dir = oneclient_common::paths::logs_dir().ok()?;
    let cutoff =
        SystemTime::UNIX_EPOCH + Duration::from_secs(pending.recorded_at) + CRASH_LOG_SLACK;
    let files = log_files_in(&dir);
    let crashed = files
        .iter()
        .find(|path| {
            std::fs::metadata(path)
                .ok()
                .and_then(|meta| meta.modified().ok())
                .is_some_and(|modified| modified <= cutoff)
        })
        .or_else(|| files.first())?;
    tail_of_file(crashed, MAX_LOG_TAIL_CHARS)
}

/// A short single-line issue title derived from a panic summary.
pub fn crash_title(pending: &PendingCrash) -> String {
    let first_line = pending
        .summary
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("Launcher crash");
    let title = format!("Launcher crashed: {}", first_line.trim());
    clamp_chars(&title, MAX_TITLE_CHARS)
}

impl fmt::Display for PendingCrash {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.summary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_validation_rejects_bad_values() {
        assert!(validate_endpoint("").is_none());
        assert!(validate_endpoint("http://insecure.example").is_none());
        assert!(validate_endpoint("https://has space.example").is_none());
        assert!(validate_endpoint("not a url").is_none());
        assert_eq!(
            validate_endpoint("https://reporter.example.workers.dev/"),
            Some("https://reporter.example.workers.dev")
        );
    }

    #[test]
    fn clamp_respects_character_boundaries() {
        let text = "é".repeat(30);
        let clamped = clamp_chars(&text, 10);
        assert_eq!(clamped.chars().count(), 10);
        assert_eq!(clamped, "é".repeat(10));
    }

    #[test]
    fn platform_matches_service_vocabulary() {
        assert!(matches!(
            platform(),
            "windows" | "linux" | "macos" | "freebsd" | "openbsd" | "android" | "ios"
        ));
    }

    #[test]
    fn pending_crash_round_trip() {
        let path =
            std::env::temp_dir().join(format!("oneclient-feedback-test-{}.json", Uuid::new_v4()));
        let pending = PendingCrash {
            summary: "explicit panic at src/main.rs:42:5".to_string(),
            backtrace: "stack".to_string(),
            recorded_at: 1_700_000_000,
        };
        write_pending_crash(&path, &pending);
        let read = read_pending_crash(&path).expect("round trip");
        assert_eq!(read.summary, pending.summary);
        assert_eq!(read.recorded_at, pending.recorded_at);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn crash_title_is_short_and_single_line() {
        let pending = PendingCrash {
            summary: "first line\nsecond line\n\nthird".to_string(),
            backtrace: String::new(),
            recorded_at: 0,
        };
        let title = crash_title(&pending);
        assert_eq!(title, "Launcher crashed: first line");
        assert!(title.lines().count() == 1);
    }

    #[test]
    fn log_tail_handles_missing_files() {
        let path = std::env::temp_dir().join(format!("missing-{}.log", Uuid::new_v4()));
        assert!(tail_of_file(&path, 100).is_none());
    }

    #[test]
    fn redaction_covers_common_credential_shapes() {
        let cases = [
            ("access_token: abc123def456", "[redacted]"),
            (
                "\"refresh_token\": \"1//0abcDEF123\"",
                "[redacted]",
            ),
            (
                "Authorization: Bearer eyJhbGciOi.eyJzdbf.Jsig456",
                "[redacted]",
            ),
            ("id=0123456789abcdef0123456789abcdef", "id=[redacted]"),
        ];
        for (input, expected) in cases {
            assert_eq!(redact_secrets(input), expected, "input: {input}");
        }

        // Token shapes are assembled at runtime so no credential-looking
        // literal appears in this source file.
        let classic = format!("token ghp_{}", "a".repeat(36));
        assert_eq!(redact_secrets(&classic), "token [redacted]");
        let fine_grained = format!("github_pat_{}", "1".repeat(40));
        assert_eq!(redact_secrets(&fine_grained), "[redacted]");
    }

    #[test]
    fn redaction_keeps_ordinary_log_text() {
        let lines = [
            "INFO oneclient_app: launcher started",
            "checking cluster at /home/user/.local/share",
            "rendered 42 nodes in 3ms",
            "failed to reach https://api.modrinth.com/v2: timeout",
        ];
        for line in lines {
            assert_eq!(redact_secrets(line), line);
        }
    }

    #[test]
    fn newest_log_file_is_selected() {
        let dir = std::env::temp_dir().join(format!("oc-logs-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let older = dir.join("2026-01-01T00-00-00+00-00.log");
        let newer = dir.join("2026-01-02T00-00-00+00-00.log");
        let ignored = dir.join("crash-report-pending.json");
        std::fs::write(&older, "old").unwrap();
        std::fs::write(&newer, "new").unwrap();
        std::fs::write(&ignored, "{}").unwrap();

        let files = log_files_in(&dir);
        assert_eq!(files, vec![newer.clone(), older.clone()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crash_log_targets_the_run_that_crashed() {
        let dir = std::env::temp_dir().join(format!("oc-logs-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let crashed = dir.join("crashed-run.log");
        let current = dir.join("current-run.log");
        std::fs::write(&crashed, "crash context").unwrap();
        std::fs::write(&current, "startup noise").unwrap();
        // current is the newest file.
        let new = SystemTime::now();
        let old = new - Duration::from_secs(600);
        set_modified(&current, new);
        set_modified(&crashed, old);

        let pending = PendingCrash {
            summary: "panic".into(),
            backtrace: String::new(),
            recorded_at: old
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        };
        let files = log_files_in(&dir);
        let cutoff =
            SystemTime::UNIX_EPOCH + Duration::from_secs(pending.recorded_at) + CRASH_LOG_SLACK;
        let chosen = files
            .iter()
            .find(|path| {
                std::fs::metadata(path)
                    .ok()
                    .and_then(|meta| meta.modified().ok())
                    .is_some_and(|modified| modified <= cutoff)
            })
            .unwrap();
        assert_eq!(chosen, &crashed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attached_log_tail_is_redacted() {
        let dir = std::env::temp_dir().join(format!("oc-logs-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("run.log");
        std::fs::write(&file, "refresh_token: 1//0abcDEF123\nordinary line\n").unwrap();
        let tail = tail_of_file(&file, MAX_LOG_TAIL_CHARS).unwrap();
        assert!(tail.contains("[redacted]"));
        assert!(!tail.contains("1//0abcDEF123"));
        assert!(tail.contains("ordinary line"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn set_modified(path: &Path, time: SystemTime) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(time).unwrap();
    }
}
