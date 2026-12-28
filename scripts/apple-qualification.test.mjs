import assert from "node:assert/strict";
import childProcess from "node:child_process";
import { EventEmitter } from "node:events";
import fs, {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join } from "node:path";
import test from "node:test";
import timers, { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { runOwnedCommand } from "./apple-command.mjs";
import {
  nativeSmoke,
  validateRuntimeResources,
} from "./apple-native-smoke.mjs";
import {
  desktopTestArtifact,
  IGNORED,
  IOS_TARGET,
  MAC_TARGET,
  NATIVE_FAMILIES,
  parseTests,
  probeAppleSelection,
  validateActivation,
  validateAppleTools,
  validateNativeResults,
} from "./apple-qualification.mjs";
import { assertWorkerAuthorization } from "./qualification-workflow-assertions.mjs";

test("qualification requires one owner dispatch with exact revisions and released evidence", () => {
  const head = "a".repeat(40),
    base = "b".repeat(40),
    checkout = "c".repeat(40);
  const evidence = `2026-10-30T04:19:54Z fresh included usage and bounded cost/overage review; source ${head} base ${base} checkout ${checkout}`;
  const value = {
    event: "workflow_dispatch",
    actor: "owner",
    owner: "owner",
    runAttempt: "1",
    repository: "owner/kiki",
    ref: "refs/heads/topic",
    callerWorkflow:
      "owner/kiki/.github/workflows/apple-qualification.yml@refs/heads/topic",
    head,
    base,
    checkout,
    approvedHead: head,
    costReviewed: "true",
    evidence,
    approvedEvidence: evidence,
  };
  assert.equal(validateActivation(value), true);
  for (const patch of [
    { event: "pull_request", label: "qualify-apple" },
    { event: "push" },
    { event: "workflow_call" },
    { event: "pull_request_target" },
    { actor: "other" },
    { owner: "" },
    { runAttempt: "2" },
    { runAttempt: undefined },
    {
      callerWorkflow: "owner/kiki/.github/workflows/other.yml@refs/heads/topic",
    },
    { callerWorkflow: undefined },
    { costReviewed: "false" },
    { costReviewed: undefined },
    { approvedHead: base },
    { approvedHead: "" },
    { head: "" },
    { head: "0".repeat(40), approvedHead: "0".repeat(40) },
    { base: "" },
    { checkout: "" },
    { evidence: " " },
    { approvedEvidence: `${evidence} changed` },
    {
      evidence: evidence.replace(head, "missing"),
      approvedEvidence: evidence.replace(head, "missing"),
    },
    {
      evidence: evidence.replace(base, "missing"),
      approvedEvidence: evidence.replace(base, "missing"),
    },
    {
      evidence: evidence.replace(checkout, "missing"),
      approvedEvidence: evidence.replace(checkout, "missing"),
    },
    {
      evidence: evidence.replace("2026-10-30T", "undated "),
      approvedEvidence: evidence.replace("2026-10-30T", "undated "),
    },
  ])
    assert.throws(() => validateActivation({ ...value, ...patch }));
});

test("independent Apple entrypoint retains native workload and diagnostics", () => {
  const workflow = readFileSync(
    new URL("../.github/workflows/apple-qualification.yml", import.meta.url),
    "utf8",
  );
  assert.match(workflow, /workflow_call:/);
  assert.match(workflow, /workflow_dispatch:/);
  assert.doesNotMatch(workflow, /^ {2}(pull_request|push|schedule):/m);
  assert.match(workflow, /platform-qualification.mjs authorize apple/);
  assert.equal((workflow.match(/runs-on: macos-15/g) || []).length, 1);
  assertWorkerAuthorization(workflow, "apple");
  assert.match(workflow, /apple-qualification.mjs harness/);
  assert.match(workflow, /apple-qualification.mjs run/);
  assert.match(workflow, /if-no-files-found: error/);
  assert.match(workflow, /QUALIFICATION_REQUEST:/);
});

test("both Apple activation paths prepare cold dependencies before the offline feature harness", () => {
  const workflow = readFileSync(
    new URL("../.github/workflows/apple-qualification.yml", import.meta.url),
    "utf8",
  );
  const features = readFileSync(
    new URL("./ci-coverage.test.mjs", import.meta.url),
    "utf8",
  )
    .split("function cliRuntimeFeatures(")[1]
    .split("test(")[0];
  assert.match(features, /"--locked"/);
  assert.match(features, /"--offline"/);
  const target = features.match(/"--target",\s*"([^"]+)"/)[1];
  const steps = workflow
    .split("\n  apple:\n")[1]
    .split(/\n {6}- /)
    .slice(1);
  let prepared = false;
  let reachedHarness = false;
  for (const step of steps) {
    const command = step.match(/^ {8}run: (.+)$/m)?.[1];
    if (command?.startsWith("cargo fetch ")) {
      const args = command.split(/\s+/);
      if (args.includes(target)) {
        assert(
          args.includes("--locked"),
          "Preparation must retain lockfile identity",
        );
        assert(
          !args.includes("--offline"),
          "Cold preparation must permit downloads",
        );
        assert.doesNotMatch(step, /^ {8}(if|continue-on-error):/m);
        prepared = true;
      }
    }
    if (command?.includes("apple-qualification.mjs harness")) {
      assert(
        prepared,
        "Cold offline Linux CLI feature check requires locked dependencies before the Apple harness",
      );
      reachedHarness = true;
    }
  }
  assert(reachedHarness);
  assert.match(workflow, /workflow_dispatch:/);
  assert.match(workflow, /workflow_call:/);
});

const fixtureRoot = process.env.KIKI_APPLE_HARNESS_DIAGNOSTICS ?? tmpdir();
if (process.env.KIKI_APPLE_HARNESS_DIAGNOSTICS !== undefined) {
  assert(
    isAbsolute(fixtureRoot),
    "Private harness fixture directory must be absolute",
  );
  let directory;
  try {
    directory = lstatSync(fixtureRoot);
  } catch (cause) {
    throw new Error("Private harness fixture directory must already exist", {
      cause,
    });
  }
  assert(
    directory.isDirectory() && !directory.isSymbolicLink(),
    "Private harness fixture directory must be a real directory",
  );
}
// Each test exclusively creates its own child allocation; never reuse root data.
const workspace = fileURLToPath(new URL("../", import.meta.url)).replace(
  /\/$/,
  "",
);
const resources = [
  "contracts/intents/_grammar_tokens.json",
  "contracts/intents/_recipient_map.json",
  ...["atc", "awacs", "carrier", "flight", "groundcrew", "jtac", "tanker"].map(
    (name) => `contracts/intents/common/${name}.json`,
  ),
  "contracts/intents/f-14/jester.json",
];

