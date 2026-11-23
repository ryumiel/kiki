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
  validateWindowsControls,
  WINDOWS_CONTROL_IDS,
  workloadProof,
} from "./platform-qualification.mjs";

const head = "a".repeat(40),
  base = "b".repeat(40);
const context = {
  event: "workflow_dispatch",
  repository: "owner/kiki",
  qualified_commit_sha: head,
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
    version: 2,
    request,
    platform,
    qualified_commit_sha: head,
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
test("historical reports preserve their original context and cannot qualify a new run", () => {
  const current = authorizeRequest(authorization());
  const historical = {
    ...current,
    version: 1,
    context: {
      event: context.event,
      ref: context.ref,
      repository: context.repository,
      head,
      sourceHead: head,
      base,
      pullRequest: "",
    },
  };
  const { qualified_commit_sha, ...proof } = receipt(historical, "apple");
  const archived = { ...proof, version: 1, checkout: qualified_commit_sha };
  assert.equal(validateReceipt(historical, "apple", archived), archived);
  assert.throws(() => validateReceipt(current, "apple", archived));
  assert.throws(() =>
    qualificationGate(
      historical,
      { apple: { result: "success" } },
      { apple: archived },
    ),
  );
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
        r.qualified_commit_sha = base;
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
  value.context = { ...context, qualified_commit_sha: checkout };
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

function windowsControls(checkout = head) {
  const prebuild = {
    checkout,
    completed: true,
    exitCode: 0,
    requestedProfile: "dev (default cargo build)",
    command: [
      "cargo",
      "build",
      "--locked",
      "-p",
      "kiki-desktop",
      "--bin",
      "kiki-desktop",
      "--message-format=json",
    ],
    cwd: "/fixture",
    target: "/fixture/target",
    targetExistedBefore: false,
    artifact: {
      package: "path+fixture#kiki-desktop@0.1.0",
      fresh: false,
      executable: "/fixture/target/debug/kiki-desktop.exe",
      profile: { test: false, opt_level: "0" },
      features: ["default", "vosk-recognition"],
    },
    rust: "rustc 1.99.1 (fixture)\nhost: x86_64-pc-windows-msvc",
    cargo: "cargo 1.99.1 (fixture)",
    linker: "link.exe",
    startedAt: "2026-10-31T00:00:00.000Z",
    finishedAt: "2026-10-31T00:01:00.000Z",
  };
  return {
    report: {
      checkout,
      completed: true,
      prebuild,
      limitation: "No real console Ctrl+C experiment.",
      cases: WINDOWS_CONTROL_IDS.map((id) => ({
        id,
        outcome:
          id === "windows-regressions"
            ? "passed"
            : id === "positive"
              ? "positive"
              : "expected-negative",
        exitCode: id === "positive" || id === "windows-regressions" ? 0 : 1,
        cleanup:
          id === "occupied-cdp"
            ? "refused before native root; absent data"
            : "completed; independently observed process exit and absent data/profile",
      })),
    },
    cache: { status: "degraded", errorCode: "ENOENT" },
    before: { status: "unknown", errorCode: "UNAVAILABLE" },
    after: { status: "unknown", errorCode: "UNAVAILABLE" },
    afterPrebuild: { status: "unknown", errorCode: "UNAVAILABLE" },
  };
}

test("hosted proof requires candidate-linked prebuild and exact negative/positive cases, while unavailable cache/disk remain truthful", () => {
  assert(validateWindowsControls(head, windowsControls()));
  for (const mutate of [
    (v) => {
      v.report.checkout = base;
    },
    (v) => {
      v.report.completed = false;
    },
    (v) => {
      v.report.cases.pop();
    },
    (v) => {
      v.report.cases.reverse();
    },
    (v) => {
      v.report.cases[1].outcome = "passed";
    },
    (v) => {
      v.report.cases[1].exitCode = 0;
    },
    (v) => {
      v.report.cases[2].cleanup = "unknown";
    },
    (v) => {
      v.report.prebuild.completed = false;
    },
    (v) => {
      v.report.prebuild.checkout = base;
    },
    (v) => {
      v.report.prebuild.targetExistedBefore = true;
    },
    (v) => {
      v.report.prebuild.artifact.profile.opt_level = "3";
    },
    (v) => {
      v.report.prebuild.artifact.executable = "/outside/tool.exe";
    },
    (v) => {
      v.report.prebuild.command.push("--release");
    },
    (v) => {
      v.report.prebuild.linker = "unknown";
    },
    (v) => {
      v.cache.statistics = { inventedHits: 1 };
    },
    (v) => {
      v.after = {};
    },
    (v) => {
      delete v.afterPrebuild;
    },
    (v) => {
      v.report.limitation = "console tested";
    },
  ]) {
    const value = windowsControls();
    mutate(value);
    assert.throws(() => validateWindowsControls(head, value));
  }
});

test("Windows receipt CLI requires archived controls and prebuild diagnostics", {
  skip: process.platform === "win32" ? "POSIX mock compiler harness" : false,
}, (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-windows-proof-"));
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
    "#!/bin/sh\nprintf 'rustc 1.99.1 (fixture)\\nhost: x86_64-pc-windows-msvc\\n'\n",
  );
  chmodSync(rustc, 0o755);
  const json = (path, value) => {
    mkdirSync(join(path, ".."), { recursive: true });
    writeFileSync(path, JSON.stringify(value));
  };
  const cleanup = {
    format: "kiki-native-process-evidence/v1",
    cleanup: "completed",
  };
  json(
    join(root, "desktop/e2e/scenarios.json"),
    JSON.parse(
      readFileSync(new URL("../desktop/e2e/scenarios.json", import.meta.url)),
    ),
  );
  const scenarioCount = JSON.parse(
    readFileSync(
      new URL("../desktop/e2e/scenarios.json", import.meta.url),
      "utf8",
    ),
  ).scenarios.length;
  json(
    join(root, "desktop/test-results/native-process-evidence-final.json"),
    cleanup,
  );
  const value = authorization("windows");
  value.context = { ...context, qualified_commit_sha: checkout };
  value.approvedHead = checkout;
  value.evidence =
    value.approvedEvidence = `2026-10-31T00:00:00Z ${checkout} ${base}`;
  const request = authorizeRequest(value);
  const script = fileURLToPath(
    new URL("./platform-qualification.mjs", import.meta.url),
  );
  const env = {
    ...process.env,
    PATH: `${tools}:${process.env.PATH}`,
    QUALIFICATION_REQUEST: JSON.stringify(request),
  };
  for (const fault of [
    "none",
    "missing-cleanup",
    "stale-prebuild",
    "incomplete-prebuild",
    "wrong-positive-count",
  ]) {
    const output = join(root, fault),
      controls = join(output, "controls");
    const evidence = windowsControls(checkout);
    json(join(root, "desktop/test-results/results.json"), {
      stats: {
        expected:
          fault === "wrong-positive-count" ? scenarioCount - 1 : scenarioCount,
        unexpected: 0,
        flaky: 0,
        skipped: 0,
      },
    });
    for (const [name, data] of [
      ["report.json", evidence.report],
      ["windows-sccache.json", evidence.cache],
      ["disk-before-controls.json", evidence.before],
      ["disk-after-controls.json", evidence.after],
      ["disk-after-prebuild.json", evidence.afterPrebuild],
    ])
      json(join(controls, name), data);
    for (const id of ["desktop-prebuild", ...WINDOWS_CONTROL_IDS]) {
      const directory = join(controls, id);
      mkdirSync(directory);
      const artifact = evidence.report.prebuild.artifact;
      const text =
        id === "desktop-prebuild"
          ? `${JSON.stringify({ reason: "compiler-artifact", package_id: artifact.package, executable: artifact.executable, profile: artifact.profile, features: artifact.features, fresh: artifact.fresh, filenames: [artifact.executable], target: { name: "kiki-desktop", kind: ["bin"] } })}\n${JSON.stringify({ reason: "build-finished", success: true })}`
          : "fixture actual result";
      writeFileSync(join(directory, "stdout.log"), text);
      writeFileSync(join(directory, "stderr.log"), "");
      if (
        !["desktop-prebuild", "windows-regressions", "occupied-cdp"].includes(
          id,
        )
      ) {
        json(join(directory, "desktop-results/native-endpoints.json"), {
          fixture: true,
        });
        json(
          join(directory, "desktop-results/native-process-evidence-case.json"),
          cleanup,
        );
      }
    }
    if (fault === "stale-prebuild") {
      evidence.report.prebuild.artifact.package = "unrelated-package";
      json(join(controls, "report.json"), evidence.report);
    }
    if (fault === "incomplete-prebuild")
      writeFileSync(
        join(controls, "desktop-prebuild/stdout.log"),
        "incomplete compiler output",
      );
    if (fault === "missing-cleanup")
      rmSync(
        join(
          controls,
          "startup/desktop-results/native-process-evidence-case.json",
        ),
      );
    const invoke = () =>
      execFileSync(process.execPath, [script, "receipt", "windows", output], {
        cwd: root,
        env,
        stdio: "pipe",
      });
    if (fault === "wrong-positive-count")
      assert.throws(
        invoke,
        /Final native suite differs from fixed scenario inventory/,
      );
    else if (fault !== "none") assert.throws(invoke);
    else {
      invoke();
      const receipt = JSON.parse(
        readFileSync(join(output, "proof/receipt.json")),
      );
      assert(receipt.files.length > 10);
    }
  }
});

test("wired cache observation CLI degrades for unavailable service but fails a required report write", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-cache-step-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const script = fileURLToPath(
    new URL("./windows-hosted-observations.mjs", import.meta.url),
  );
  const invoke = (output) =>
    execFileSync(process.execPath, [script, "cache", output], {
      cwd: root,
      env: { ...process.env, PATH: "" },
      stdio: "pipe",
    });
  const output = join(root, "diagnostics");
  invoke(output);
  const report = JSON.parse(
    readFileSync(join(output, "windows-sccache.json"), "utf8"),
  );
  assert.equal(report.status, "degraded");
  assert.equal(report.errorCode, "ENOENT");
  assert.equal(report.statistics, undefined);
  const blocked = join(root, "file");
  writeFileSync(blocked, "preserve");
  assert.throws(() => invoke(blocked));
  assert.equal(readFileSync(blocked, "utf8"), "preserve");
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const statsStep = ci
    .split("- name: Capture compiler cache statistics")[1]
    .split("- name: Retain hosted setup")[0];
  assert.match(
    statsStep,
    /node scripts\/windows-hosted-observations.mjs cache logs/,
  );
  assert.doesNotMatch(statsStep, /throw|sccache --show-stats/);
});

test("wired cache observation CLI degrades for unavailable service but fails a required report write", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-cache-step-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const script = fileURLToPath(
    new URL("./windows-hosted-observations.mjs", import.meta.url),
  );
  const invoke = (output) =>
    execFileSync(process.execPath, [script, "cache", output], {
      cwd: root,
      env: { ...process.env, PATH: "" },
      stdio: "pipe",
    });
  const output = join(root, "diagnostics");
  invoke(output);
  const report = JSON.parse(
    readFileSync(join(output, "windows-sccache.json"), "utf8"),
  );
  assert.equal(report.status, "degraded");
  assert.equal(report.errorCode, "ENOENT");
  assert.equal(report.statistics, undefined);
  const blocked = join(root, "file");
  writeFileSync(blocked, "preserve");
  assert.throws(() => invoke(blocked));
  assert.equal(readFileSync(blocked, "utf8"), "preserve");
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  const statsStep = ci
    .split("- name: Capture compiler cache statistics")[1]
    .split("- name: Retain hosted setup")[0];
  assert.match(
    statsStep,
    /node scripts\/windows-hosted-observations.mjs cache logs/,
  );
  assert.doesNotMatch(statsStep, /throw|sccache --show-stats/);
});

