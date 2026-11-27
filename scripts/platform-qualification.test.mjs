import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import {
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
  authorizeQualification,
  authorizeRequest,
  qualificationGate,
  validateReceipt,
  validateRequest,
  validateWindowsControls,
  verifyQualificationArtifacts,
  WINDOWS_CONTROL_IDS,
  workloadProof,
  writeQualificationReceipt,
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

function receiptCommands(cwd, host, { checkout = head, changed = "" } = {}) {
  return (command, args, options) => {
    assert.deepEqual(options, { cwd, encoding: "utf8" });
    switch ([command, ...args].join(" ")) {
      case "git rev-parse HEAD":
        return `${checkout}\n`;
      case "git diff HEAD --name-only":
        return changed;
      case "rustc -vV":
        return `rustc 1.99.1 (fixture)\nhost: ${host}\n`;
      default:
        assert.fail([command, ...args].join(" "));
    }
  };
}

test("receipt and gate reject missing or altered same-run proof", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-qualification-proof-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const value = authorization();
  value.expectedTools.node = process.version;
  const request = authorizeRequest(value);
  const output = join(root, "apple");
  mkdirSync(join(output, "workload"), { recursive: true });
  writeFileSync(
    join(output, "workload/report.json"),
    JSON.stringify({
      checkout: head,
      completed: true,
      laneQualified: true,
      appleCoverage: { laneQualified: true },
    }),
  );
  const produce = (checkout) =>
    writeQualificationReceipt(request, "apple", output, {
      cwd: root,
      run: receiptCommands(root, "aarch64-apple-darwin", { checkout }),
    });
  assert.throws(() => produce(base), { code: "ERR_ASSERTION" });
  produce(head);

  const proof = JSON.parse(
    readFileSync(join(output, "proof/receipt.json"), "utf8"),
  );
  // Model the exact artifact download layout.
  for (const file of proof.files) {
    const archivedPath = join(output, file.path);
    writeFileSync(archivedPath, readFileSync(join(output, "proof", file.path)));
  }
  const receiptPath = join(output, "receipt.json");
  writeFileSync(receiptPath, JSON.stringify(proof));
  const gate = () =>
    verifyQualificationArtifacts(request, root, {
      apple: { result: "success" },
    });
  gate();

  const evidence = join(output, proof.files[0].path);
  writeFileSync(evidence, Buffer.alloc(proof.files[0].bytes));
  assert.throws(gate, /Evidence digest differs/);
  rmSync(evidence);
  assert.throws(gate, { code: "ENOENT" });
  rmSync(receiptPath);
  assert.throws(gate, { code: "ENOENT" });
  assert.throws(() => produce(head), { code: "EEXIST" });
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

test("Windows receipt requires archived controls and prebuild diagnostics", (t) => {
  const root = mkdtempSync(join(tmpdir(), "kiki-windows-proof-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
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
  const value = authorization("windows");
  value.expectedTools.node = process.version;
  const request = authorizeRequest(value);
  const checkout = head;
  for (const fault of [
    "none",
    "missing-cleanup",
    "stale-prebuild",
    "incomplete-prebuild",
    "wrong-positive-count",
    "failed-final-cleanup",
    "changed-tracked-input",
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
    json(
      join(root, "desktop/test-results/native-process-evidence-final.json"),
      {
        ...cleanup,
        cleanup: fault === "failed-final-cleanup" ? "failed" : "completed",
      },
    );
    const invoke = () =>
      writeQualificationReceipt(request, "windows", output, {
        cwd: root,
        run: receiptCommands(root, "x86_64-pc-windows-msvc", {
          changed:
            fault === "changed-tracked-input" ? "desktop/index.html\n" : "",
        }),
      });
    if (fault === "wrong-positive-count")
      assert.throws(
        invoke,
        /Final native suite differs from fixed scenario inventory/,
      );
    else if (fault === "changed-tracked-input")
      assert.throws(invoke, /Native qualification changed tracked inputs/);
    else if (fault === "failed-final-cleanup")
      assert.throws(invoke, /cleanup/i);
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

test("trusted authorization pins a main ancestor for standalone and coordinated workers", () => {
  const target = head;
  const dispatch = base;
  const outside = "d".repeat(40);
  const tagObject = "e".repeat(40);
  const blobObject = "f".repeat(40);
  const releaseRef = "refs/tags/release/v1";
  const refs = new Map([
    [releaseRef, tagObject],
    ["refs/tags/blob", blobObject],
  ]);
  const evidence = `2026-11-23T00:00:00Z qualified=${target}`;
  const calls = [];
  let checkout = dispatch;
  const commitLookup = (revision) => [
    "rev-parse",
    "--verify",
    "--end-of-options",
    `${revision}^{commit}`,
  ];
  const run = (command, args, options) => {
    assert.equal(command, "git");
    calls.push(args);
    const [operation, ...parameters] = args;
    switch (operation) {
      case "check-ref-format":
        assert.match(parameters[0], /^refs\/tags\//);
        return "";
      case "show-ref": {
        const ref = parameters[2];
        assert.deepEqual(parameters, ["--verify", "--hash", ref]);
        if (!refs.has(ref)) throw new Error("Unknown tag");
        return refs.get(ref);
      }
      case "rev-parse": {
        if (parameters[0] === "HEAD") return checkout;
        const revision = parameters[2].replace(/\^\{commit\}$/, "");
        assert.deepEqual(args, commitLookup(revision));
        if (revision === tagObject) return target;
        if ([target, dispatch, outside].includes(revision)) return revision;
        throw new Error("Not a commit");
      }
      case "merge-base":
        assert.deepEqual(parameters, [
          "--is-ancestor",
          parameters[1],
          dispatch,
        ]);
        if (parameters[1] === outside) throw new Error("Not a main ancestor");
        return "";
      case "show": {
        const [revision, file] = parameters[0].split(":");
        assert.ok([target, dispatch].includes(revision));
        assert.equal(options, undefined);
        return readFileSync(new URL(`../${file}`, import.meta.url));
      }
      default:
        assert.fail(args.join(" "));
    }
  };
  const authorize = (platform, input, patch = {}) => {
    calls.length = 0;
    return authorizeQualification(
      platform,
      {
        GITHUB_EVENT_NAME: "workflow_dispatch",
        GITHUB_REPOSITORY: "owner/kiki",
        GITHUB_ACTOR: "owner",
        GITHUB_REPOSITORY_OWNER: "owner",
        GITHUB_REF: "refs/heads/main",
        GITHUB_SHA: dispatch,
        GITHUB_RUN_ATTEMPT: "1",
        GITHUB_RUN_ID: "12",
        GITHUB_WORKFLOW_REF: authorization(platform).workflow,
        QUALIFICATION_TARGET: input,
        QUALIFICATION_MODE: "manual",
        QUALIFICATION_COST_REVIEWED: "true",
        QUALIFICATION_EVIDENCE: evidence,
        QUALIFICATION_APPROVED_EVIDENCE: evidence,
        QUALIFICATION_APPROVED_HEAD: target,
        ...patch,
      },
      run,
    );
  };
  const pinnedCalls = [
    ["rev-parse", "HEAD"],
    commitLookup(target),
    ["merge-base", "--is-ancestor", target, dispatch],
    ["show", `${target}:rust-toolchain.toml`],
    ["show", `${target}:package.json`],
  ];
  for (const platform of ["apple", "windows"]) {
    assert.equal(
      authorize(platform, target).context.qualified_commit_sha,
      target,
    );
    assert.deepEqual(calls, pinnedCalls);
  }
  const release = {
    QUALIFICATION_MODE: "release-candidate",
    GITHUB_WORKFLOW_REF: authorization("apple", "release-candidate").workflow,
  };
  const request = authorize("apple", "release/v1", release);
  assert.equal(request.context.qualified_commit_sha, target);
  assert.deepEqual(calls, [
    pinnedCalls[0],
    ["check-ref-format", releaseRef],
    ["show-ref", "--verify", "--hash", releaseRef],
    commitLookup(tagObject),
    ...pinnedCalls.slice(2),
  ]);
  refs.set(releaseRef, dispatch);
  for (const platform of ["apple", "windows"]) {
    assert.deepEqual(
      authorize(platform, "release/v1", {
        ...release,
        QUALIFICATION_CONTEXT: JSON.stringify(request.context),
      }),
      request,
    );
    assert.deepEqual(calls, pinnedCalls);
  }
  for (const [invalid, reason] of [
    ["release/v1", /Released commit differs/],
    ["missing", /Unknown tag/],
    ["blob", /Not a commit/],
    [tagObject, /Expected a commit object/],
    [outside, /Not a main ancestor/],
    ["main", /Unknown tag/],
    ["HEAD~1", /Unknown tag/],
    ["", /Missing or malformed qualification target/],
  ]) {
    assert.throws(() => authorize("apple", invalid), reason);
  }
  assert.throws(() =>
    authorize("apple", target, { GITHUB_REF: "refs/heads/topic" }),
  );
  checkout = target;
  assert.throws(() => authorize("apple", target), /Dispatch checkout differs/);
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
