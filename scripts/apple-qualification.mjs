import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { arch, platform } from "node:os";
import { dirname, isAbsolute, join, posix, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import buildEvidence from "./apple-build-evidence.cjs";
import { runOwnedCommand } from "./apple-command.mjs";

const { saveBuildCapture, captureJourneyPhases } = buildEvidence;

import {
  desktopTestBuildArgs,
  validateDesktopCoverage,
} from "./apple-coverage.mjs";
import { assembleAppleEvidence } from "./apple-lane-evidence.mjs";
import { loadOwnership, validateAppleLane } from "./ci-coverage.mjs";

export const MAC_TARGET = "aarch64-apple-darwin";
export const IOS_TARGET = "aarch64-apple-ios-sim";
export const NATIVE_FAMILIES = [
  "client_transport::tests::",
  "native_media::tests::",
  "media_policy::tests::",
  "native_client::tests::",
];
export const IGNORED = {
  "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver":
    "Executed as an owned child by both full offline journeys",
  "client_transport::client_transport_live_training_driver::live_desktop_training_driver":
    "Live cloud/physical CPAL qualification; outside offline CI, revisit with device qualification",
};

export function validateActivation(value) {
  assert(
    value.actor && value.actor === value.owner,
    "Only the repository owner may activate qualification",
  );
  assert(
    typeof value.evidence === "string" &&
      value.evidence.trim() &&
      value.evidence.length <= 8192,
    "Dated resource verification evidence is required",
  );
  assert.equal(
    value.event,
    "workflow_dispatch",
    "Only an explicit CI dispatch may allocate Apple execution",
  );
  assert.equal(value.runAttempt, "1", "Reruns cannot allocate Apple execution");
  assert(
    ["apple", "release"].some(
      (name) =>
        value.callerWorkflow ===
        `${value.repository}/.github/workflows/${name}-qualification.yml@${value.ref}`,
    ),
    "Only explicit qualification workflows may call Apple allocation",
  );
  assert.equal(
    value.costReviewed,
    "true",
    "Explicit bounded-cost review is required",
  );
  for (const name of ["head", "base", "checkout"])
    assert(
      typeof value[name] === "string" &&
        /^[a-f0-9]{40}$/.test(value[name]) &&
        !/^0+$/.test(value[name]),
      `Exact ${name} required`,
    );
  assert.equal(
    value.approvedHead,
    value.head,
    "Qualification release does not match source head",
  );
  assert.equal(
    value.approvedEvidence,
    value.evidence,
    "Resource evidence differs from released snapshot",
  );
  assert(
    /^\d{4}-\d{2}-\d{2}T/.test(value.evidence),
    "Dated resource evidence required",
  );
  for (const name of ["head", "base", "checkout"])
    assert(
      value.evidence.includes(value[name]),
      `Resource evidence must bind ${name}`,
    );
  return true;
}

export function validateAppleTools(value) {
  assert.equal(value.platform, "darwin", "Apple qualification requires macOS");
  assert.equal(value.arch, "arm64", "Apple qualification requires ARM64");
  assert.match(
    value.xcode,
    /^Xcode (26|27)\./,
    "Select a qualified Xcode 26/27",
  );
  assert(
    Number.parseInt(value.sdk, 10) >= 26,
    "iOS Simulator SDK 26+ required",
  );
  assert(
    value.runtimes.runtimes.some(
      (r) =>
        r.isAvailable === true &&
        r.identifier?.startsWith("com.apple.CoreSimulator.SimRuntime.iOS-") &&
        Number.parseInt(r.version, 10) >= 26,
    ),
    "Available iOS 26+ Simulator runtime required (no boot/execution claimed)",
  );
  for (const target of [MAC_TARGET, IOS_TARGET])
    assert(
      value.targets.split(/\s+/).includes(target),
      `Missing Rust target ${target}`,
    );
  assert.equal(
    value.wrapper,
    "",
    "Compiler wrappers are forbidden for this baseline",
  );
  assert.equal(
    value.workspaceWrapper,
    "",
    "Workspace compiler wrapper is forbidden",
  );
  return value;
}

// Tauri's archive command replaces the environment without DEVELOPER_DIR.
// Verify the system fallback before any native workload, not only the override.
export async function probeAppleSelection(run, env) {
  function path(value, label) {
    assert(
      typeof value === "string" &&
        value.length <= 4096 &&
        posix.isAbsolute(value) &&
        !/[\r\n\0]/.test(value) &&
        value === value.trim() &&
        !value.split("/").includes(".."),
      `Missing or malformed ${label}`,
    );
    return posix.normalize(value);
  }
  const expected = path(env.DEVELOPER_DIR, "selected developer directory");
  assert(
    expected.endsWith(".app/Contents/Developer"),
    "Expected Xcode developer directory",
  );
  const selectedEnv = { ...env };
  const systemEnv = { ...env };
  delete systemEnv.DEVELOPER_DIR;
  delete systemEnv.SDKROOT;
  const selections = {};
  for (const [name, probeEnv] of [
    ["selected", selectedEnv],
    ["system", systemEnv],
  ]) {
    const read = async (suffix, executable, args) => {
      const output = await run(`${name}-${suffix}`, executable, args, probeEnv);
      assert(
        typeof output === "string" && output.length <= 4096,
        "Oversized toolchain identity",
      );
      return output.trim();
    };
    const developer = path(
      await read("developer", "/usr/bin/xcode-select", ["-p"]),
      `${name} developer directory`,
    );
    assert.equal(
      developer,
      expected,
      `${name} Xcode developer directory differs`,
    );
    const xcode = await read("xcode", "/usr/bin/xcodebuild", ["-version"]);
    assert.match(
      xcode,
      /^Xcode (26|27)\.\d+(?:\.\d+)?\nBuild version \S+$/,
      "Malformed or unqualified Xcode identity",
    );
    const swift = path(
      await read("swift-path", "/usr/bin/xcrun", ["--find", "swiftc"]),
      `${name} Swift compiler`,
    );
    assert(
      swift.startsWith(`${developer}/Toolchains/`) &&
        swift.endsWith("/usr/bin/swiftc"),
      "Swift compiler is outside selected Xcode",
    );
    const sdkPath = path(
      await read("simulator-sdk-path", "/usr/bin/xcrun", [
        "--sdk",
        "iphonesimulator",
        "--show-sdk-path",
      ]),
      `${name} Simulator SDK path`,
    );
    assert(
      sdkPath.startsWith(
        `${developer}/Platforms/iPhoneSimulator.platform/Developer/SDKs/iPhoneSimulator`,
      ) && sdkPath.endsWith(".sdk"),
      "Simulator SDK is outside selected Xcode",
    );
    const sdk = await read("simulator-sdk", "/usr/bin/xcrun", [
      "--sdk",
      "iphonesimulator",
      "--show-sdk-version",
    ]);
    assert(
      /^\d+\.\d+(?:\.\d+)?$/.test(sdk) && Number.parseInt(sdk, 10) >= 26,
      "iOS Simulator SDK 26+ required",
    );
    selections[name] = { developer, xcode, swift, sdkPath, sdk };
  }
  assert.deepEqual(
    selections.system,
    selections.selected,
    "System and selected Apple toolchains differ",
  );
  return selections;
}

export function parseTests(text) {
  const names = text.split(/\r?\n/).flatMap((line) => {
    const match = /^(\S+): test$/.exec(line);
    return match ? [match[1]] : [];
  });
  assert(names.length > 0, "Empty test harness inventory");
  assert.equal(
    new Set(names).size,
    names.length,
    "Duplicate harness identities",
  );
  return names.sort();
}

export function validateNativeResults(inventory, ignored, text) {
  for (const family of NATIVE_FAMILIES)
    assert(
      inventory.some((name) => name.startsWith(family)),
      `Missing native family ${family}`,
    );
  for (const name of ignored) {
    assert(Object.hasOwn(IGNORED, name), `Unowned ignored test ${name}`);
    assert(inventory.includes(name), `Unknown ignored identity ${name}`);
  }
  const outcomes = new Map();
  for (const line of text.split(/\r?\n/)) {
    const match =
      /^test (\S+)(?: - should panic)? \.\.\. (ok|FAILED|ignored)(?:,.*)?$/.exec(
        line,
      );
    if (!match) continue;
    assert(!outcomes.has(match[1]), `Duplicate outcome ${match[1]}`);
    outcomes.set(match[1], match[2]);
  }
  assert.equal(
    outcomes.size,
    inventory.length,
    "Missing or unexpected test outcomes",
  );
  for (const name of inventory)
    assert.equal(
      outcomes.get(name),
      ignored.includes(name) ? "ignored" : "ok",
      `Test ${name} did not execute successfully`,
    );
  return Object.fromEntries(outcomes);
}

export function desktopTestArtifact(text) {
  const artifacts = text.split(/\r?\n/).flatMap((line) => {
    if (!line.startsWith("{")) return [];
    const value = JSON.parse(line);
    return value.reason === "compiler-artifact" &&
      value.target?.name === "kiki-desktop" &&
      value.target.kind.includes("bin") &&
      value.profile?.test &&
      value.executable
      ? [value.executable]
      : [];
  });
  assert.equal(
    artifacts.length,
    1,
    "Expected exactly one desktop binary test executable",
  );
  return artifacts[0];
}

// The workflow allocates this root before tests; workload allocation remains
// exclusive in a sibling directory, so it cannot adopt harness fixture evidence.
export async function captureHarness(
  output,
  args = [
    "--test",
    "scripts/apple-qualification.test.mjs",
    "scripts/apple-coverage.test.mjs",
    "scripts/apple-build-evidence.test.mjs",
    "scripts/apple-lane-evidence.test.mjs",
    "scripts/ci-coverage.test.mjs",
  ],
) {
  assert(
    typeof output === "string" && isAbsolute(output),
    "An absolute new harness output directory is required",
  );
  mkdirSync(output);
  const diagnostics = join(output, "harness");
  mkdirSync(diagnostics);
  const fixtures = join(diagnostics, "fixtures");
  mkdirSync(fixtures);
  const report = {
    name: "harness",
    startedAt: new Date().toISOString(),
    success: false,
  };
  try {
    await runOwnedCommand(process.execPath, args, {
      cwd: dirname(dirname(fileURLToPath(import.meta.url))),
      env: { ...process.env, KIKI_APPLE_HARNESS_DIAGNOSTICS: fixtures },
      stdoutPath: join(diagnostics, "harness.stdout.log"),
      stderrPath: join(diagnostics, "harness.stderr.log"),
      timeoutMs: 15 * 60_000,
    });
    report.success = true;
  } catch (error) {
    report.error = error.stack ?? String(error);
    throw new Error(`harness failed; see ${diagnostics}`, { cause: error });
  } finally {
    report.finishedAt = new Date().toISOString();
    writeFileSync(
      join(diagnostics, "report.json"),
      `${JSON.stringify(report, null, 2)}\n`,
    );
  }
}

async function main() {
  const root = dirname(dirname(fileURLToPath(import.meta.url)));
  const [command, output] = process.argv.slice(2);
  if (command === "harness") {
    await captureHarness(output);
    return;
  }
  if (command === "activation") {
    validateActivation({
      event: process.env.ACTIVATION_EVENT,
      actor: process.env.ACTIVATION_ACTOR,
      owner: process.env.ACTIVATION_OWNER,
      repository: process.env.ACTIVATION_REPOSITORY,
      ref: process.env.ACTIVATION_REF,
      callerWorkflow: process.env.ACTIVATION_CALLER_WORKFLOW,
      head: process.env.ACTIVATION_HEAD,
      base: process.env.ACTIVATION_BASE,
      checkout: process.env.ACTIVATION_CHECKOUT,
      runAttempt: process.env.GITHUB_RUN_ATTEMPT,
      approvedHead: process.env.ACTIVATION_APPROVED_HEAD,
      approvedEvidence: process.env.ACTIVATION_APPROVED_EVIDENCE,
      costReviewed: process.env.ACTIVATION_COST_REVIEWED,
      evidence: process.env.ACTIVATION_RESOURCE_EVIDENCE,
    });
    console.log(
      "Cost-aware activation inputs validated; billing settings remain unchanged and included usage is not reserved.",
    );
    return;
  }
  assert(
    ["preflight", "run"].includes(command) && output,
    "Expected preflight|run <new-output-directory>",
  );
  const diagnostics = resolve(output);
  mkdirSync(diagnostics); // Exclusive: never reuse old evidence.
  const report = {
    version: 1,
    laneQualified: false,
    completed: false,
    checkout: "",
    runner: {
      os: process.env.RUNNER_OS,
      arch: process.env.RUNNER_ARCH,
      image: process.env.ImageOS,
      imageVersion: process.env.ImageVersion,
    },
    profile: "dev/debug",
    compilerWrapper: "none",
    dependencyCache:
      "No compiler-output/target cache; npm registry download cache may be restored by setup-node",
    simulatorEvidence:
      "unsigned compile/link only; no Simulator boot/audio/device/signing evidence",
    steps: [],
    buildCaptures: {},
    journeys: [],
  };
  const save = () =>
    writeFileSync(
      join(diagnostics, "report.json"),
      `${JSON.stringify(report, null, 2)}\n`,
    );
  const env = {
    ...process.env,
    RUSTC_WRAPPER: "",
    RUSTC_WORKSPACE_WRAPPER: "",
    CARGO_INCREMENTAL: "0",
    CARGO_BUILD_JOBS: "2",
    CARGO_TERM_COLOR: "never",
  };
  // Offline workload inherits tools and SDK paths, never provider credentials.
  for (const name of Object.keys(env))
    if (/(API_KEY|TOKEN|SECRET|PASSWORD)/i.test(name)) delete env[name];
  async function run(
    name,
    executable,
    args,
    timeout = 15 * 60_000,
    commandEnv = env,
  ) {
    const started = Date.now();
    const step = { name, command: [executable, ...args] };
    report.steps.push(step);
    try {
      const stdout = await runOwnedCommand(executable, args, {
        cwd: root,
        env: commandEnv,
        stdoutPath: join(diagnostics, `${name}.stdout.log`),
        stderrPath: join(diagnostics, `${name}.stderr.log`),
        timeoutMs: timeout,
      });
      step.success = true;
      step.result = { code: 0, signal: null, ownedGroupAbsent: true };
      console.log(`PASS ${name} (${Date.now() - started} ms)`);
      return stdout;
    } catch (error) {
      step.success = false;
      step.error = error.message;
      throw new Error(`${name} failed; see ${diagnostics}`, { cause: error });
    } finally {
      step.elapsedMs = Date.now() - started;
      save();
    }
  }
  async function build(id, name, executable, args, timeout) {
    await run(name, executable, args, timeout);
    try {
      const capture = saveBuildCapture(
        diagnostics,
        name,
        {
          checkout: report.checkout,
          host: report.rustHost,
          cwd: root,
          command: [executable, ...args],
        },
        { code: 0, signal: null },
      );
      report.buildCaptures[id] = {
        step: name,
        file: capture.file,
        compilerArtifactCount: capture.receipt.compilerArtifactCount,
      };
      return capture.receipt.compilerMessages;
    } catch (error) {
      report.captureError = { step: name, message: error.message };
      throw error;
    } finally {
      save();
    }
  }
  try {
    assert(
      !env.CARGO_BUILD_TARGET,
      "Use native ARM64 host builds; no ambient Cargo target override",
    );
    assert(
      !env.CARGO_TARGET_DIR,
      "Use a fresh checkout-owned target directory for the baseline",
    );
    assert(
      !existsSync(join(root, "target")),
      "Baseline target directory already exists; preserve it and select a fresh checkout",
    );
    report.checkout = (
      await run("checkout", "git", ["rev-parse", "HEAD"])
    ).trim();
    assert.equal(
      process.env.APPLE_EXPECTED_CHECKOUT,
      report.checkout,
      "CI caller tested checkout differs from actual Apple checkout",
    );
    assert.equal(
      await run("tracked-inputs", "git", [
        "status",
        "--porcelain",
        "--untracked-files=no",
      ]),
      "",
      "Start qualification with clean tracked inputs",
    );
    report.appleSelection = await probeAppleSelection(
      (name, executable, args, probeEnv) =>
        run(name, executable, args, 30_000, probeEnv),
      env,
    );
    const tools = validateAppleTools({
      platform: platform(),
      arch: arch(),
      xcode: report.appleSelection.selected.xcode,
      sdk: report.appleSelection.selected.sdk,
      runtimes: JSON.parse(
        await run("simulator-runtimes", "xcrun", [
          "simctl",
          "list",
          "runtimes",
          "--json",
        ]),
      ),
      targets: await run("rust-targets", "rustup", [
        "target",
        "list",
        "--installed",
      ]),
      wrapper: process.env.RUSTC_WRAPPER ?? "",
      workspaceWrapper: process.env.RUSTC_WORKSPACE_WRAPPER ?? "",
    });
    report.tools = tools;
    await run("toolchain", "npm", ["run", "validate:toolchain"]);
    const rustc = await run("rustc", "rustc", ["-vV"]);
    report.rustHost = /^host: ([a-z0-9_-]+)$/m.exec(rustc)?.[1];
    assert.equal(
      report.rustHost,
      MAC_TARGET,
      "Rust host differs from native baseline",
    );
    await run("swift", "xcrun", ["swiftc", "--version"]);
    await run("xcodegen", "xcodegen", ["--version"]);
    await run("cocoapods", "pod", ["--version"]);
    if (command === "preflight") return;

    await run("locked-dependencies", "cargo", [
      "fetch",
      "--locked",
      "--target",
      MAC_TARGET,
      "--target",
      IOS_TARGET,
    ]);
    env.CARGO_NET_OFFLINE = "true";
    await run("macos-native-default-features", "cargo", [
      "tree",
      "--locked",
      "-p",
      "kiki-desktop",
      "--target",
      MAC_TARGET,
      "-e",
      "features",
    ]);
    await run("macos-cli-headless-features", "cargo", [
      "tree",
      "--locked",
      "-p",
      "kiki-tools",
      "-p",
      "kiki-headless",
      "--target",
      MAC_TARGET,
      "-e",
      "features",
    ]);

    await run("macos-features", "cargo", [
      "tree",
      "--locked",
      "-p",
      "kiki-desktop",
      "--target",
      MAC_TARGET,
      "--no-default-features",
      "-e",
      "features",
    ]);
    await run("ios-features", "cargo", [
      "tree",
      "--locked",
      "-p",
      "kiki-desktop",
      "--target",
      IOS_TARGET,
      "--no-default-features",
      "-e",
      "features",
    ]);
    const ownership = loadOwnership(root);
    const compilerMessages = await build(
      "desktopTests",
      "macos-test-build",
      "cargo",
      desktopTestBuildArgs,
    );
    const test = desktopTestArtifact(compilerMessages);
    const inventory = parseTests(
      await run("macos-test-inventory", test, ["--list", "--format=terse"]),
    );
    const ignoredText = await run("macos-ignored-inventory", test, [
      "--list",
      "--ignored",
      "--format=terse",
    ]);
    const ignored = ignoredText.includes(": test")
      ? parseTests(ignoredText)
      : [];
    const outcomes = validateNativeResults(
      inventory,
      ignored,
      await run("macos-tests", test, [
        "--format=pretty",
        "--color=never",
        "--test-threads=1",
      ]),
    );
    report.desktopCoverage = validateDesktopCoverage(
      ownership,
      {
        args: desktopTestBuildArgs,
        compilerMessages,
        checkout: report.checkout,
        inventory,
        outcomes,
      },
      process.env.APPLE_EXPECTED_CHECKOUT,
    );
    report.macosTests = {
      target: MAC_TARGET,
      cargoTarget: "bin:kiki-desktop",
      defaultFeatures: false,
      inventory,
      outcomes,
      ignored: Object.fromEntries(ignored.map((name) => [name, IGNORED[name]])),
    };
    save();
    await run("tsrs-validation", "npm", ["run", "validate:tsrs"]);
    for (const [transport, script] of [
      ["unix", "test:offline-native"],
      ["tcp", "test:offline-remote"],
    ]) {
      const name = `offline-${transport}`;
      const captureDirectory = join(diagnostics, `${name}-builds`);
      mkdirSync(captureDirectory);
      const args = ["--prefix", "rio", "run", script];
      const stdout = await run(name, "npm", args, undefined, {
        ...env,
        KIKI_APPLE_BUILD_CAPTURE_DIR: captureDirectory,
        KIKI_APPLE_BUILD_CAPTURE_CHECKOUT: report.checkout,
        KIKI_APPLE_BUILD_CAPTURE_HOST: report.rustHost,
      });
      const builds = readdirSync(captureDirectory)
        .filter((file) => file.endsWith(".build.json"))
        .sort()
        .map((file) => {
          const path = join(captureDirectory, file);
          const receipt = JSON.parse(readFileSync(path, "utf8"));
          assert.equal(
            receipt.invocation.checkout,
            report.checkout,
            "Journey build checkout differs",
          );
          assert.equal(
            receipt.invocation.host,
            report.rustHost,
            "Journey build host differs",
          );
          return path;
        });
      assert(builds.length > 0, "Journey build capture missing");
      report.journeys.push({
        transport,
        step: name,
        checkout: report.checkout,
        command: ["npm", ...args],
        phases: captureJourneyPhases(stdout),
        buildCaptures: builds,
        success: true, // run returned only after the existing cleanup checks.
      });
      save();
    }
    await build("cliHeadless", "native-builds", "cargo", [
      "build",
      "--locked",
      "-p",
      "kiki-tools",
      "--bin",
      "kiki-cli",
      "-p",
      "kiki-headless",
      "--bin",
      "kiki-headless",
      "--message-format=json",
    ]);
    await build(
      "macosApp",
      "macos-app-build",
      "npm",
      [
        "exec",
        "--prefix",
        "desktop",
        "--",
        "tauri",
        "build",
        "--debug",
        "--bundles",
        "app",
        "--no-sign",
        "--",
        "--locked",
        "--message-format=json",
      ],
      30 * 60_000,
    );
    const target = resolve(
      process.env.CARGO_TARGET_DIR ?? join(root, "target"),
      "debug",
    );
    await run("app-termination-driver", "xcrun", [
      "swiftc",
      join(root, "scripts/apple-app-terminate.swift"),
      "-o",
      join(diagnostics, "app-terminate"),
    ]);
    report.lifecycles = JSON.parse(
      await run("native-lifecycle", process.execPath, [
        join(root, "scripts/apple-native-smoke.mjs"),
        target,
        diagnostics,
        root,
      ]),
    );
    assert(Array.isArray(report.lifecycles), "Lifecycle results missing");
    save();
    await build(
      "iosLibrary",
      "ios-library-test-link",
      "cargo",
      [
        "test",
        "--locked",
        "-p",
        "kiki-desktop",
        "--lib",
        "--target",
        IOS_TARGET,
        "--no-default-features",
        "--no-run",
        "--message-format=json",
      ],
      30 * 60_000,
    );
    await build(
      "iosApp",
      "ios-app-link",
      "npm",
      [
        "exec",
        "--prefix",
        "desktop",
        "--",
        "tauri",
        "-vv",
        "ios",
        "build",
        "--debug",
        "--target",
        "aarch64-sim",
        "--ci",
        "--no-sign",
        "--",
        "--locked",
        "--message-format=json",
      ],
      30 * 60_000,
    );
    ownership.dependencyMetadata = JSON.parse(
      await run("locked-dependency-metadata", "cargo", [
        "metadata",
        "--locked",
        "--offline",
        "--filter-platform",
        MAC_TARGET,
        "--filter-platform",
        IOS_TARGET,
        "--format-version",
        "1",
      ]),
    );
    const actual = assembleAppleEvidence(
      ownership,
      report,
      process.env.APPLE_EXPECTED_CHECKOUT,
    );
    report.appleCoverage = validateAppleLane(
      ownership,
      actual,
      process.env.APPLE_EXPECTED_CHECKOUT,
    );
    assert.equal(
      report.appleCoverage.laneQualified,
      true,
      "Full Apple coverage did not qualify",
    );
    const tracked = await run("tracked-output-drift", "git", [
      "diff",
      "--name-only",
    ]);
    // ts-rs test exports are permitted only if they do not alter tracked source.
    assert.equal(
      tracked,
      "",
      "Qualification changed tracked inputs; inspect generated exports/scaffolding",
    );
    report.laneQualified = report.appleCoverage.laneQualified;
    report.completed = true;
  } finally {
    report.finishedAt = new Date().toISOString();
    report.workloadSha256 = createHash("sha256")
      .update(readFileSync(fileURLToPath(import.meta.url)))
      .digest("hex");
    save();
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
)
  await main();
