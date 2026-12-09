//! Glue between the launcher and the report service: the startup prompt that
//! offers to send a crash recorded by a previous run.

use freya::prelude::spawn_global;
use oneclient_core::feedback::{self, ReportDraft, ReportKind};
use oneclient_events::{Choice, Prompt};

use crate::hooks::Actions;
use crate::i18n::{t, tf};

const CRASH_CHOICE_SEND: &str = "crash.send";

enum CrashAnswer {
    Send,
}

/// Offers to send the crash recorded by the previous run, once, after the
/// launcher started successfully. Keeps the record when submission fails so
/// the next launch can try again.
pub fn spawn_prompt(actions: Actions) {
    spawn_global(async move {
        let settings = oneclient_core::settings::store::load_settings(None).await;

        if !settings.crash_reporting {
            // The reporter is off; drop any stale record so it does not resurface.
            feedback::clear_pending_crash();
            return;
        }

        if feedback::endpoint().is_none() {
            // This build has no report service; keep the record for a build that does.
            return;
        }

        let Some(pending) = feedback::read_pending_crash_report() else {
            return;
        };

        let title = feedback::crash_title(&pending);
        let prompt = Prompt::new(
            t("oneclient.crash_prompt.title"),
            tf("oneclient.crash_prompt.body", &[&pending.summary]),
        )
        .option(
            Choice::primary(CRASH_CHOICE_SEND, t("oneclient.crash_prompt.send")),
            CrashAnswer::Send,
        )
        .dismiss(t("oneclient.crash_prompt.dismiss"));

        match actions.events().ask(prompt).await {
            Ok(Some(chosen)) => match chosen.value {
                CrashAnswer::Send => {
                    let draft = ReportDraft {
                        kind: ReportKind::Crash,
                        title,
                        description: t("oneclient.crash_prompt.description").to_string(),
                        diagnostics: Some(feedback::crash_diagnostics(&pending)),
                    };
                    match feedback::submit(&draft, env!("CARGO_PKG_VERSION")).await {
                        Ok(submitted) => {
                            feedback::clear_pending_crash();
                            tracing::info!(
                                issue = submitted.issue_number,
                                "crash report filed as GitHub issue"
                            );
                            actions
                                .notify(t("oneclient.crash_prompt.success.title"))
                                .body(t("oneclient.crash_prompt.success.body"))
                                .toast_only()
                                .send();
                        }
                        Err(err) => {
                            tracing::warn!("could not submit the crash report: {err}");
                            actions
                                .notify(t("oneclient.crash_prompt.failure.title"))
                                .body(err.to_string())
                                .error()
                                .toast_only()
                                .send();
                        }
                    }
                }
            },
            Ok(None) => feedback::clear_pending_crash(),
            Err(err) => {
                tracing::warn!("crash report prompt failed: {err}");
                feedback::clear_pending_crash();
            }
        }
    });
}
