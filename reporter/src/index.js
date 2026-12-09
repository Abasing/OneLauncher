const OWNER = "Abasing";
const REPO = "OneLauncher";
const MAX_BODY_BYTES = 48 * 1024;
const MAX_TITLE_LENGTH = 180;
const MAX_DESCRIPTION_LENGTH = 12_000;
const MAX_DIAGNOSTICS_LENGTH = 24_000;
const GITHUB_API = "https://api.github.com";
const GITHUB_TIMEOUT_MS = 12_000;

// Report kinds accepted from the client. Each kind maps to the issue title
// prefix; crashes and feedback follow the same dedup pipeline as bugs.
const KINDS = new Set(["bug", "crash", "feedback"]);
const KIND_TITLE_PREFIX = {
  bug: "Bug report",
  crash: "Crash report",
  feedback: "Feedback",
};

// Labels applied to created issues for triage. GitHub silently drops labels
// when the token lacks push access, so this never fails report submission.
const KIND_LABELS = {
  bug: "bug-report",
  crash: "crash-report",
  feedback: "feedback",
};

class ApiError extends Error {
  constructor(message, status = 400) {
    super(message);
    this.status = status;
  }
}

function json(data, status = 200, extraHeaders = {}) {
  return new Response(JSON.stringify(data), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      ...extraHeaders,
    },
  });
}

function getCorsHeaders(request, env) {
  const origin = request.headers.get("Origin");
  const allowed = (env.ALLOWED_ORIGINS || "")
    .split(",")
    .map((value) => value.trim())
    .filter(Boolean);

  // Native desktop clients normally omit Origin. If an Origin is supplied,
  // require it to be explicitly allowlisted.
  if (!origin) return {};
  if (!allowed.includes(origin)) {
    throw new ApiError("Origin not allowed", 403);
  }

  return {
    "access-control-allow-origin": origin,
    "access-control-allow-methods": "POST, OPTIONS",
    "access-control-allow-headers": "Content-Type",
    "access-control-max-age": "86400",
    "vary": "Origin",
  };
}

async function readJsonLimited(request) {
  const declaredLength = request.headers.get("content-length");
  if (declaredLength !== null) {
    const parsedLength = Number(declaredLength);
    if (!Number.isFinite(parsedLength) ||
        parsedLength < 0 ||
        parsedLength > MAX_BODY_BYTES) {
      throw new ApiError("Request body too large", 413);
    }
  }

  if (!request.body) throw new ApiError("Request body is required", 400);

  const reader = request.body.getReader();
  const chunks = [];
  let total = 0;

  try {
    while (true) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > MAX_BODY_BYTES) {
        await reader.cancel();
        throw new ApiError("Request body too large", 413);
      }
      chunks.push(value);
    }
  } finally {
    reader.releaseLock();
  }

  const bytes = new Uint8Array(total);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }

  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(bytes);
    const value = JSON.parse(text);
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      throw new Error("Expected object");
    }
    return value;
  } catch {
    throw new ApiError("Invalid JSON body", 400);
  }
}

function readString(value, field, maxLength, { optional = false } = {}) {
  if (value === undefined || value === null) {
    if (optional) return "";
    throw new ApiError(`${field} is required`, 400);
  }
  if (typeof value !== "string") {
    throw new ApiError(`${field} must be a string`, 400);
  }
  const result = value.trim();
  if (!optional && result.length === 0) {
    throw new ApiError(`${field} is required`, 400);
  }
  if (result.length > maxLength) {
    throw new ApiError(`${field} exceeds ${maxLength} characters`, 413);
  }
  return result;
}