// Copy only the bounded runtime inputs; these fixtures contain no checkout or user data.
function resourceFixture() {
  const fixture = mkdtempSync(join(fixtureRoot, "kiki-apple-input-test-"));
  mkdirSync(join(fixture, "kiki-rio"));
  for (const resource of resources) {
    mkdirSync(dirname(join(fixture, resource)), { recursive: true });
    writeFileSync(
      join(fixture, resource),
      readFileSync(join(workspace, resource)),
    );
  }
  return fixture;
}

const tools = () => ({
  platform: "darwin",
  arch: "arm64",
  xcode: "Xcode 26.3\nBuild version 17C",
  sdk: "26.2",
  runtimes: {
    runtimes: [
      {
        isAvailable: true,
        version: "26.0.1",
        identifier: "com.apple.CoreSimulator.SimRuntime.iOS-26-0",
      },
    ],
  },
  targets: `${MAC_TARGET}\n${IOS_TARGET}`,
  wrapper: "",
  workspaceWrapper: "",
});

test("preflight rejects wrong host, SDK, runtime, target and wrappers", () => {
  assert.equal(validateAppleTools(tools()).arch, "arm64");
  for (const patch of [
    { platform: "linux" },
    { arch: "x64" },
    { xcode: "Xcode 16.4" },
    { sdk: "18.5" },
    { runtimes: { runtimes: [] } },
    { targets: MAC_TARGET },
    { wrapper: "sccache" },
    { workspaceWrapper: "cache" },
  ])
    assert.throws(() => validateAppleTools({ ...tools(), ...patch }));
});

const developer = "/Applications/Xcode_26.3.app/Contents/Developer";
function selectionProbe(overrides = {}) {
  const calls = [];
  const values = {
    developer,
    xcode: tools().xcode,
    "swift-path": `${developer}/Toolchains/XcodeDefault.xctoolchain/usr/bin/swiftc`,
    "simulator-sdk-path": `${developer}/Platforms/iPhoneSimulator.platform/Developer/SDKs/iPhoneSimulator26.2.sdk`,
    "simulator-sdk": "26.2",
  };
  return {
    calls,
    run: async (name, executable, args, env) => {
      calls.push({ name, executable, args, env });
      return Object.hasOwn(overrides, name)
        ? overrides[name]
        : `${values[name.replace(/^(selected|system)-/, "")]}\n`;
    },
  };
}

test("preflight verifies matching selected and system toolchains without inherited overrides", async () => {
  const env = {
    DEVELOPER_DIR: developer,
    SDKROOT: "/ambient/sdk",
    PATH: "/usr/bin",
    CARGO_BUILD_JOBS: "2",
  };
  const before = { ...env };
  const probe = selectionProbe();
  const result = await probeAppleSelection(probe.run, env);
  assert.deepEqual(result.selected, result.system);
  assert.equal(result.system.sdk, "26.2");
  assert.equal(probe.calls.length, 10);
  assert.deepEqual(env, before);
  for (const call of probe.calls) {
    assert.equal(call.env.PATH, env.PATH);
    assert.equal(call.env.CARGO_BUILD_JOBS, "2");
    if (call.name.startsWith("system-")) {
      assert.equal(Object.hasOwn(call.env, "DEVELOPER_DIR"), false);
      assert.equal(Object.hasOwn(call.env, "SDKROOT"), false);
    } else {
      assert.equal(call.env.DEVELOPER_DIR, developer);
      assert.equal(call.env.SDKROOT, env.SDKROOT);
    }
  }
  assert.deepEqual(
    probe.calls.slice(0, 5).map(({ executable, args }) => [executable, args]),
    [
      ["/usr/bin/xcode-select", ["-p"]],
      ["/usr/bin/xcodebuild", ["-version"]],
      ["/usr/bin/xcrun", ["--find", "swiftc"]],
      ["/usr/bin/xcrun", ["--sdk", "iphonesimulator", "--show-sdk-path"]],
      ["/usr/bin/xcrun", ["--sdk", "iphonesimulator", "--show-sdk-version"]],
    ],
  );
});

test("preflight rejects selected26/system16 before proceeding beyond selection probes", async () => {
  // The original override-only preflight accepts this selected identity.
  validateAppleTools(tools());
  const probe = selectionProbe({
    "system-developer": "/Applications/Xcode_16.4.app/Contents/Developer\n",
  });
  await assert.rejects(
    probeAppleSelection(probe.run, { DEVELOPER_DIR: developer }),
    /system Xcode developer directory differs/,
  );
  assert.equal(probe.calls.length, 6);
});

for (const [name, value] of [
  ["selected-developer", ""],
  ["system-developer", "relative/path"],
  ["system-developer", `${developer}/../Developer`],
  ["system-developer", `${developer}\nextra`],
  ["selected-xcode", "Xcode 16.4\nBuild version 16F6"],
  ["system-xcode", "Xcode 26.3"],
  ["system-xcode", "Xcode 26.3\nBuild version different"],
  ["selected-swift-path", ""],
  ["system-swift-path", "/other/Toolchains/default/usr/bin/swiftc"],
  ["selected-simulator-sdk-path", "relative.sdk"],
  ["system-simulator-sdk-path", ""],
  [
    "system-simulator-sdk-path",
    `${developer}/Platforms/iPhoneOS.platform/Developer/SDKs/iPhoneOS26.2.sdk`,
  ],
  [
    "system-simulator-sdk-path",
    `${developer}/Platforms/iPhoneSimulator.platform/Developer/SDKs/iPhoneSimulator26.1.sdk`,
  ],
  ["selected-simulator-sdk", ""],
  ["system-simulator-sdk", "26garbage"],
  ["system-simulator-sdk", "18.5"],
  ["system-simulator-sdk", "26.1"],
  ["selected-developer", "x".repeat(4097)],
]) {
  test(`preflight rejects missing, malformed or mismatched identity: ${name} ${value.slice(0, 30)}`, async () => {
    const probe = selectionProbe({ [name]: value });
    await assert.rejects(
      probeAppleSelection(probe.run, { DEVELOPER_DIR: developer }),
    );
    assert(probe.calls.length <= 10);
  });
}

test("preflight rejects absent developer override without executing tools", async () => {
  const probe = selectionProbe();
  await assert.rejects(
    probeAppleSelection(probe.run, {}),
    /selected developer directory/,
  );
  assert.deepEqual(probe.calls, []);
});