test("trusted authorization pins a main ancestor for standalone and coordinated workers", (t) => {
  const root = mkdtempSync(join(tmpdir(), "qualification-history-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const git = (...args) =>
    execFileSync("git", args, { cwd: root, encoding: "utf8" }).trim();
  git("init", "-q", "-b", "main");
  const hooks = join(root, ".git", "empty-hooks");
  mkdirSync(hooks);
  git("config", "core.hooksPath", hooks);
  git("config", "commit.gpgSign", "false");
  git("config", "tag.gpgSign", "false");
  git("config", "user.email", "test@example.invalid");
  git("config", "user.name", "Test");
  for (const file of ["package.json", "rust-toolchain.toml"]) {
    writeFileSync(
      join(root, file),
      readFileSync(new URL(`../${file}`, import.meta.url)),
    );
  }
  git("add", ".");
  git("commit", "-qm", "target");
  const target = git("rev-parse", "HEAD");
  git("tag", "-am", "release", "release/v1");
  git("commit", "--allow-empty", "-qm", "dispatch");
  const dispatch = git("rev-parse", "HEAD");
  git("switch", "-qc", "side");
  git("commit", "--allow-empty", "-qm", "outside");
  const outside = git("rev-parse", "HEAD");
  git("switch", "-q", "main");
  git("tag", "blob", git("rev-parse", "HEAD:package.json"));
  const output = join(root, "outputs");
  const evidence = `2026-11-23T00:00:00Z qualified=${target}`;
  const authorize = (platform, input, patch = {}) => {
    writeFileSync(output, "");
    const env = {
      ...process.env,
      GITHUB_EVENT_NAME: "workflow_dispatch",
      GITHUB_REPOSITORY: "owner/kiki",
      GITHUB_ACTOR: "owner",
      GITHUB_REPOSITORY_OWNER: "owner",
      GITHUB_REF: "refs/heads/main",
      GITHUB_SHA: dispatch,
      GITHUB_RUN_ATTEMPT: "1",
      GITHUB_RUN_ID: "12",
      GITHUB_OUTPUT: output,
      GITHUB_WORKFLOW_REF: authorization(platform).workflow,
      QUALIFICATION_TARGET: input,
      QUALIFICATION_CONTEXT: "",
      QUALIFICATION_MODE: "manual",
      QUALIFICATION_COST_REVIEWED: "true",
      QUALIFICATION_EVIDENCE: evidence,
      QUALIFICATION_APPROVED_EVIDENCE: evidence,
      QUALIFICATION_APPROVED_HEAD: target,
      ...patch,
    };
    execFileSync(
      process.execPath,
      [
        fileURLToPath(new URL("./platform-qualification.mjs", import.meta.url)),
        "authorize",
        platform,
      ],
      { cwd: root, env, stdio: "pipe" },
    );
    return JSON.parse(
      readFileSync(output, "utf8")
        .split("\n")
        .find((line) => line.startsWith("request="))
        .slice(8),
    );
  };
  for (const platform of ["apple", "windows"]) {
    assert.equal(
      authorize(platform, target).context.qualified_commit_sha,
      target,
    );
  }
  const release = {
    QUALIFICATION_MODE: "release-candidate",
    GITHUB_WORKFLOW_REF: authorization("apple", "release-candidate").workflow,
  };
  const request = authorize("apple", "release/v1", release);
  git("tag", "-f", "release/v1", dispatch);
  for (const platform of ["apple", "windows"]) {
    assert.deepEqual(
      authorize(platform, "", {
        ...release,
        QUALIFICATION_CONTEXT: JSON.stringify(request.context),
      }),
      request,
    );
  }
  for (const invalid of [
    "release/v1",
    "missing",
    "blob",
    outside,
    "main",
    "HEAD~1",
    "",
  ]) {
    assert.throws(() => authorize("apple", invalid));
    assert.equal(readFileSync(output, "utf8"), "");
  }
  assert.throws(() =>
    authorize("apple", target, { GITHUB_REF: "refs/heads/topic" }),
  );
  git("switch", "--detach", target);
  assert.throws(() => authorize("apple", target));
});

test("all qualification workflows authorize main on Linux and pin the worker before candidate setup", () => {
  for (const [name, worker] of [
    ["apple", "apple"],
    ["windows", "windows"],
    ["release", "linux"],
  ]) {
    const workflow = readFileSync(
      new URL(
        `../.github/workflows/${name}-qualification.yml`,
        import.meta.url,
      ),
      "utf8",
    );
    const auth = workflow.split("\n  authorize:\n")[1].split(/^  \w+:$/m)[0];
    assert.match(auth, /runs-on: ubuntu-latest/);
    assert.match(auth, /test "\$GITHUB_REF" = refs\/heads\/main/);
    assert.match(auth, /ref: \$\{\{ github\.sha \}\}/);
    assert.match(auth, /fetch-depth: 0/);
    assert.match(auth, /QUALIFICATION_TARGET: \$\{\{ inputs\.target \}\}/);
    assert.doesNotMatch(auth, /uses: \.\/|ref: \$\{\{ inputs\./);
    const job = workflow.split(`\n  ${worker}:\n`)[1].split(/^  \w+:$/m)[0];
    assert.match(job, /needs: authorize/);
    assert.match(
      job,
      /ref: \$\{\{ needs\.authorize\.outputs\.qualified_commit_sha \}\}/,
    );
    assert.ok(
      job.indexOf("Verify the worker checkout") <
        job.indexOf("uses: ./.github/actions/"),
    );
    assert.match(
      job,
      /qualification-controller\/scripts\/platform-qualification\.mjs" receipt/,
    );
  }
});

// Candidate actions must start only after checkout has hydrated private inputs
// and removed its authentication (pinned checkout getSource finally block).
test("Windows worker prepares LFS and submodules without persistent credentials", () => {
  const workflow = readFileSync(
    new URL("../.github/workflows/windows-qualification.yml", import.meta.url),
    "utf8",
  );
  const worker = workflow.split("\n  windows:\n")[1];
  assert.ok(worker);
  const checkout = worker.split("    steps:\n")[1].split("\n      - name:")[0];
  assert.match(
    checkout,
    /uses: actions\/checkout@d23441a48e516b6c34aea4fa41551a30e30af803/,
  );
  assert.match(
    checkout,
    /ref: \$\{\{ needs.authorize.outputs.qualified_commit_sha \}\}/,
  );
  assert.match(checkout, /lfs: true/);
  assert.match(checkout, /submodules: recursive/);
  assert.match(checkout, /persist-credentials: false/);
  assert.match(worker, /CARGO_TERM_COLOR: always/);
  assert.match(worker, /CARGO_INCREMENTAL: "0"/);
  assert.ok(
    worker.indexOf("persist-credentials: false") <
      worker.indexOf("uses: ./.github/actions/setup-node"),
  );
});
