import assert from "node:assert/strict";
import { existsSync, readFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { isDeepStrictEqual } from "node:util";
import { validateAppleBuild } from "./ci-coverage.mjs";

const valueAfter = (args, flag) => args[args.indexOf(flag) + 1];
function records(capture) {
  return capture.compilerMessages
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .filter((m) => m.reason === "compiler-artifact");
}

// Decode actual producer invocation/compiler data. No selection or feature
// expectation is copied from ci-lanes.json; only the shared API judges coverage.
export function appleBuildReceipt(context, id, capture, result, scope = id) {
  const { command, checkout, host } = capture.invocation;
  assert.equal(capture.processResult?.code, 0, "Captured build process failed");
  assert.equal(
    capture.processResult?.signal,
    null,
    "Captured build was signaled",
  );
  const compiler = records(capture);
  let args;
  let targetMode;
  let target;
  let packages;
  let profile;
  let dependencyFeatures = [];
  if (command[0] === "cargo") {
    args = command.slice(2);
    assert(
      ["test", "build"].includes(command[1]),
      "Unsupported Cargo invocation",
    );
    packages = args.flatMap((arg, index) =>
      arg === "-p" || arg === "--package" ? [args[index + 1]] : [],
    );
    assert(packages.length, "Explicit Cargo package selection required");
    targetMode = args.includes("--target") ? "explicit" : "host";
    target = targetMode === "explicit" ? valueAfter(args, "--target") : host;
    profile = command[1] === "test" ? "test" : "dev";
  } else {
    const macosBundle =
      command.slice(0, 6).join(" ") ===
      "npm run --prefix desktop bundle:macos --";
    const tauri = command.indexOf("tauri");
    assert(macosBundle || tauri >= 0, "Unsupported build wrapper");
    const wrapper = macosBundle ? command.slice(6) : command.slice(tauri + 1);
    const separator = wrapper.indexOf("--");
    args = separator < 0 ? [] : wrapper.slice(separator + 1);
    const ios = !macosBundle && wrapper.includes("ios");
    assert(macosBundle || wrapper.includes("build"), "Expected Tauri build");
    targetMode = "tauri";
    if (ios) {
      assert.equal(
        valueAfter(wrapper, "--target"),
        "aarch64-sim",
        "Unsupported Tauri iOS target",
      );
      target = "aarch64-apple-ios-sim"; // Pinned Tauri/cargo-mobile2 target mapping.
    } else
      target = wrapper.includes("--target")
        ? valueAfter(wrapper, "--target")
        : host;
    profile = wrapper.includes("--debug") ? "dev" : "release";
    const selected = compiler.filter(
      (m) =>
        context.metadata.workspace_members.includes(m.package_id) &&
        !m.profile.test &&
        (ios
          ? m.target.kind.includes("staticlib") &&
            m.target.kind.includes("cdylib")
          : m.target.kind.includes("bin") && m.executable),
    );
    packages = [
      ...new Set(
        selected.map(
          (m) =>
            context.metadata.packages.find((p) => p.id === m.package_id)?.name,
        ),
      ),
    ];
    assert.equal(packages.length, 1, "Ambiguous compiled Tauri project");
    const project = context.metadata.packages.find(
      (p) => p.name === packages[0],
    );
    for (const file of [
      "tauri.conf.json",
      ios ? "tauri.ios.conf.json" : "tauri.macos.conf.json",
    ]) {
      const configPath = join(dirname(project.manifest_path), file);
      if (!existsSync(configPath)) continue;
      const config = JSON.parse(readFileSync(configPath, "utf8"));
      assert.equal(
        (config.build?.features ?? []).length,
        0,
        "Explicit Tauri config features require adapter review",
      );
      assert(
        !config.build?.runner,
        "Custom Tauri runner is outside this baseline",
      );
    }
    const full = context.dependencyMetadata;
    assert(full?.packages, "Locked dependency metadata missing");
    const compiled = compiler.flatMap((m) => {
      const p = full.packages.find((p) => p.id === m.package_id);
      return p?.name === "tauri" &&
        m.target.kind.includes("lib") &&
        m.features.includes("custom-protocol")
        ? [{ package: p.name, version: p.version, feature: "custom-protocol" }]
        : [];
    });
    assert.equal(
      compiled.length,
      1,
      "Tauri injected feature did not compile uniquely",
    );
    dependencyFeatures = compiled;
    assert(
      !wrapper.some(
        (arg) => arg === "--features" || arg.startsWith("--features="),
      ),
      "Unsupported explicit wrapper feature selection",
    );
  }
  assert(
    !args.some((arg) => arg === "--features" || arg.startsWith("--features=")),
    "Unsupported explicit workspace feature selection",
  );
  if (args.includes("--profile")) profile = valueAfter(args, "--profile");
  if (args.includes("--release")) profile = "release";
  return {
    id,
    scope,
    checkout,
    command,
    targetMode,
    host,
    target,
    packages,
    defaultFeatures: !args.includes("--no-default-features"),
    enabledFeatures: [],
    profile,
    dependencyFeatures,
    compilerMessages: capture.compilerMessages,
    result,
  };
}

export function assembleAppleEvidence(
  context,
  report,
  expectedCheckout,
  read = (file) => JSON.parse(readFileSync(file, "utf8")),
) {
  assert.equal(report.checkout, expectedCheckout, "Parent checkout differs");
  const stepResult = (name, command) => {
    const step = report.steps.find((s) => s.name === name);
    assert(step?.success && step.result, `Owned step did not succeed: ${name}`);
    if (command)
      assert(
        isDeepStrictEqual(step.command, command),
        "Capture differs from executed command",
      );
    return step.result;
  };
  const captureReceipt = (file, id, result, scope = id) => {
    const capture = read(file);
    assert.equal(
      capture.invocation.checkout,
      report.checkout,
      "Capture checkout differs",
    );
    assert.equal(
      capture.invocation.host,
      report.rustHost,
      "Capture host differs",
    );
    assert.equal(
      capture.invocation.cwd,
      context.metadata.workspace_root,
      "Capture workspace differs",
    );
    return {
      capture,
      actual: appleBuildReceipt(context, id, capture, result, scope),
    };
  };
  const builds = [];
  const outputs = [];
  for (const [id, saved] of Object.entries(report.buildCaptures)) {
    const capture = read(saved.file);
    const result = stepResult(saved.step, capture.invocation.command);
    const { actual } = captureReceipt(saved.file, id, result);
    builds.push(actual);
    const validated = validateAppleBuild(context, id, actual, expectedCheckout);
    for (const output of validated.outputs)
      if (output.executable) outputs.push({ build: id, ...output });
  }
  const journeys = report.journeys.map((j) => {
    const result = stepResult(j.step, j.command);
    const peers = {};
    for (const file of j.buildCaptures) {
      const capture = read(file);
      const role =
        capture.invocation.command[1] === "test" ? "worker" : "simulation";
      assert(!peers[role], "Duplicate journey build role");
      const id = role === "worker" ? "journeyWorker" : "journeySimulation";
      const built = captureReceipt(file, id, result, `${j.transport}/${role}`);
      peers[role] = {
        actual: built.actual,
        executable: built.capture.selectedExecutable,
      };
    }
    return {
      transport: j.transport,
      checkout: j.checkout,
      command: j.command,
      phases: j.phases,
      worker: peers.worker?.actual,
      simulation: peers.simulation?.actual,
      workerExecutable: peers.worker?.executable,
      simulationExecutable: peers.simulation?.executable,
      result,
    };
  });
  assert.deepEqual(
    stepResult("macos-rio-sidecar"),
    { code: 0, signal: null, ownedGroupAbsent: true },
    "Packaged Rio smoke did not exit successfully with owned cleanup",
  );
  const lifecycleResult = stepResult("native-lifecycle");
  const lifecycles = report.lifecycles.map((record) => {
    const matches = outputs.filter(
      (o) =>
        o.kind.includes("bin") &&
        o.context === "build" &&
        (o.executable === record.executable ||
          basename(o.executable) === basename(record.executable)),
    );
    assert.equal(matches.length, 1, "Ambiguous lifecycle compiled product");
    const output = matches[0];
    return {
      product: record.name,
      checkout: report.checkout,
      build: output.build,
      compiledExecutable: output.executable,
      packagedExecutable:
        output.executable === record.executable ? null : record.executable,
      record,
      result: lifecycleResult,
    };
  });
  return {
    checkout: report.checkout,
    desktop: report.desktopCoverage.actual,
    builds,
    journeys,
    lifecycles,
  };
}