test("inventory and execution proof reject silently absent or ignored native tests", () => {
  const names = NATIVE_FAMILIES.map((family) => `${family}actual_case`);
  const ignored = Object.keys(IGNORED);
  const inventory = [...names, ...ignored];
  const output =
    [
      ...names.map((name) => `test ${name} ... ok`),
      ...ignored.map((name) => `test ${name} ... ignored, explicit owner`),
    ].join("\n") +
    `\ntest result: ok. ${names.length} passed; 0 failed; ${ignored.length} ignored; 0 measured; 0 filtered out;\n`;
  assert.equal(
    Object.keys(validateNativeResults(inventory, ignored, output)).length,
    inventory.length,
  );
  assert.equal(
    Object.keys(
      validateNativeResults(
        inventory,
        ignored,
        output.replace(" ... ok", " - should panic ... ok"),
      ),
    ).length,
    inventory.length,
  );
  assert.throws(() =>
    validateNativeResults(
      inventory,
      ignored,
      output.replace(" ... ok", " ... FAILED"),
    ),
  );
  assert.throws(() =>
    validateNativeResults(
      inventory,
      ignored,
      output.replace(" ... ok", " ... ignored"),
    ),
  );
  assert.throws(() =>
    validateNativeResults(
      inventory,
      ignored,
      output.split("\n").slice(1).join("\n"),
    ),
  );
  assert.throws(() => validateNativeResults(names.slice(1), [], output));
  assert.throws(() =>
    validateNativeResults(inventory, [...ignored, "unowned::test"], output),
  );
  assert.throws(() => parseTests("0 tests, 0 benchmarks"));
  assert.throws(() => parseTests("one: test\none: test"));
  assert.deepEqual(parseTests("one: test\n1 test, 0 benchmarks"), ["one"]);
});

test("native inventory admits ignored integration tests with external fixture requirements", () => {
  const passed = NATIVE_FAMILIES.map((family) => `${family}actual_case`);
  const ignored = [
    "client::tests::local_connect_and_recover_leave_the_former_voice_socket_idle",
    "client_transport::owned_general_discards_capture_when_launch_retires_during_begin",
    "frontend_rio::cli::tests::cli_preview_cancel_confirm_and_replacement",
    "frontend_rio::foreground::tests::general_recovery_reuses_the_child_after_device_selection_and_disconnect",
  ];
  const output = [
    ...passed.map((name) => `test ${name} ... ok`),
    ...ignored.map((name) => `test ${name} ... ignored, external fixture`),
    `test result: ok. ${passed.length} passed; 0 failed; ${ignored.length} ignored; 0 measured; 0 filtered out;`,
  ].join("\n");
  const outcomes = validateNativeResults(
    [...passed, ...ignored],
    ignored,
    output,
  );
  for (const name of ignored) assert.equal(outcomes[name], "ignored");
});

test("Cargo discovery requires the executable binary test target", () => {
  const artifact = {
    reason: "compiler-artifact",
    target: { name: "kiki-desktop", kind: ["bin"] },
    profile: { test: true },
    executable: "/owned/desktop-test",
  };
  assert.equal(
    desktopTestArtifact(JSON.stringify(artifact)),
    artifact.executable,
  );
  for (const value of [
    { ...artifact, target: { name: "kiki_desktop_lib", kind: ["lib"] } },
    { ...artifact, profile: { test: false } },
    { ...artifact, executable: null },
  ])
    assert.throws(() => desktopTestArtifact(JSON.stringify(value)));
  assert.throws(() =>
    desktopTestArtifact(
      `${JSON.stringify(artifact)}\n${JSON.stringify(artifact)}`,
    ),
  );
});

test("command controller preserves failures and bounds a hung process", async (t) => {
  if (process.platform === "win32")
    return t.skip("Requires POSIX process groups and signals");
  const directory = mkdtempSync(join(fixtureRoot, "kiki-apple-command-test-"));
  const originalSpawn = childProcess.spawn;
  const groups = [];
  childProcess.spawn = (...args) => {
    const child = originalSpawn(...args);
    const record = { child, pid: child.pid };
    record.onExit = (code, signal) => {
      record.exit = { code, signal };
    };
    record.onError = (error) => {
      record.spawnError = error.message;
    };
    child.once("exit", record.onExit);
    child.once("error", record.onError);
    groups.push(record);
    return child;
  };
  syncBuiltinESMExports();
  let operationError;
  try {
    const run = (name, source, timeoutMs = 2_000) =>
      runOwnedCommand(process.execPath, ["-e", source], {
        cwd: directory,
        env: { PATH: process.env.PATH },
        stdoutPath: join(directory, `${name}.stdout`),
        stderrPath: join(directory, `${name}.stderr`),
        timeoutMs,
      });
    assert.match(await run("pass", "console.log('observed')"), /observed/);
    await assert.rejects(
      run("fail", "console.error('failure retained'); process.exit(7)"),
      /command failed/,
    );
    assert.match(
      readFileSync(join(directory, "fail.stderr"), "utf8"),
      /failure retained/,
    );
    await assert.rejects(
      run("timeout", "setInterval(()=>{},100)", 100),
      /timed out/,
    );
    await assert.rejects(
      run(
        "descendant",
        "require('node:child_process').spawn(process.execPath,['-e','setInterval(()=>{},100)'],{stdio:'ignore'}).unref()",
      ),
      /owned descendants/,
    );
  } catch (error) {
    operationError = error;
  } finally {
    childProcess.spawn = originalSpawn;
    syncBuiltinESMExports();
  }
  const receipts = [];
  const cleanupErrors = [];
  for (const record of groups) {
    const receipt = { pid: record.pid, exit: record.exit };
    const alive = () => {
      try {
        process.kill(-record.pid, 0);
        return true;
      } catch (error) {
        if (error.code === "ESRCH") return false;
        throw error;
      }
    };
    try {
      assert(record.pid, "Owned host fixture must have a PID");
      if (alive()) process.kill(-record.pid, "SIGKILL");
      const deadline = Date.now() + 3_000;
      while (!record.exit && !record.spawnError && Date.now() < deadline)
        await delay(25);
      assert(record.exit, "Outer cleanup must observe the direct child exit");
      while (alive() && Date.now() < deadline) await delay(25);
      assert(!alive(), "Outer cleanup must prove the owned group absent");
      receipt.exit = record.exit;
      receipt.groupAbsent = true;
    } catch (error) {
      cleanupErrors.push(error);
      receipt.cleanupError = error.stack ?? String(error);
    } finally {
      record.child.off("exit", record.onExit);
      record.child.off("error", record.onError);
    }
    receipts.push(receipt);
  }
  const evidencePath = join(directory, "owned-groups.json");
  writeFileSync(evidencePath, JSON.stringify(receipts, null, 2));
  console.log(`Command host ownership evidence: ${evidencePath}`);
  if (cleanupErrors.length)
    throw new AggregateError(
      [...(operationError ? [operationError] : []), ...cleanupErrors],
      "Owned host test cleanup unproved",
    );
  if (operationError) throw operationError;
  assert.equal(groups.length, 4, "All four owned host cases must be observed");
});