export function validateReport(input) {
  const allowedFields = new Set([
    "kind", "title", "description", "diagnostics", "platform",
    "appVersion", "osVersion", "installationId",
  ]);

  for (const field of Object.keys(input)) {
    if (!allowedFields.has(field)) {
      throw new ApiError(`Unknown field: ${field}`, 400);
    }
  }

  const kind = (readString(input.kind, "kind", 16, { optional: true }) ||
    "bug").toLowerCase();
  if (!KINDS.has(kind)) {
    throw new ApiError("kind must be bug, crash, or feedback", 400);
  }

  const platform = readString(input.platform, "platform", 16).toLowerCase();
  if (!["windows", "linux", "macos"].includes(platform)) {
    throw new ApiError("platform must be windows, linux, or macos", 400);
  }

  const installationId = readString(input.installationId, "installationId", 36);
  if (!/^[0-9a-f]{8}-[0-9a-f]{4}-[1-8][0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/i.test(installationId)) {
    throw new ApiError("installationId must be a UUID", 400);
  }

  return {
    kind,
    title: readString(input.title, "title", MAX_TITLE_LENGTH),
    description: readString(input.description, "description", MAX_DESCRIPTION_LENGTH),
    diagnostics: readString(input.diagnostics, "diagnostics", MAX_DIAGNOSTICS_LENGTH, { optional: true }),
    platform,
    appVersion: readString(input.appVersion, "appVersion", 64),
    osVersion: readString(input.osVersion, "osVersion", 128),
    installationId: installationId.toLowerCase(),
  };
}

function normalizeForFingerprint(value) {
  return value.normalize("NFKC").toLocaleLowerCase("en-US")
    .replace(/\r\n?/g, "\n")
    .replace(/[ \t]+/g, " ")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

async function sha256Hex(value) {
  const digest = await crypto.subtle.digest(
    "SHA-256",
    new TextEncoder().encode(value),
  );
  return [...new Uint8Array(digest)]
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}

export async function makeFingerprint(report) {
  // Deliberately excludes diagnostics, app version and OS version.
  // This avoids splitting one bug into separate issues for every build.
  const material = [
    report.kind,
    report.platform,
    normalizeForFingerprint(report.title),
    normalizeForFingerprint(report.description),
  ].join("\n---\n");
  return sha256Hex(material);
}

async function pseudonymousReporterId(installationId, secret) {
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const signature = await crypto.subtle.sign(
    "HMAC",
    key,
    new TextEncoder().encode(installationId),
  );
  return [...new Uint8Array(signature)]
    .slice(0, 8)
    .map((byte) => byte.toString(16).padStart(2, "0"))
    .join("");
}

export function escapeMarkdownFence(value) {
  return value.replace(/```/g, "``\u200b`");
}

function asCodeBlock(value) {
  return `\`\`\`text\n${escapeMarkdownFence(value)}\n\`\`\``;
}

function issueMarker(fingerprint) {
  return `<!-- onelauncher-report-fingerprint:${fingerprint} -->`;
}

function reporterMarker(reporterId) {
  return `<!-- onelauncher-reporter:${reporterId} -->`;
}

function formatReport(report, reporterId) {
  return [
    `**Reporter:** \`${reporterId}\` (pseudonymous installation identifier)`,
    `**Application version:** ${report.appVersion}`,
    `**Platform:** ${report.platform}`,
    `**OS version:** ${report.osVersion}`,
    "",
    "### Description",
    "",
    asCodeBlock(report.description),
    ...(report.diagnostics
      ? ["", "### Diagnostics", "", asCodeBlock(report.diagnostics)]
      : []),
  ].join("\n");
}

async function githubRequest(env, path, options = {}) {
  const response = await fetch(`${GITHUB_API}${path}`, {
    ...options,
    headers: {
      authorization: `Bearer ${env.GITHUB_TOKEN}`,
      accept: "application/vnd.github+json",
      "x-github-api-version": "2022-11-28",
      "user-agent": "OneLauncher-Issue-Reporter",
      "content-type": "application/json",
      ...options.headers,
    },
    signal: AbortSignal.timeout(GITHUB_TIMEOUT_MS),
  });

  const bodyText = await response.text();
  let body;
  try {
    body = bodyText ? JSON.parse(bodyText) : {};
  } catch {
    body = {};
  }

  if (!response.ok) {
    // Do not log GitHub response bodies: they can contain user-controlled text.
    console.error("GitHub API failure", {
      status: response.status,
      path,
      requestId: options.requestId || undefined,
    });

    if (response.status === 401 || response.status === 403) {
      throw new ApiError("GitHub authorization failed", 502);
    }
    if (response.status === 404) {
      throw new ApiError("GitHub repository or issue not found", 502);
    }
    if (response.status === 422) {
      throw new ApiError("GitHub rejected the report", 422);
    }
    if (response.status === 429 ||
        response.status >= 500 ||
        response.headers.has("retry-after")) {
      throw new ApiError("GitHub is temporarily unavailable", 503);
    }
    throw new ApiError("GitHub request failed", 502);
  }

  return body;
}

async function findIssueByMarker(env, marker) {
  const query = new URLSearchParams({
    q: `repo:${OWNER}/${REPO} is:issue in:body "${marker}"`,
    per_page: "100",
  });

  const result = await githubRequest(env, `/search/issues?${query}`);
  return (result.items || []).find(
    (item) => !item.pull_request && (item.body || "").includes(marker),
  ) || null;
}

export class ReportDeduplicator {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
  }

  async fetch(request) {
    if (request.method !== "POST") {
      return json({ error: "Method not allowed" }, 405, {
        allow: "POST",
      });
    }

    // Serialize all submissions for this fingerprint. This prevents two
    // simultaneous first reports from creating two GitHub issues.
    return this.ctx.blockConcurrencyWhile(async () => {
      try {
        const { report, fingerprint } = await request.json();
        if (!report || !/^[a-f0-9]{64}$/.test(fingerprint)) {
          throw new ApiError("Invalid internal report payload", 400);
        }

        const reporterId = await pseudonymousReporterId(
          report.installationId,
          this.env.REPORTER_HMAC_SECRET,
        );
        const marker = issueMarker(fingerprint);
        const reporterKey = `reporter:${reporterId}`;

        let issueNumber = await this.ctx.storage.get("issueNumber");

        // Recover the GitHub issue if creation succeeded but the Worker
        // lost its response before saving the issue number.
        if (!issueNumber) {
          const recovered = await findIssueByMarker(this.env, marker);
          if (recovered) {
            issueNumber = recovered.number;
            await this.ctx.storage.put("issueNumber", issueNumber);
          }
        }

        const alreadyReported = Boolean(
          issueNumber && await this.ctx.storage.get(reporterKey),
        );

        if (alreadyReported) {
          const uniqueReporters =
            await this.ctx.storage.get("uniqueReporters") || 1;
          return json({
            success: true,
            created: false,
            alreadyReported: true,
            issue: {
              number: issueNumber,
              url: `https://github.com/${OWNER}/${REPO}/issues/${issueNumber}`,
            },
            uniqueReporters,
          });
        }

        let created = false;

        if (!issueNumber) {
          const body = [
            "## User-submitted bug report",
            "",
            formatReport(report, reporterId),
            "",
            "---",
            "**Unique installations reporting this issue:** 1",
            "",
            marker,
            reporterMarker(reporterId),
          ].join("\n");

          const issue = await githubRequest(
            this.env,
            `/repos/${OWNER}/${REPO}/issues`,
            {
              method: "POST",
              body: JSON.stringify({
                title: `[${KIND_TITLE_PREFIX[report.kind]}] ${report.title}`,
                body,
                labels: [KIND_LABELS[report.kind]],
              }),
            },
          );

          issueNumber = issue.number;
          created = true;
          await this.ctx.storage.put("issueNumber", issueNumber);
        } else {
          // Deterministic marker allows a retry to detect a comment that
          // GitHub accepted before a network failure reached this Worker.
          const commentMarker = reporterMarker(reporterId);
          const issue = await githubRequest(
            this.env,
            `/repos/${OWNER}/${REPO}/issues/${issueNumber}`,
          );
          const reporterAlreadyInIssue = (issue.body || "").includes(commentMarker);
          const comments = reporterAlreadyInIssue ? [] : await githubRequest(
            this.env,
            `/repos/${OWNER}/${REPO}/issues/${issueNumber}/comments?per_page=100`,
          );

          const commentExists = Array.isArray(comments) &&
            comments.some((comment) => (comment.body || "").includes(commentMarker));

          if (!commentExists) {
            await githubRequest(
              this.env,
              `/repos/${OWNER}/${REPO}/issues/${issueNumber}/comments`,
              {
                method: "POST",
                body: JSON.stringify({
                  body: [
                    "## Additional user report",
                    "",
                    formatReport(report, reporterId),
                    "",
                    commentMarker,
                  ].join("\n"),
                }),
              },
            );
          }
        }

        const uniqueReporters =
          (await this.ctx.storage.get("uniqueReporters") || 0) + 1;

        await this.ctx.storage.put({
          issueNumber,
          uniqueReporters,
          [reporterKey]: true,
        });

        return json({
          success: true,
          created,
          alreadyReported: false,
          issue: {
            number: issueNumber,
            url: `https://github.com/${OWNER}/${REPO}/issues/${issueNumber}`,
          },
          uniqueReporters,
        }, created ? 201 : 200);
      } catch (error) {
        if (error instanceof ApiError) {
          return json({ error: error.message }, error.status);
        }
        console.error("Durable Object processing failed", {
          name: error?.name || "UnknownError",
        });
        return json({ error: "Unable to process report" }, 502);
      }
    });
  }
}

export default {
  async fetch(request, env) {
    const requestId = crypto.randomUUID();
    let corsHeaders;

    try {
      corsHeaders = getCorsHeaders(request, env);

      if (request.method === "OPTIONS") {
        return new Response(null, { status: 204, headers: corsHeaders });
      }

      const url = new URL(request.url);
      if (url.pathname === "/health" && request.method === "GET") {
        return json({ ok: true, service: "onelauncher-reporter" }, 200, corsHeaders);
      }
      if (url.pathname !== "/report") {
        return json({ error: "Not found", requestId }, 404, corsHeaders);
      }
      if (request.method !== "POST") {
        return json({ error: "Method not allowed", requestId }, 405, {
          ...corsHeaders,
          allow: "POST, OPTIONS",
        });
      }

      if (!(request.headers.get("content-type") || "")
        .toLowerCase().startsWith("application/json")) {
        return json({ error: "Content-Type must be application/json", requestId }, 415, corsHeaders);
      }

      // Temporary diagnostic for the 503 investigation. Logs only whether
      // each required entry is present; never logs any value.
      console.log("Config presence check", {
        requestId,
        GITHUB_TOKEN: Boolean(env.GITHUB_TOKEN),
        REPORTER_HMAC_SECRET: Boolean(env.REPORTER_HMAC_SECRET),
        REPORTS: Boolean(env.REPORTS),
        IP_RATE_LIMITER: Boolean(env.IP_RATE_LIMITER),
      });

      if (!env.GITHUB_TOKEN || !env.REPORTER_HMAC_SECRET ||
          !env.REPORTS || !env.IP_RATE_LIMITER) {
        throw new ApiError("Worker is not fully configured", 503);
      }

      const report = validateReport(await readJsonLimited(request));
      const fingerprint = await makeFingerprint(report);

      // Cloudflare's built-in rate limiter is intentionally a coarse abuse
      // control, not a strict global quota. The Durable Object enforces
      // per-installation duplicate suppression for each fingerprint.
      const clientIp = request.headers.get("CF-Connecting-IP") || "unknown";
      const rate = await env.IP_RATE_LIMITER.limit({ key: clientIp });
      if (!rate.success) {
        return json({ error: "Too many reports. Try again later.", requestId }, 429, corsHeaders);
      }

      const id = env.REPORTS.idFromName(fingerprint);
      const stub = env.REPORTS.get(id);
      const result = await stub.fetch("https://reports.internal/submit", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ report, fingerprint }),
      });

      const responseBody = await result.text();
      return new Response(responseBody, {
        status: result.status,
        headers: {
          ...corsHeaders,
          "content-type": "application/json; charset=utf-8",
          "cache-control": "no-store",
          "x-content-type-options": "nosniff",
          "x-request-id": requestId,
        },
      });
    } catch (error) {
      if (error instanceof ApiError) {
        return json({ error: error.message, requestId }, error.status, corsHeaders);
      }
      console.error("Worker request failed", {
        requestId,
        name: error?.name || "UnknownError",
      });
      return json({ error: "Internal server error", requestId }, 500, corsHeaders);
    }
  },
};
