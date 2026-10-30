import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
  chmodSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  authorizeRequest,
  qualificationGate,
  validateReceipt,
  validateRequest,
  workloadProof,
} from "./platform-qualification.mjs";

const head = "a".repeat(40),
  base = "b".repeat(40);
const context = {
  event: "workflow_dispatch",
  repository: "owner/kiki",
  base,
  head,
  sourceHead: head,
  pullRequest: "",
  ref: "refs/heads/main",
};
function authorization(platform = "apple", mode = "manual") {
  const evidence = `2026-10-31T00:00:00Z ${head} ${base}`;
  return {
    context,
    platform,
    mode,
    actor: "owner",
    owner: "owner",
    workflow: `owner/kiki/.github/workflows/${mode === "manual" ? platform : "release"}-qualification.yml@refs/heads/main`,
    run: "123",
    attempt: "1",
    approvedHead: head,
    evidence,
    approvedEvidence: evidence,
    costReviewed: "true",
    toolchain: "c".repeat(64),
    expectedTools: { rust: "1.99.1", node: "v24.22.2" },
  };
}
function receipt(request, platform) {
  return {
    version: 1,
    request,
    platform,
    checkout: head,
    completed: true,
    profile: request.mode === "manual" ? "dev/debug" : "release",
    tools: {
      rust: "rustc 1.99.1 (qualified)",
      node: "v24.22.2",
      host:
        platform === "apple"
          ? "aarch64-apple-darwin"
          : platform === "linux"
            ? "x86_64-unknown-linux-gnu"
            : "x86_64-pc-windows-msvc",
    },
    workloads: {
      [platform === "linux"
        ? "linux-release"
        : platform === "apple"
          ? "apple-native"
          : "windows-desktop-e2e"]: "success",
      ...(request.mode === "release-candidate" && platform !== "linux"
        ? { [`${platform}-release`]: "success" }
        : {}),
    },
    files: [{ path: "evidence.json", bytes: 10, sha256: "d".repeat(64) }],
  };
}
test("manual platforms are independently requested; RC requires both and clean release proof", () => {
  for (const platform of ["apple", "windows"]) {
    const request = authorizeRequest(authorization(platform));
    assert.deepEqual(request.platforms, [platform]);
    assert(
      qualificationGate(
        request,
        { [platform]: { result: "success" } },
        { [platform]: receipt(request, platform) },
      ),
    );
  }
  const request = authorizeRequest(authorization("apple", "release-candidate"));
  assert.deepEqual(request.platforms, ["apple", "windows", "linux"]);
  assert(
    qualificationGate(
      request,
      {
        apple: { result: "success" },
        windows: { result: "success" },
        linux: { result: "success" },
      },
      Object.fromEntries(
        request.platforms.map((p) => [p, receipt(request, p)]),
      ),
    ),
  );
});
test("automatic events, ordinary CI caller, owner/cost/release mismatches and reruns cannot allocate", () => {
  for (const patch of [
    ...[
      "pull_request",
      "push",
      "schedule",
      "workflow_call",
      "pull_request_target",
    ].map((event) => ({ context: { ...context, event } })),
    { workflow: "owner/kiki/.github/workflows/ci.yml@refs/heads/main" },
    { actor: "other" },
    { owner: "" },
    { costReviewed: "false" },
    { attempt: "2" },
    { run: "" },
    { approvedHead: base },
    { evidence: "undated" },
    { approvedEvidence: "different" },
    { toolchain: "" },
    { mode: "unknown" },
    { platform: "linux" },
  ])
    assert.throws(() => authorizeRequest({ ...authorization(), ...patch }));
});
test("RC fails closed for failed/cancelled/skipped/absent/stale/mismatched proof", () => {
  const request = authorizeRequest(authorization("apple", "release-candidate"));
  for (const p of request.platforms) {
    for (const result of [
      "failure",
      "cancelled",
      "skipped",
      undefined,
      "neutral",
    ])
      assert.throws(() =>
        qualificationGate(
          request,
          {
            apple: { result: "success" },
            windows: { result: "success" },
            linux: { result: "success" },
            [p]: { result },
          },
          Object.fromEntries(
            request.platforms.map((v) => [v, receipt(request, v)]),
          ),
        ),
      );
    for (const mutate of [
      (r) => {
        r.completed = false;
      },
      (r) => {
        r.checkout = base;
      },
      (r) => {
        r.request = { ...request, run: "124" };
      },
      (r) => {
        r.request = { ...request, toolchain: "f".repeat(64) };
      },
      (r) => {
        r.profile = "dev/debug";
      },
      (r) => {
        r.platform = "other";
      },
      (r) => {
        r.tools.rust = "rustc 1.98.0 (stale)";
      },
      (r) => {
        r.tools.node = "v26.13.0";
      },
      (r) => {
        r.tools.host = "linux";
      },
      (r) => {
        r.files = [];
      },
      (r) => {
        r.files[0].path = "../old.json";
      },
      (r) => {
        r.workloads[`${p}-release`] = "skipped";
      },
      (r) => {
        delete r.workloads[`${p}-release`];
      },
    ]) {
      const r = receipt(request, p);
      mutate(r);
      assert.throws(() => validateReceipt(request, p, r));
    }
  }
  assert.throws(() => validateRequest({ ...request, platforms: ["apple"] }));
  assert.throws(() => validateRequest({ ...request, unexpected: true }));
});
test("producer rejects empty native tests, missing/failed cleanup and incomplete Apple workload", () => {
  assert(
    workloadProof("apple", {
      completed: true,
      laneQualified: true,
      appleCoverage: { laneQualified: true },
    }),
  );
  assert.throws(() => workloadProof("apple", { completed: false }));
  const report = {
    stats: { expected: 3, unexpected: 0, flaky: 0, skipped: 0 },
  };
  const cleanup = {
    format: "kiki-native-process-evidence/v1",
    cleanup: "completed",
  };
  assert(workloadProof("windows", report, [cleanup]));
  assert.throws(() => workloadProof("windows", report));
  assert.throws(() =>
    workloadProof("windows", report, [{ ...cleanup, cleanup: "failed" }]),
  );
  for (const patch of [
    { expected: 0 },
    { unexpected: 1 },
    { skipped: 1 },
    { flaky: 1 },
  ])
    assert.throws(() =>
      workloadProof("windows", { stats: { ...report.stats, ...patch } }, [
        cleanup,
      ]),
    );
});