// No OS signals: model the exit/reap boundary and reject any unowned target.
test("command cleanup observes child exit before proving group absence", async (t) => {
  for (const mode of [
    "delayed-exit",
    "immediate-exit",
    "denied-before-signal",
    "denied-after-exit",
    "ignores-interrupt",
    "descendant-survives",
    "absent-without-exit",
    "spawn-failure",
    "cleanup-only",
    "unreaped-after-kill",
    "interrupted",
  ]) {
    await t.test(mode, async () => {
      const directory = mkdtempSync(join(fixtureRoot, "kiki-command-order-"));
      const originalSpawn = childProcess.spawn;
      const originalKill = process.kill;
      const originalDelay = timers.setTimeout;
      const originalNow = Date.now;
      const child = new EventEmitter();
      const ownedPid = 123456789;
      if (mode !== "spawn-failure") child.pid = ownedPid;
      const signals = [];
      const observations = [];
      const probesBeforeExit = [];
      let signalledAt;
      const denied = Object.assign(new Error("cleanup probe denied"), {
        code: "EPERM",
      });
      const spawnFailure = Object.assign(new Error("command missing"), {
        code: "ENOENT",
      });
      const unrelated = () => {};
      process.on("SIGINT", unrelated);
      process.on("SIGTERM", unrelated);
      const listeners = new Map(
        ["SIGINT", "SIGTERM"].map((event) => [event, process.listeners(event)]),
      );
      let now = 0;
      let phase = "running";
      let reaped = false;
      let alive = mode !== "absent-without-exit";
      let interrupted = false;
      let probes = 0;
      const exit = (code, signal) => {
        reaped = true;
        observations.push("exit");
        child.emit("exit", code, signal);
      };
      childProcess.spawn = (_executable, _args, options) => {
        assert.equal(options.detached, true);
        return child;
      };
      process.kill = (pid, signal) => {
        assert.equal(pid, -ownedPid, "Never signal an unrelated process");
        if (signal === 0) {
          observations.push(`probe:${phase}:${reaped}`);
          probes++;
          if (phase === "SIGINT" && !reaped) probesBeforeExit.push(now);
          if (
            mode === "denied-before-signal" ||
            (mode === "cleanup-only" && probes > 1) ||
            (mode === "denied-after-exit" && reaped)
          )
            throw denied;
          if (
            phase !== "running" &&
            !reaped &&
            !["ignores-interrupt", "unreaped-after-kill"].includes(mode)
          )
            throw denied;
          if (!alive)
            throw Object.assign(new Error("absent"), { code: "ESRCH" });
          return true;
        }
        assert(["SIGINT", "SIGKILL"].includes(signal));
        signals.push(signal);
        if (signal === "SIGINT") signalledAt = now;
        phase = signal;
        if (mode === "immediate-exit" && signal === "SIGINT") {
          alive = false;
          exit(null, "SIGINT");
        }
        return true;
      };
      timers.setTimeout = async (milliseconds) => {
        now += milliseconds;
        await Promise.resolve();
        if (mode === "spawn-failure" && phase === "running") {
          phase = "spawn-error";
          child.emit("error", spawnFailure);
        } else if (
          ["descendant-survives", "cleanup-only"].includes(mode) &&
          !reaped
        ) {
          if (mode === "cleanup-only") alive = false;
          exit(0, null); // Descendant mode keeps the group after the leader exits.
        } else if (
          mode === "interrupted" &&
          !interrupted &&
          phase === "running"
        ) {
          interrupted = true;
          process.emit("SIGTERM");
        } else if (phase === "SIGKILL") {
          alive = false;
          if (!reaped && mode !== "unreaped-after-kill") exit(null, "SIGKILL");
        } else if (
          phase === "SIGINT" &&
          !["ignores-interrupt", "unreaped-after-kill"].includes(mode) &&
          !reaped
        ) {
          alive = false;
          exit(null, "SIGINT");
        }
      };
      Date.now = () => now;
      syncBuiltinESMExports();
      try {
        let failure;
        try {
          await runOwnedCommand("fake-owned-command", [], {
            cwd: directory,
            env: {},
            stdoutPath: join(directory, "stdout"),
            stderrPath: join(directory, "stderr"),
            timeoutMs: 100,
          });
        } catch (error) {
          failure = error;
        }
        assert(
          failure,
          "A failed operation can never become successful cleanup",
        );
        assert(
          now <= 12_100,
          "Cleanup must retain the existing10s/2s ceilings",
        );
        if (mode === "spawn-failure") {
          assert.equal(failure, spawnFailure);
          assert.deepEqual(signals, []);
          assert.equal(observations.length, 0);
        } else if (mode === "cleanup-only") {
          assert.equal(failure, denied);
          assert.deepEqual(signals, []);
        } else if (
          [
            "unreaped-after-kill",
            "denied-before-signal",
            "denied-after-exit",
            "absent-without-exit",
          ].includes(mode)
        ) {
          assert(failure instanceof AggregateError);
          assert.match(failure.errors[0].message, /timed out/);
          assert.equal(failure.cause, failure.errors[0]);
          assert.doesNotMatch(
            String(failure),
            /timed out/,
            "Unknown cleanup must not satisfy the timeout-only regression",
          );
          if (["absent-without-exit", "unreaped-after-kill"].includes(mode)) {
            assert.match(failure.errors[1].message, /child.*exit/i);
            assert.deepEqual(
              signals,
              mode === "absent-without-exit" ? [] : ["SIGINT", "SIGKILL"],
            );
          } else assert.equal(failure.errors[1], denied);
          if (mode === "denied-before-signal") assert.deepEqual(signals, []);
        } else {
          assert(!(failure instanceof AggregateError));
          assert.match(
            failure.message,
            mode === "descendant-survives"
              ? /owned descendants/
              : mode === "interrupted"
                ? /interrupted/
                : /timed out/,
          );
          assert(reaped, "Owned child exit must be observed before completion");
          assert.equal(alive, false);
          if (["ignores-interrupt", "descendant-survives"].includes(mode))
            assert.deepEqual(signals, ["SIGINT", "SIGKILL"]);
          else assert.deepEqual(signals, ["SIGINT"]);
          assert(
            probesBeforeExit.every((time) => time - signalledAt >= 10_000),
            "Only an expired grace allows a probe before the child exits",
          );
        }
        for (const [event, baseline] of listeners)
          assert.deepEqual(process.listeners(event), baseline);
      } finally {
        childProcess.spawn = originalSpawn;
        process.kill = originalKill;
        timers.setTimeout = originalDelay;
        Date.now = originalNow;
        syncBuiltinESMExports();
        for (const [event, baseline] of listeners)
          for (const listener of process.listeners(event))
            if (!baseline.includes(listener)) process.off(event, listener);
        process.off("SIGINT", unrelated);
        process.off("SIGTERM", unrelated);
      }
    });
  }
});

