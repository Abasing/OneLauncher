import test from "node:test";
import assert from "node:assert/strict";
import worker, {
  ReportDeduplicator,
  escapeMarkdownFence,
  makeFingerprint,
  validateReport,
} from "../src/index.js";

const validReport = {
  title: "Launcher crashes when opening an instance",
  description: "The application exits when I open my Minecraft instance.",
  diagnostics: "No sensitive data here",
  platform: "windows",
  appVersion: "2.0.0",
  osVersion: "Windows 10 22H2",
  installationId: "7f3a9b21-8c4d-4e12-9a21-123456789abc",
};

test("unknown paths return 404", async () => {
  const response = await worker.fetch(
    new Request("https://worker.example/unknown"),
    {},
  );
  assert.equal(response.status, 404);
});

test("GET /report is rejected", async () => {
  const response = await worker.fetch(
    new Request("https://worker.example/report"),
    {},
  );
  assert.equal(response.status, 405);
});

test("non-JSON report is rejected", async () => {
  const response = await worker.fetch(
    new Request("https://worker.example/report", {
      method: "POST",
      headers: { "content-type": "text/plain" },
      body: "not json",
    }),
    {},
  );
  assert.equal(response.status, 415);
});

test("invalid platform is rejected", async () => {
  const response = await worker.fetch(
    new Request("https://worker.example/report", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ ...validReport, platform: "android" }),
    }),
    {
      GITHUB_TOKEN: "test-token",
      REPORTER_HMAC_SECRET: "test-secret-that-is-long-enough-for-tests",
      IP_RATE_LIMITER: { limit: async () => ({ success: true }) },
      REPORTS: {},
    },
  );
  assert.equal(response.status, 400);
});

test("Durable Object rejects non-POST requests", async () => {
  const object = new ReportDeduplicator(
    { blockConcurrencyWhile: (fn) => fn() },
    {},
  );
  const response = await object.fetch(new Request("https://internal/", {
    method: "GET",
  }));
  assert.equal(response.status, 405);
});

test("unknown kind is rejected", async () => {
  const response = await worker.fetch(
    new Request("https://worker.example/report", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ ...validReport, kind: "spam" }),
    }),
    {
      GITHUB_TOKEN: "test-token",
      REPORTER_HMAC_SECRET: "test-secret-that-is-long-enough-for-tests",
      IP_RATE_LIMITER: { limit: async () => ({ success: true }) },
      REPORTS: {},
    },
  );
  assert.equal(response.status, 400);
});

test("health endpoint responds without configuration", async () => {
  const response = await worker.fetch(
    new Request("https://worker.example/health"),
    {},
  );
  assert.equal(response.status, 200);
  const body = await response.json();
  assert.equal(body.ok, true);
  assert.equal(body.service, "onelauncher-reporter");
});

test("disallowed browser origin is rejected", async () => {
  const response = await worker.fetch(
    new Request("https://worker.example/report", {
      method: "POST",
      headers: { "Origin": "https://evil.example", "content-type": "application/json" },
      body: JSON.stringify(validReport),
    }),
    {
      GITHUB_TOKEN: "test-token",
      REPORTER_HMAC_SECRET: "test-secret-that-is-long-enough-for-tests",
      IP_RATE_LIMITER: { limit: async () => ({ success: true }) },
      REPORTS: {},
    },
  );
  assert.equal(response.status, 403);
});

test("oversized streamed body is rejected with 413", async () => {
  const stream = new ReadableStream({
    start(controller) {
      controller.enqueue(new TextEncoder().encode("x".repeat(49 * 1024)));
      controller.close();
    },
  });
  const response = await worker.fetch(
    new Request("https://worker.example/report", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: stream,
      // @ts-expect-error duplex is valid for streaming requests
      duplex: "half",
    }),
    {
      GITHUB_TOKEN: "test-token",
      REPORTER_HMAC_SECRET: "test-secret-that-is-long-enough-for-tests",
      IP_RATE_LIMITER: { limit: async () => ({ success: true }) },
      REPORTS: {},
    },
  );
  assert.equal(response.status, 413);
});

test("validateReport rejects unknown fields and bad UUIDs", () => {
  assert.throws(() => validateReport({ ...validReport, extra: 1 }), /Unknown field/);
  assert.throws(() => validateReport({
    ...validReport,
    installationId: "not-a-uuid",
  }), /installationId/);
  assert.throws(() => validateReport({
    ...validReport,
    title: "x".repeat(181),
  }), /exceeds 180/);
});

test("validateReport normalizes kind and lowercases installationId", () => {
  const report = validateReport({
    ...validReport,
    kind: "CRASH",
    installationId: "7F3A9B21-8C4D-4E12-9A21-123456789ABC",
  });
  assert.equal(report.kind, "crash");
  assert.equal(report.installationId, "7f3a9b21-8c4d-4e12-9a21-123456789abc");
});

test("fingerprint ignores case and whitespace differences", async () => {
  const a = await makeFingerprint({
    kind: "crash",
    platform: "windows",
    title: "Launcher  Crashes on Startup",
    description: "It exits immediately.\r\n\nSecond line",
  });
  const b = await makeFingerprint({
    kind: "crash",
    platform: "windows",
    title: "launcher crashes on startup",
    description: "It exits immediately.\n\nSecond line",
  });
  assert.equal(a, b);
  assert.match(a, /^[a-f0-9]{64}$/);
});

test("fingerprint distinguishes kinds", async () => {
  const bug = await makeFingerprint({
    kind: "bug",
    platform: "windows",
    title: "Same title",
    description: "Same body",
  });
  const crash = await makeFingerprint({
    kind: "crash",
    platform: "windows",
    title: "Same title",
    description: "Same body",
  });
  assert.notEqual(bug, crash);
});

test("markdown fences in user text cannot break the code block", () => {
  assert.equal(
    escapeMarkdownFence("log start\n```\nmiddle\n``` end"),
    "log start\n``\u200b`\nmiddle\n``\u200b` end",
  );
});