test("actual receipt/gate CLIs reject missing or altered same-run proof", {
  skip:
    process.platform === "win32"
      ? "POSIX mock compiler harness; actual Windows receipts require hosted native qualification"
      : false,
}, (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-qualification-proof-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
  git("init", "-q");
  git("config", "user.email", "test@example.invalid");
  git("config", "user.name", "Test");
  writeFileSync(join(root, "source"), "current");
  git("add", ".");
  git("commit", "-qm", "candidate");
  const checkout = git("rev-parse", "HEAD");
  const tools = join(root, "tools");
  mkdirSync(tools);
  const rustc = join(tools, "rustc");
  writeFileSync(
    rustc,
    "#!/bin/sh\nprintf 'rustc 1.99.1 (fixture)\\nhost: aarch64-apple-darwin\\n'\n",
  );
  chmodSync(rustc, 0o755);
  const value = authorization();
  value.context = { ...context, head: checkout, sourceHead: checkout };
  value.approvedHead = checkout;
  value.evidence =
    value.approvedEvidence = `2026-10-31T00:00:00Z ${checkout} ${base}`;
  const request = authorizeRequest(value);
  const output = join(root, "apple");
  mkdirSync(join(output, "workload"), { recursive: true });
  const reportPath = join(output, "workload/report.json");
  writeFileSync(
    reportPath,
    JSON.stringify({
      checkout,
      completed: true,
      laneQualified: true,
      appleCoverage: { laneQualified: true },
    }),
  );
  const script = fileURLToPath(
    new URL("./platform-qualification.mjs", import.meta.url),
  );
  const env = {
    ...process.env,
    PATH: `${tools}:${process.env.PATH}`,
    QUALIFICATION_REQUEST: JSON.stringify(request),
    QUALIFICATION_NEEDS: JSON.stringify({ apple: { result: "success" } }),
  };
  execFileSync(process.execPath, [script, "receipt", "apple", output], {
    cwd: root,
    env,
  });
  // Model the exact artifact download layout, with no latest-success lookup.
  const receipt = JSON.parse(
    readFileSync(join(output, "proof/receipt.json"), "utf8"),
  );
  for (const file of receipt.files)
    writeFileSync(
      join(output, file.path),
      readFileSync(join(output, "proof", file.path)),
    );
  writeFileSync(join(output, "receipt.json"), JSON.stringify(receipt));
  const gate = () =>
    execFileSync(process.execPath, [script, "gate", root], {
      cwd: root,
      env,
      stdio: "pipe",
    });
  gate();
  writeFileSync(join(output, receipt.files[0].path), "changed");
  assert.throws(gate);
  rmSync(join(output, "receipt.json"));
  assert.throws(gate);
  assert.throws(() =>
    execFileSync(process.execPath, [script, "receipt", "apple", output], {
      cwd: root,
      env,
      stdio: "pipe",
    }),
  );
});