test("native smoke requires real health plus normal shutdown, and retains early-exit diagnostics", async (t) => {
  if (process.platform === "win32")
    return t.skip("Requires POSIX process groups and signals");
  const diagnostics = mkdtempSync(join(fixtureRoot, "kiki-apple-smoke-test-"));
  const source = `const http=require('node:http'); const server=http.createServer((req,res)=>{res.statusCode=req.url==='/v1/state'&&req.headers.authorization!=='Bearer '+process.env.KIKI_IPC_TOKEN?401:200;res.setHeader('content-type','application/json');res.end(JSON.stringify({status:'ok',uptime_seconds:1}));}); server.listen(Number(process.env.CORE_HTTP_PORT),'127.0.0.1');process.on('SIGINT',()=>server.close(()=>process.exit(0)));`;
  const result = await nativeSmoke({
    name: "normal",
    executable: process.execPath,
    args: ["-e", source],
    diagnostics,
    workspace,
    timeoutMs: 2_000,
  });
  assert.equal(result.success, true);
  assert.equal(result.authenticatedReadiness, true);
  await assert.rejects(
    nativeSmoke({
      name: "wrong-owner",
      executable: process.execPath,
      args: ["-e", source.replace("?401:200", "?200:200")],
      diagnostics,
      workspace,
      timeoutMs: 2_000,
    }),
    /reject unauthenticated/,
  );
  await assert.rejects(
    nativeSmoke({
      name: "early",
      executable: process.execPath,
      args: ["-e", "console.error('early diagnostic');process.exit(4)"],
      diagnostics,
      workspace,
      timeoutMs: 2_000,
    }),
    /Early exit/,
  );
  assert.match(
    readFileSync(join(diagnostics, "early.stderr.log"), "utf8"),
    /early diagnostic/,
  );
  await assert.rejects(
    nativeSmoke({
      name: "not-ready",
      executable: process.execPath,
      args: ["-e", "setInterval(()=>{},100)"],
      diagnostics,
      workspace,
      timeoutMs: 100,
    }),
    /readiness timed out/,
  );
  const cancel = setTimeout(() => process.emit("SIGTERM"), 100);
  try {
    await assert.rejects(
      nativeSmoke({
        name: "cancelled",
        executable: process.execPath,
        args: ["-e", "setInterval(()=>{},100)"],
        diagnostics,
        workspace,
        timeoutMs: 2_000,
      }),
      /Smoke cancelled/,
    );
  } finally {
    clearTimeout(cancel);
  }
  for (const name of [
    "normal",
    "wrong-owner",
    "early",
    "not-ready",
    "cancelled",
  ]) {
    const record = JSON.parse(
      readFileSync(join(diagnostics, `${name}.json`), "utf8"),
    );
    assert.throws(() => process.kill(-record.pid, 0), { code: "ESRCH" });
    assert.match(record.cleanup, /Owned process group absent/);
    assert.doesNotMatch(JSON.stringify(record), /KIKI_IPC_TOKEN|Bearer/);
  }
});

test("native smoke discovers checkout resources while each attempt owns private mutable state", async (t) => {
  if (process.platform === "win32")
    return t.skip("Requires POSIX process groups and signals");
  const diagnostics = mkdtempSync(
    join(fixtureRoot, "kiki-apple-discovery-test-"),
  );
  const source = `
    const fs = require('node:fs');
    const path = require('node:path');
    const assert = require('node:assert/strict');
    assert(fs.statSync('kiki-rio').isDirectory());
    const resources = ${JSON.stringify(resources)};
    for (const resource of resources) JSON.parse(fs.readFileSync(resource, 'utf8'));
    fs.writeFileSync(path.join(process.env.HOME, 'home-probe'), 'private');
    fs.writeFileSync(path.join(process.env.KIKI_DATA_DIR, 'data-probe'), 'private');
    console.log(JSON.stringify({cwd:process.cwd(), home:process.env.HOME, data:process.env.KIKI_DATA_DIR, endpoints:[process.env.CORE_WS_PORT,process.env.CORE_HTTP_PORT,process.env.CORE_AUDIO_WS_PORT].map(Number), resources}));
    const server = require('node:http').createServer((req,res)=>{
      res.statusCode=req.url==='/v1/state' && req.headers.authorization!=='Bearer '+process.env.KIKI_IPC_TOKEN?401:200;
      res.end(JSON.stringify({status:'ok',uptime_seconds:1}));
    });
    server.listen(Number(process.env.CORE_HTTP_PORT),'127.0.0.1');
    process.on('SIGINT',()=>server.close(()=>process.exit(0)));
  `;
  const attempts = [];
  const callerDirectory = process.cwd();
  process.chdir(diagnostics);
  try {
    for (const name of ["discovery-one", "discovery-two"]) {
      const result = await nativeSmoke({
        name,
        executable: process.execPath,
        args: ["-e", source],
        workspace,
        diagnostics,
        timeoutMs: 2000,
      });
      const observed = JSON.parse(
        readFileSync(join(diagnostics, `${name}.stdout.log`), "utf8"),
      );
      assert.equal(observed.cwd, workspace);
      assert.deepEqual(observed.resources, resources);
      assert.deepEqual(observed.endpoints, Object.values(result.endpoints));
      assert.equal(new Set(Object.values(result.endpoints)).size, 3);
      assert.equal(observed.home, result.allocation);
      assert.equal(observed.data, join(result.allocation, "data"));
      assert.notEqual(observed.home, process.env.HOME);
      assert.notEqual(observed.home, workspace);
      assert.equal(
        readFileSync(join(observed.home, "home-probe"), "utf8"),
        "private",
      );
      assert.equal(
        readFileSync(join(observed.data, "data-probe"), "utf8"),
        "private",
      );
      assert.throws(() => process.kill(-result.pid, 0), { code: "ESRCH" });
      attempts.push(result);
    }
  } finally {
    process.chdir(callerDirectory);
  }
  assert.notEqual(attempts[0].allocation, attempts[1].allocation);
});

