# OneClient Reporter

Cloudflare Worker backend for in-app bug, crash, and feedback reports submitted by the OneClient/OneLauncher desktop application.

The launcher ships a one-button report flow. It sends reports here; this service validates them, groups duplicates, and files them as GitHub issues so crash reports arrive as structured, deduplicated issues instead of scattered messages.

## What it does

- Accepts reports at `POST /report` with a `kind` of `bug`, `crash`, or `feedback`.
- Validates and size-limits input (48 KB body, 12 KB description, 24 KB diagnostics).
- Computes a SHA-256 fingerprint from kind, platform, normalized title, and normalized description.
- Uses one SQLite-backed Durable Object per fingerprint to serialize submissions.
- Creates one GitHub issue for a fingerprint (`[Bug report] ...`, `[Crash report] ...`, `[Feedback] ...`).
- Labels issues by report kind (`bug-report`, `crash-report`, `feedback`).
- Adds subsequent unique installations as comments on that issue.
- Suppresses repeat reports from an installation for the same fingerprint.
- Stores only an HMAC-derived reporter identifier in GitHub, not the raw installation UUID.
- Uses a Cloudflare rate-limit binding (8 requests / 60 seconds, per Cloudflare location) as a coarse abuse control.
- Exposes `GET /health` for liveness and configuration checks.

Target repository: `Abasing/OneLauncher` (`OWNER`/`REPO` constants in `src/index.js`).

## Requirements

- Node.js 20 or newer.
- Cloudflare account with Workers and Durable Objects (SQLite-backed Durable Objects work on the free plan).
- GitHub fine-grained personal access token scoped only to `Abasing/OneLauncher`, with **Issues: Read and write**. Store it as a Worker secret; never commit it.

## Configure

Install dependencies:

```sh
npm install
```

Set the GitHub token as a Worker secret:

```sh
npx wrangler secret put GITHUB_TOKEN
```

Set a long random HMAC secret (at least 32 random bytes):

```sh
npx wrangler secret put REPORTER_HMAC_SECRET
```

Generate one, for example, with:

```sh
node -e "console.log(require('node:crypto').randomBytes(32).toString('hex'))"
```

Optional: configure allowed browser origins as a comma-separated Worker variable named `ALLOWED_ORIGINS`. Native clients generally omit `Origin`. If the app uses a WebView, explicitly allow its exact origin. Do not use `*` as an origin allowlist.

The Durable Object class and rate limiter are declared in `wrangler.toml`. The first deployment provisions the SQLite-backed class.

### Deploy from the dashboard (no local tooling)

The Worker source lives in the `reporter/` directory of the main launcher repository, `Abasing/OneLauncher`. It builds and deploys independently of the launcher.

1. In the Cloudflare dashboard, open the `onelauncher-reporter` Worker and connect it to the `Abasing/OneLauncher` repository with the build root directory set to `reporter/`, the production branch set to `main`, and `npx wrangler deploy` as the deploy command. Cloudflare builds and deploys on every push to `main`. The Worker keeps the name `onelauncher-reporter`, its bindings, and its existing secrets; do not create a second Worker for this source.
2. Under **Settings → Variables and Secrets**, add `GITHUB_TOKEN` (the fine-grained token) and `REPORTER_HMAC_SECRET` as secrets. Until both are set, `/report` returns `503 Worker is not fully configured` while `/health` still works.
3. Confirm **Settings → Bindings** shows the `REPORTS` Durable Object and the IP rate limiter from `wrangler.toml`.

### Deploy with Wrangler

Run locally:

```sh
npm run dev
```

Deploy:

```sh
npm run deploy
```

The deployed URL is `https://onelauncher-reporter.<your-subdomain>.workers.dev`. The launcher is pointed at this URL through the `ONECLIENT_REPORT_ENDPOINT` build-time environment variable (see the launcher repository).

## Verify

```sh
curl https://onelauncher-reporter.<your-subdomain>.workers.dev/health
```

Submit two reports end to end with `test-report.ps1`:

```sh
pwsh ./test-report.ps1 https://onelauncher-reporter.<your-subdomain>.workers.dev
```

The first call creates an issue; the second, identical call from the same installation must return `alreadyReported: true` without creating a second issue.

## Request

```json
{
  "kind": "crash",
  "title": "Launcher crashes when opening an instance",
  "description": "The application exits when I open my Minecraft instance.",
  "diagnostics": "Tail of the log or panic message, secrets removed",
  "platform": "windows",
  "appVersion": "2.0.0",
  "osVersion": "Windows 10 22H2",
  "installationId": "7f3a9b21-8c4d-4e12-9a21-123456789abc"
}
```

- `kind` is optional and defaults to `bug`.
- `installationId` must be a UUID generated once per installation and persisted locally. Do not regenerate it for each report.
- Do not include access tokens, passwords, private keys, full environment dumps, or unredacted personal file paths in diagnostics. The launcher truncates and sanitizes diagnostics before sending.

## Response

First report:

```json
{
  "success": true,
  "created": true,
  "alreadyReported": false,
  "issue": {
    "number": 123,
    "url": "https://github.com/Abasing/OneLauncher/issues/123"
  },
  "uniqueReporters": 1
}
```

Repeat from same installation:

```json
{
  "success": true,
  "created": false,
  "alreadyReported": true,
  "issue": {
    "number": 123,
    "url": "https://github.com/Abasing/OneLauncher/issues/123"
  },
  "uniqueReporters": 1
}
```

Errors return `{ "error": "..." }` with a specific status: `400` invalid input, `403` disallowed origin, `413` too large, `415` wrong content type, `429` rate limited, `502`/`503` upstream failures.

## Tests

```sh
npm test
```

## Important operational notes

- Cloudflare's built-in rate limiter is approximate and per Cloudflare location, not a strict global limit. It is an abuse-control layer, not an authentication system.
- A client-generated installation UUID is pseudonymous, not proof of a unique person. Users can reset or copy it.
- Fingerprint matching is exact after whitespace/case normalization. It does not perform semantic bug matching.
- GitHub and Cloudflare storage cannot participate in one atomic transaction. The Worker includes recovery markers to reduce duplicate issues/comments after interrupted requests, but an external API cannot provide a mathematical exactly-once guarantee.
- Closed issues are reused rather than automatically reopened.
- The GitHub token needs no code or contents permissions; only Issues read/write plus the automatic metadata read.