test("invalid checkout context rejects before launching a child", async () => {
  const diagnostics = mkdtempSync(
    join(fixtureRoot, "kiki-apple-rejection-test-"),
  );
  const marker = join(diagnostics, "launched");
  const fixtures = [];
  for (const missing of ["kiki-rio", ...resources]) {
    const fixture = resourceFixture();
    fixtures.push({ workspace: fixture, missing });
    rmSync(join(fixture, missing), { recursive: true });
  }
  for (const [index, value] of [undefined, "", ".", join(diagnostics, "absent")]
    .map((value) => ({ workspace: value }))
    .concat(fixtures)
    .entries()) {
    await assert.rejects(
      nativeSmoke({
        name: `invalid-${index}`,
        executable: process.execPath,
        args: [
          "-e",
          `require('node:fs').writeFileSync(${JSON.stringify(marker)}, 'launched')`,
        ],
        workspace: value.workspace,
        diagnostics,
        timeoutMs: 100,
      }),
      (error) => {
        assert.match(error.message, /workspace|resource/i);
        if (value.missing)
          assert(
            error.message.includes(
              value.missing.replace("contracts/intents/", ""),
            ),
            error.message,
          );
        return true;
      },
    );
    assert.equal(existsSync(marker), false);
    assert.equal(existsSync(join(diagnostics, `invalid-${index}.json`)), false);
  }
});

test("runtime input fixtures preserve valid contents and reject one corrupted resource before spawn", async (t) => {
  if (process.platform === "win32")
    return t.skip("Requires POSIX process groups and signals");
  const diagnostics = mkdtempSync(
    join(fixtureRoot, "kiki-apple-validation-test-"),
  );
  const baseline = resourceFixture();
  for (const resource of resources)
    assert.deepEqual(
      readFileSync(join(baseline, resource)),
      readFileSync(join(workspace, resource)),
    );
  const source = `
    const server=require('node:http').createServer((req,res)=>{
      res.statusCode=req.url==='/v1/state'&&req.headers.authorization!=='Bearer '+process.env.KIKI_IPC_TOKEN?401:200;
      res.end(JSON.stringify({status:'ok',uptime_seconds:1}));
    });
    server.listen(Number(process.env.CORE_HTTP_PORT),'127.0.0.1');
    process.on('SIGINT',()=>server.close(()=>process.exit(0)));
  `;
  assert.equal(
    (
      await nativeSmoke({
        name: "valid-fixture",
        executable: process.execPath,
        args: ["-e", source],
        workspace: baseline,
        diagnostics,
        timeoutMs: 2000,
      })
    ).success,
    true,
  );
  const grammar = JSON.parse(
    readFileSync(join(workspace, resources[0]), "utf8"),
  );
  const recipients = JSON.parse(
    readFileSync(join(workspace, resources[1]), "utf8"),
  );
  const catalog = JSON.parse(
    readFileSync(join(workspace, resources[2]), "utf8"),
  );
  const cases = [
    [resources[0], "{"],
    [resources[0], "null"],
    [resources[0], "{}"],
    [resources[0], JSON.stringify({ ...grammar, cue_words: [1] })],
    [resources[0], JSON.stringify({ ...grammar, unexpected: [] })],
    [resources[1], "{"],
    [resources[1], "null"],
    [resources[1], "{}"],
    [resources[1], JSON.stringify({ ...recipients, callsigns: [] })],
    [
      resources[1],
      JSON.stringify({ ...recipients, role_tokens: { tower: "Unknown" } }),
    ],
    [resources[1], JSON.stringify({ ...recipients, unexpected: {} })],
    [resources[2], "{"],
    [resources[2], "null"],
    [resources[2], "{}"],
    [resources[2], JSON.stringify({ ...catalog, recipient_class: "Unknown" })],
    [
      resources[2],
      JSON.stringify({
        ...catalog,
        intents: [{ ...catalog.intents[0], phrases: [1] }],
      }),
    ],
  ];
  const { valid, invalid } = numericResourceCases(catalog);
  cases.push(...invalid);
  for (const [name, contents] of valid) {
    const fixture = resourceFixture();
    writeFileSync(join(fixture, resources[2]), contents);
    assert.equal(
      (
        await nativeSmoke({
          name,
          executable: process.execPath,
          args: ["-e", source],
          workspace: fixture,
          diagnostics,
          timeoutMs: 2000,
        })
      ).success,
      true,
    );
  }
  for (const [index, [resource, contents]] of cases.entries()) {
    await t.test(`${index}: reject ${resource}`, async () => {
      const fixture = resourceFixture();
      writeFileSync(join(fixture, resource), contents);
      const marker = join(diagnostics, `launched-${index}`);
      await assert.rejects(
        nativeSmoke({
          name: `corrupted-${index}`,
          executable: process.execPath,
          args: [
            "-e",
            `require('node:fs').writeFileSync(${JSON.stringify(marker)},'launched')`,
          ],
          workspace: fixture,
          diagnostics,
          timeoutMs: 100,
        }),
        (error) => {
          assert.match(error.message, /Invalid.*resource/);
          assert(
            error.message.includes(resource.replace("contracts/intents/", "")),
            error.message,
          );
          return true;
        },
      );
      assert.equal(existsSync(marker), false);
      assert.equal(
        existsSync(join(diagnostics, `corrupted-${index}.json`)),
        false,
      );
    });
  }
});

function numericResourceCases(catalog) {
  const valid = [],
    invalid = [];
  const numericFields = [
    ["cooldown_seconds", "4294967295"],
    ["vaicom_message_id", "4294967295"],
    ["direct_command.device", "4294967295"],
    ["direct_command.command", "4294967295"],
    ["sequence", "255"],
    ["key_sequence", "255"],
  ];
  for (const [field, maximum] of numericFields) {
    const contentsFor = (raw) => {
      const value = structuredClone(catalog);
      const intent = value.intents[0];
      if (raw === undefined) {
        delete intent[field];
      } else if (field.startsWith("direct_command.")) {
        intent.direct_command = { device: 0, command: 0, value: -1.5 };
        intent.direct_command[field.split(".")[1]] = JSON.rawJSON(raw);
      } else {
        intent[field] = field.endsWith("sequence")
          ? [JSON.rawJSON(raw)]
          : JSON.rawJSON(raw);
      }
      return JSON.stringify(value);
    };
    for (const raw of ["0", maximum])
      valid.push([`valid-${field}-${raw}`, contentsFor(raw)]);
    if (field === "cooldown_seconds") {
      valid.push(["valid-cooldown-86401", contentsFor("86401")]);
      valid.push(["valid-cooldown-omitted", contentsFor(undefined)]);
      invalid.push([resources[2], contentsFor("18446744073709551615")]);
    }
    for (const raw of ["-1", String(BigInt(maximum) + 1n), "0.5", "1.0", "1e0"])
      invalid.push([resources[2], contentsFor(raw)]);
  }
  return { valid, invalid };
}

test("runtime resource numeric bounds before POSIX process launch", (t) => {
  const fixture = resourceFixture();
  t.after(() => rmSync(fixture, { recursive: true }));
  const path = join(fixture, resources[2]);
  const { valid, invalid } = numericResourceCases(
    JSON.parse(readFileSync(path, "utf8")),
  );
  for (const [name, contents] of valid) {
    writeFileSync(path, contents);
    assert.doesNotThrow(() => validateRuntimeResources(fixture), name);
  }
  for (const [, contents] of invalid) {
    writeFileSync(path, contents);
    assert.throws(() => validateRuntimeResources(fixture), /common\/atc.json/);
  }
});

test("qualification passes the known checkout to every native lifecycle target", () => {
  const controller = readFileSync(
    new URL("./apple-qualification.mjs", import.meta.url),
    "utf8",
  );
  assert.match(
    controller,
    /join\(root, "scripts\/apple-native-smoke\.mjs"\),\s*target,\s*diagnostics,\s*root,/,
  );
  const smoke = readFileSync(
    new URL("./apple-native-smoke.mjs", import.meta.url),
    "utf8",
  );
  assert.match(smoke, /\[target, diagnostics, workspace\]/);
  assert.match(
    smoke,
    /for \(const name of \["kiki-cli", "kiki-headless"\]\)[\s\S]*?nativeSmoke\(\{[^}]*workspace/,
  );
  assert.match(smoke, /name: "macos-app",[^}]*workspace/);
});

async function proveOuterCleanup(child, originalKill, killed) {
  if (child?.pid) {
    if (!killed && child.exitCode === null && child.signalCode === null)
      try {
        originalKill(-child.pid, "SIGKILL");
      } catch (error) {
        if (error.code !== "ESRCH") throw error;
      }
    const reaped = Date.now() + 3000;
    while (
      child.exitCode === null &&
      child.signalCode === null &&
      Date.now() < reaped
    )
      await delay(25);
    const deadline = Date.now() + 3000;
    for (;;) {
      try {
        originalKill(-child.pid, 0);
      } catch (error) {
        if (error.code === "ESRCH") break;
        throw error;
      }
      assert(Date.now() < deadline, "Outer cleanup must prove group absence");
      await delay(25);
    }
  }
}

// Exercise the actual child and OS group; only the denied probe/write is injected.
test("smoke finalizes original and cleanup failures and detaches only owned observers", async (t) => {
  if (process.platform === "win32")
    return t.skip("Requires POSIX process groups and signals");
  for (const mode of [
    "timeout",
    "cancelled",
    "cleanup-only",
    "persistence",
    "initial-write",
    "operation-only",
    "normal",
  ]) {
    await t.test(mode, async () => {
      const diagnostics = mkdtempSync(
        join(fixtureRoot, "kiki-apple-fault-test-"),
      );
      const originalKill = process.kill;
      const originalSpawn = childProcess.spawn;
      const originalWrite = fs.writeFileSync;
      const unrelated = () => {};
      process.on("SIGINT", unrelated);
      process.on("SIGTERM", unrelated);
      const baseline = new Map(
        ["SIGINT", "SIGTERM"].map((event) => [event, process.listeners(event)]),
      );
      let child;
      let killed = false;
      let probes = 0;
      let timer;
      const denied = Object.assign(new Error("injected cleanup probe denied"), {
        code: "EPERM",
      });
      const unwritable = new Error("injected diagnostic write failed");
      childProcess.spawn = (...args) => {
        child = originalSpawn(...args);
        child.on("exit", unrelated);
        child.on("error", unrelated);
        return child;
      };
      process.kill = (pid, signal) => {
        if (pid === -child?.pid) {
          if (signal === "SIGKILL") killed = true;
          if (
            signal === 0 &&
            !["initial-write", "operation-only", "normal"].includes(mode) &&
            (killed || (mode === "cleanup-only" && ++probes >= 3))
          )
            throw denied;
        }
        return originalKill.call(process, pid, signal);
      };
      fs.writeFileSync = (...args) => {
        if (
          String(args[0]) === join(diagnostics, "fault.json") &&
          (mode === "initial-write" ||
            (mode === "persistence" &&
              String(args[1]).includes('"finishedAt"')))
        )
          throw unwritable;
        return originalWrite(...args);
      };
      syncBuiltinESMExports();
      try {
        if (mode === "cancelled")
          timer = setTimeout(() => process.emit("SIGTERM"), 100);
        const ready = `const server=require('node:http').createServer((req,res)=>{res.statusCode=req.url==='/v1/state'&&req.headers.authorization!=='Bearer '+process.env.KIKI_IPC_TOKEN?401:200;res.end(JSON.stringify({status:'ok',uptime_seconds:1}));});server.listen(Number(process.env.CORE_HTTP_PORT),'127.0.0.1');process.on('SIGINT',()=>server.close(()=>process.exit(0)));`;
        let failure;
        try {
          const result = await nativeSmoke({
            name: "fault",
            executable: process.execPath,
            args: [
              "-e",
              ["cleanup-only", "normal"].includes(mode)
                ? ready
                : "setInterval(()=>{},100)",
            ],
            diagnostics,
            workspace,
            timeoutMs: ["cleanup-only", "normal"].includes(mode) ? 2000 : 200,
          });
          assert.equal(result.success, true);
        } catch (error) {
          failure = error;
        }
        if (mode !== "normal")
          assert(failure, "Unknown cleanup/persistence must reject");
        else assert.equal(failure, undefined);
        const errors =
          failure instanceof AggregateError ? failure.errors : [failure];
        if (!["cleanup-only", "initial-write", "normal"].includes(mode))
          assert(
            errors.some((error) =>
              /readiness timed out|Smoke cancelled/.test(error.message),
            ),
            "Original operation error retained",
          );
        if (!["initial-write", "operation-only", "normal"].includes(mode))
          assert(errors.includes(denied), "Cleanup error identity retained");
        if (["persistence", "initial-write"].includes(mode))
          assert(errors.includes(unwritable));
        for (const [event, listeners] of baseline)
          assert.deepEqual(process.listeners(event), listeners);
        assert.deepEqual(child.listeners("exit"), [unrelated]);
        assert.deepEqual(child.listeners("error"), [unrelated]);
        if (!["persistence", "initial-write"].includes(mode)) {
          const record = JSON.parse(
            readFileSync(join(diagnostics, "fault.json"), "utf8"),
          );
          assert.equal(record.success, mode === "normal");
          assert(record.finishedAt);
          assert(Object.hasOwn(record, "exit"));
          if (["operation-only", "normal"].includes(mode))
            assert.match(record.cleanup, /Owned process group absent/);
          else
            assert.match(record.cleanupError, /injected cleanup probe denied/);
          assert.equal(
            Boolean(record.operationError),
            !["cleanup-only", "normal"].includes(mode),
          );
        }
      } finally {
        clearTimeout(timer);
        process.kill = originalKill;
        childProcess.spawn = originalSpawn;
        fs.writeFileSync = originalWrite;
        syncBuiltinESMExports();
        // Independent outer cleanup must prove absence even if assertions failed.
        try {
          await proveOuterCleanup(child, originalKill, killed);
        } finally {
          // Baseline implementation leaks observers; remove only those introduced by this attempt.
          for (const [event, listeners] of baseline)
            for (const listener of process.listeners(event))
              if (!listeners.includes(listener)) process.off(event, listener);
          process.off("SIGINT", unrelated);
          process.off("SIGTERM", unrelated);
        }
      }
    });
  }
});

test("failed harness retains early evidence and cannot enter native qualification", async () => {
  const directory = mkdtempSync(join(fixtureRoot, "kiki-apple-early-test-"));
  const output = join(directory, "apple-qualification");
  const { captureHarness } = await import("./apple-qualification.mjs");
  assert.equal(
    typeof captureHarness,
    "function",
    "Controller owns early harness capture",
  );
  const source = `
    const fs=require('node:fs');
    fs.writeFileSync(require('node:path').join(process.env.KIKI_APPLE_HARNESS_DIAGNOSTICS,'fixture.json'),JSON.stringify({success:false}));
    console.log('early stdout'); console.error('early stderr'); process.exit(7);
  `;
  const captured = childProcess.spawnSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      `import { captureHarness } from ${JSON.stringify(new URL("./apple-qualification.mjs", import.meta.url).href)};
     await captureHarness(${JSON.stringify(output)}, ["-e", ${JSON.stringify(source)}]);
     process.stdout.write('native continuation');`,
    ],
    { encoding: "utf8", timeout: 5000 },
  );
  assert.equal(captured.status, 1);
  assert.match(captured.stderr, /harness failed/);
  assert.doesNotMatch(captured.stdout, /native continuation/);
  assert.match(
    readFileSync(join(output, "harness", "harness.stdout.log"), "utf8"),
    /early stdout/,
  );
  assert.match(
    readFileSync(join(output, "harness", "harness.stderr.log"), "utf8"),
    /early stderr/,
  );
  const record = JSON.parse(
    readFileSync(join(output, "harness", "report.json"), "utf8"),
  );
  assert.equal(record.success, false);
  assert(record.finishedAt);
  assert.match(record.error, /command failed/);
  assert.equal(
    JSON.parse(
      readFileSync(join(output, "harness", "fixtures", "fixture.json"), "utf8"),
    ).success,
    false,
  );
  assert.equal(existsSync(join(output, "workload")), false);
  await assert.rejects(
    captureHarness(output, ["-e", "process.exit(0)"]),
    /EEXIST/,
  );
  await assert.rejects(captureHarness(undefined), /absolute/);
  await assert.rejects(captureHarness("relative"), /absolute/);
  const file = join(directory, "file");
  writeFileSync(file, "preserve");
  await assert.rejects(captureHarness(file), /EEXIST/);
  assert.equal(readFileSync(file, "utf8"), "preserve");
});

test("private harness fixture path rejects missing, relative, file and symlink inputs before writes", () => {
  const directory = mkdtempSync(join(fixtureRoot, "kiki-apple-path-test-"));
  const file = join(directory, "file");
  const link = join(directory, "link");
  writeFileSync(file, "preserve");
  fs.symlinkSync(directory, link);
  for (const path of [join(directory, "missing"), "relative", file, link]) {
    const env = { ...process.env, KIKI_APPLE_HARNESS_DIAGNOSTICS: path };
    delete env.NODE_TEST_CONTEXT;
    const result = childProcess.spawnSync(
      process.execPath,
      [
        "--test",
        "--test-name-pattern=^qualification requires owner activation",
        fileURLToPath(import.meta.url),
      ],
      { encoding: "utf8", timeout: 5000, env },
    );
    assert.notEqual(result.status, 0, `Reject invalid private path ${path}`);
    assert.match(result.stdout + result.stderr, /harness fixture directory/);
  }
  assert.deepEqual(fs.readdirSync(directory).sort(), ["file", "link"]);
  assert.equal(readFileSync(file, "utf8"), "preserve");
});

test("macOS sidecar smoke rejects incomplete app bundles", (t) => {
  const allocation = mkdtempSync(join(tmpdir(), "kiki-rio-sidecar-"));
  t.after(() => rmSync(allocation, { recursive: true, force: true }));
  const app = join(allocation, "Kiki.app");
  const sidecar = join(app, "Contents/MacOS/kiki-rio");
  mkdirSync(dirname(sidecar), { recursive: true });
  const script = fileURLToPath(
    new URL("./macos-rio-sidecar-smoke.mjs", import.meta.url),
  );
  function failsWith(error) {
    const result = childProcess.spawnSync(process.execPath, [script, app], {
      encoding: "utf8",
    });
    assert.equal(result.status, 1);
    assert.match(result.stderr, error);
  }
  failsWith(/ENOENT/);
  mkdirSync(sidecar);
  failsWith(/Expected a regular Rio sidecar/);
  rmSync(sidecar, { recursive: true });
  if (process.platform !== "win32") {
    writeFileSync(sidecar, "unexecutable fixture", { mode: 0o644 });
    failsWith(/EACCES/);
  }
});
