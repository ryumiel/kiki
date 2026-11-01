import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { runOwnedCommand } from "./apple-command.mjs";
import {
  collectWorkspaceFeatures,
  loadOwnership,
  validateOwnership,
} from "./ci-coverage.mjs";
import {
  allocateJobData,
  assertNativeWorkspaceAvailable,
} from "./ci-native-workspace.mjs";

export const PORTABLE_PACKAGES = Object.freeze([
  "kiki-core",
  "kiki-api",
  "kiki-dcs",
  "kiki-speech",
  "kiki-runtime",
  "kiki-tools",
  "kiki-test-util",
  "kiki-headless",
]);
export const LIBTEST_LIST_ARGS = Object.freeze([
  "--list",
  "--format",
  "pretty",
]);
export const TOOLS_YAML_DISABLED_TEST =
  "live_test::expectations::tests::test_load_expectations_disabled";
export const PORTABLE_FEATURE_ARGS = Object.freeze([
  "--no-default-features",
  "--features",
  "kiki-tools/scenario-yaml",
]);
export const FALLBACK_INTEGRATION =
  "rio_audio_sender::tests::fallback_authenticated_sender_reaches_real_rio_transport";
const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const sha256 = (value) => createHash("sha256").update(value).digest("hex");
const targetKey = (p, t) => `${p}/${[...t.kind].sort().join("+")}/${t.name}`;

export function parseInventory(stdout) {
  const names = stdout.split(/\r?\n/).flatMap((line) => {
    const match = line.match(/^(.+): test$/);
    return match ? [match[1]] : [];
  });
  assert.equal(
    new Set(names).size,
    names.length,
    "Duplicate harness test identity",
  );
  const summaries = [...stdout.matchAll(/^(\d+) tests?, (\d+) benchmarks?$/gm)];
  assert.equal(
    summaries.length,
    1,
    "Missing/mixed harness inventory completion",
  );
  assert.equal(
    Number(summaries[0][1]),
    names.length,
    "Truncated harness inventory",
  );
  assert.equal(
    Number(summaries[0][2]),
    0,
    "Benchmark execution is not collected",
  );
  return names.sort();
}
export function parseOutcomes(stdout, inventory) {
  const outcomes = Object.create(null);
  for (const line of stdout.split(/\r?\n/)) {
    const match = line.match(/^test (.+) \.\.\. (ok|ignored(?:, .*)?|FAILED)$/);
    if (!match) continue;
    let name = match[1];
    // Pretty libtest adds this display annotation to should_panic tests.
    // Preserve an exact listed identity before removing one optional suffix.
    const panicSuffix = " - should panic";
    if (!inventory.includes(name) && name.endsWith(panicSuffix))
      name = name.slice(0, -panicSuffix.length);
    assert(!Object.hasOwn(outcomes, name), "Duplicate harness outcome");
    outcomes[name] = match[2].startsWith("ignored") ? "ignored" : match[2];
  }
  assert.deepEqual(
    Object.keys(outcomes).sort(),
    [...inventory].sort(),
    "Missing/unknown harness outcome",
  );
  assert(
    Object.values(outcomes).every((o) => o === "ok" || o === "ignored"),
    "Failed harness outcome",
  );
  const summaries = [
    ...stdout.matchAll(
      /^test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;.*$/gm,
    ),
  ];
  assert.equal(summaries.length, 1, "Missing/mixed harness completion");
  const [passed, failed, ignored] = summaries[0].slice(1).map(Number);
  assert.equal(failed, 0);
  assert.equal(
    passed,
    Object.values(outcomes).filter((v) => v === "ok").length,
  );
  assert.equal(
    ignored,
    Object.values(outcomes).filter((v) => v === "ignored").length,
  );
  return outcomes;
}
function compilerRecords(messages) {
  const records = messages
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const finished = records.filter((r) => r.reason === "build-finished");
  assert(
    finished.length === 1 &&
      finished[0].success === true &&
      records.at(-1) === finished[0],
    "Incomplete/mixed portable test build",
  );
  return records;
}

export function selectHarnesses(messages, metadata) {
  const records = compilerRecords(messages);
  const packages = metadata.packages.filter(
    (p) =>
      metadata.workspace_members.includes(p.id) &&
      PORTABLE_PACKAGES.includes(p.name),
  );
  assert.equal(
    packages.length,
    PORTABLE_PACKAGES.length,
    "Missing selected portable package",
  );
  // --no-default-features controls the selected packages, not dependency edges.
  // Dependency edges retain DCS YAML; tools YAML is selected explicitly.
  // Check every selected compiler context, including dependency/example/build
  // artifacts, without admitting any other feature or hardware capability.
  for (const artifact of records) {
    if (artifact.reason !== "compiler-artifact") continue;
    const pkg = packages.find((p) => p.id === artifact.package_id);
    if (!pkg) continue;
    assert.deepEqual(
      [...artifact.features].sort(),
      pkg.name === "kiki-dcs"
        ? ["default", "scenario-yaml"]
        : pkg.name === "kiki-tools"
          ? ["scenario-yaml"]
          : [],
      "Unexpected selected portable features",
    );
  }
  const expected = packages.flatMap((p) =>
    p.targets
      .filter(
        (t) =>
          t.test &&
          t.kind.some((k) => ["lib", "bin", "test"].includes(k)) &&
          !t["required-features"]?.length,
      )
      .map((t) => ({ p, t })),
  );
  const actual = records.filter(
    (r) =>
      r.reason === "compiler-artifact" &&
      r.profile?.test &&
      packages.some((p) => p.id === r.package_id),
  );
  assert.equal(
    actual.length,
    expected.length,
    "Missing/extra portable harness target",
  );
  return expected
    .map(({ p, t }) => {
      const matches = actual.filter(
        (a) =>
          a.package_id === p.id &&
          a.target.name === t.name &&
          JSON.stringify(a.target.kind) === JSON.stringify(t.kind),
      );
      assert.equal(matches.length, 1, "Missing/duplicate declared test target");
      const a = matches[0];
      assert(typeof a.executable === "string" && isAbsolute(a.executable));
      assert.equal(
        a.profile.opt_level,
        "0",
        "Unexpected portable test profile",
      );
      return {
        package: p.name,
        cargoTarget: {
          package: p.name,
          name: t.name,
          kind: t.kind,
          test: t.test,
          doctest: t.doctest,
          requiredFeatures: t["required-features"] || [],
        },
        executable: a.executable,
        compiler: a,
      };
    })
    .sort((a, b) =>
      targetKey(a.package, a.cargoTarget).localeCompare(
        targetKey(b.package, b.cargoTarget),
      ),
    );
}

// This separate Cargo invocation must retain the disabled-feature branch that
// the primary YAML-enabled tools harness cannot contain.
export function selectToolsYamlDisabledHarness(messages, metadata) {
  const records = compilerRecords(messages);
  const pkg = metadata.packages.find((p) => p.name === "kiki-tools");
  assert(
    pkg && metadata.workspace_members.includes(pkg.id),
    "Missing tools package",
  );
  for (const record of collectWorkspaceFeatures(messages, metadata))
    assert(
      !record.features.some((f) =>
        ["audio-hardware", "gamepad", "vosk-recognition"].includes(f),
      ),
      "Hardware feature escaped disabled YAML selection",
    );
  const contexts = records.filter(
    (r) => r.reason === "compiler-artifact" && r.package_id === pkg.id,
  );
  assert(contexts.length, "Missing tools compiler contexts");
  for (const context of contexts)
    assert.deepEqual(
      context.features,
      [],
      "Disabled YAML build has tools features",
    );
  const tests = records.filter(
    (r) =>
      r.reason === "compiler-artifact" &&
      r.profile?.test &&
      metadata.workspace_members.includes(r.package_id),
  );
  assert.equal(tests.length, 1, "Missing/extra disabled YAML harness");
  const artifact = tests[0];
  const declared = pkg.targets.find(
    (t) =>
      t.name === "kiki_tools" &&
      JSON.stringify(t.kind) === JSON.stringify(["lib"]),
  );
  assert(declared?.test, "Missing declared tools library tests");
  assert.equal(artifact.package_id, pkg.id);
  assert.deepEqual(artifact.target.kind, declared.kind);
  assert.equal(artifact.target.name, declared.name);
  assert.equal(artifact.target.test, declared.test);
  assert.equal(artifact.target.doctest, declared.doctest);
  assert.deepEqual(
    artifact.target["required-features"] || [],
    declared["required-features"] || [],
  );
  assert.equal(artifact.manifest_path, pkg.manifest_path);
  assert.equal(artifact.target.src_path, declared.src_path);
  assert(
    isAbsolute(artifact.manifest_path) && isAbsolute(artifact.target.src_path),
  );
  assert.equal(
    artifact.profile.opt_level,
    "0",
    "Unexpected disabled YAML profile",
  );
  assert(
    typeof artifact.executable === "string" && isAbsolute(artifact.executable),
  );
  return artifact;
}

export function validateToolsYamlDisabledResults(listing, stdout) {
  const inventory = parseInventory(listing);
  assert.deepEqual(
    inventory,
    [TOOLS_YAML_DISABLED_TEST],
    "Missing/extra disabled YAML test",
  );
  const outcomes = parseOutcomes(stdout, inventory);
  assert.equal(
    outcomes[TOOLS_YAML_DISABLED_TEST],
    "ok",
    "Disabled YAML test must execute",
  );
  return { inventory, outcomes };
}

export async function collectToolsYamlDisabled(run, metadata, target) {
  const disabledTarget = mkdtempSync(
    join(os.tmpdir(), "kiki-linux-yaml-disabled-"),
  );
  const disabledCompiled = await run("tools-yaml-disabled-build", "cargo", [
    "test",
    "--locked",
    "--target",
    target,
    "--target-dir",
    disabledTarget,
    "-p",
    "kiki-tools",
    "--lib",
    "--no-default-features",
    "--no-run",
    "--message-format=json",
  ]);
  const disabled = selectToolsYamlDisabledHarness(disabledCompiled, metadata);
  const disabledPath = relative(
    realpathSync(disabledTarget),
    realpathSync(disabled.executable),
  );
  assert(
    !isAbsolute(disabledPath) &&
      !disabledPath.startsWith("..") &&
      disabledPath.startsWith(`${target}/debug/`),
    "Disabled YAML harness outside target/profile",
  );
  const disabledSha256 = sha256(readFileSync(disabled.executable));
  const disabledListing = await run(
    "tools-yaml-disabled-list",
    disabled.executable,
    [TOOLS_YAML_DISABLED_TEST, "--exact", ...LIBTEST_LIST_ARGS],
    30_000,
  );
  const disabledStdout = await run(
    "tools-yaml-disabled-test",
    disabled.executable,
    [TOOLS_YAML_DISABLED_TEST, "--exact", "--format", "pretty"],
    180_000,
  );
  const disabledResults = validateToolsYamlDisabledResults(
    disabledListing,
    disabledStdout,
  );
  assert.equal(
    sha256(readFileSync(disabled.executable)),
    disabledSha256,
    "Disabled YAML harness changed during collection",
  );
  return {
    configuration: "linux-tools-yaml-disabled",
    target,
    defaultFeatures: false,
    enabledFeatures: [],
    compilerTarget: disabledTarget,
    compilerTargetInitiallyEmpty: true,
    compiler: disabled,
    executableSha256: disabledSha256,
    ...disabledResults,
    limit:
      "Exact disabled-feature test only; primary YAML integration remains required",
  };
}

// Collection intentionally supplies no lane qualification. Fixed expectations
// and unresolved native ownership must be independently reviewed before a
// separate current-source run can establish the required Linux result.
export async function collectLinuxPortable(workspace = root) {
  assert.equal(
    process.platform,
    "linux",
    "Linux inventory requires actual Linux execution",
  );
  assert.equal(
    process.arch,
    "x64",
    "Linux inventory requires the declared x86_64 target",
  );
  assert(
    !process.env.RUSTC_WRAPPER && !process.env.RUSTC_WORKSPACE_WRAPPER,
    "No-wrapper baseline requires compiler wrappers unset",
  );
  assertNativeWorkspaceAvailable(workspace);
  assert.equal(
    execFileSync("git", ["status", "--porcelain", "--untracked-files=normal"], {
      cwd: workspace,
      encoding: "utf8",
    }).trim(),
    "",
    "Inventory collection requires a clean committed candidate",
  );
  const parent = join(workspace, "target/ci");
  mkdirSync(parent, { recursive: true });
  const output = mkdtempSync(join(parent, "linux-portable-"));
  const compilerTarget = mkdtempSync(join(os.tmpdir(), "kiki-linux-target-"));
  const data = allocateJobData(workspace, "rust");
  const env = {
    ...process.env,
    CARGO_TARGET_DIR: compilerTarget,
    CARGO_INCREMENTAL: "0",
    KIKI_DATA_DIR: data.dataPath,
  };
  const checkout = execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: workspace,
    encoding: "utf8",
  }).trim();
  if (env.GITHUB_ACTIONS === "true")
    assert.equal(
      checkout,
      env.KIKI_LINUX_EXPECTED_CHECKOUT,
      "Linux checkout differs from selected context",
    );
  const report = {
    version: 1,
    configuration: "linux-portable-coverage",
    checkout,
    target: "x86_64-unknown-linux-gnu",
    profile: "test",
    packages: [...PORTABLE_PACKAGES],
    defaultFeatures: false,
    enabledFeatures: ["kiki-tools/scenario-yaml"],
    laneQualified: false,
    collection: "incomplete",
    runner: {
      platform: os.platform(),
      architecture: os.arch(),
      release: os.release(),
      cpus: os.cpus().length,
      node: process.version,
      environment: env.RUNNER_ENVIRONMENT || null,
      image: env.ImageOS || null,
    },
    compilerTarget,
    compilerTargetInitiallyEmpty: true,
    compilerWrapper: null,
    dependencyCache: {
      restoreRequested: false,
      registryPresentBefore: existsSync(
        join(env.CARGO_HOME || join(os.homedir(), ".cargo"), "registry/src"),
      ),
      gitPresentBefore: existsSync(
        join(env.CARGO_HOME || join(os.homedir(), ".cargo"), "git/db"),
      ),
    },
    steps: [],
    harnesses: [],
  };
  const reportFile = join(output, "report.json");
  const save = () =>
    writeFileSync(reportFile, JSON.stringify(report, null, 2) + "\n");
  async function run(name, executable, args, timeoutMs = 600_000) {
    const step = {
      name,
      command: [executable, ...args],
      success: false,
      startedAt: new Date().toISOString(),
    };
    report.steps.push(step);
    save();
    const start = performance.now();
    try {
      const stdout = await runOwnedCommand(executable, args, {
        cwd: workspace,
        env,
        stdoutPath: join(output, `${name}.stdout.log`),
        stderrPath: join(output, `${name}.stderr.log`),
        timeoutMs,
      });
      step.success = true;
      return stdout;
    } finally {
      step.elapsedMs = performance.now() - start;
      save();
    }
  }
  try {
    report.rustc = await run("rustc", "rustc", ["--version", "--verbose"]);
    assert(/^host: x86_64-unknown-linux-gnu\r?$/m.test(report.rustc));
    report.npm = (await run("npm", "npm", ["--version"])).trim();
    // Resolve only metadata first; this may fetch declared registry index data,
    // never a target/compiler cache. The guard then runs offline against it.
    await run("metadata", "cargo", [
      "metadata",
      "--locked",
      "--no-deps",
      "--format-version",
      "1",
    ]);
    const context = loadOwnership(workspace);
    report.ownership = validateOwnership(
      context.manifest,
      context.metadata,
      context.sources,
    );
    const packageArgs = PORTABLE_PACKAGES.flatMap((p) => ["-p", p]);
    const selection = [
      "--locked",
      "--target",
      report.target,
      ...packageArgs,
      ...PORTABLE_FEATURE_ARGS,
    ];
    await run("clippy", "cargo", [
      "clippy",
      ...selection,
      "--all-targets",
      "--",
      "-D",
      "warnings",
    ]);
    const compiled = await run("test-build", "cargo", [
      "test",
      ...selection,
      "--no-run",
      "--message-format=json",
    ]);
    report.resolvedWorkspaceFeatures = collectWorkspaceFeatures(
      compiled,
      context.metadata,
    );
    assert(
      !report.resolvedWorkspaceFeatures.some((r) =>
        r.features.some((f) =>
          ["audio-hardware", "gamepad", "vosk-recognition"].includes(f),
        ),
      ),
      "Hardware feature escaped portable selection",
    );
    const harnesses = selectHarnesses(compiled, context.metadata);
    for (let index = 0; index < harnesses.length; index++) {
      const h = harnesses[index];
      const executablePath = relative(
        realpathSync(compilerTarget),
        realpathSync(h.executable),
      );
      assert(
        !isAbsolute(executablePath) &&
          !executablePath.startsWith("..") &&
          executablePath.startsWith(`${report.target}/debug/`),
        "Harness outside selected compiler target/profile",
      );
      const executableSha256 = sha256(readFileSync(h.executable));
      const inventory = parseInventory(
        await run(`list-${index}`, h.executable, LIBTEST_LIST_ARGS, 30_000),
      );
      const outcomes = parseOutcomes(
        await run(
          `test-${index}`,
          h.executable,
          ["--format", "pretty"],
          180_000,
        ),
        inventory,
      );
      assert.equal(
        sha256(readFileSync(h.executable)),
        executableSha256,
        "Harness changed during collection",
      );
      report.harnesses.push({
        ...h,
        executableSha256,
        inventory,
        outcomes,
        classification: inventory.length
          ? "test-execution"
          : "compile-only-no-test-credit",
      });
      save();
    }
    report.toolsYamlDisabled = await collectToolsYamlDisabled(
      run,
      context.metadata,
      report.target,
    );
    save();
    const runtime = report.harnesses.find(
      (h) => h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib"),
    );
    assert(
      runtime?.inventory.includes(FALLBACK_INTEGRATION),
      "Required Rust/Rio fallback integration disappeared",
    );
    const integration = parseOutcomes(
      await run(
        "fallback-integration",
        runtime.executable,
        [FALLBACK_INTEGRATION, "--ignored", "--exact", "--format", "pretty"],
        90_000,
      ),
      [FALLBACK_INTEGRATION],
    );
    assert.equal(integration[FALLBACK_INTEGRATION], "ok");
    report.explicitFallbackIntegration = {
      test: FALLBACK_INTEGRATION,
      outcomes: integration,
    };
    const docPackages = PORTABLE_PACKAGES.filter((name) =>
      context.metadata.packages
        .find((p) => p.name === name)
        .targets.some((t) => t.doctest && t.kind.includes("lib")),
    );
    await run("doctests", "cargo", [
      "test",
      "--locked",
      "--target",
      report.target,
      ...docPackages.flatMap((p) => ["-p", p]),
      "--no-default-features",
      "--doc",
    ]);
    for (const unit of [
      {
        name: "platform",
        source: "crates/kiki-desktop/src/platform.rs",
        harness: "crates/kiki-desktop/src/platform.rs",
        obligation: "linux-source-platform",
        reportKey: "sourcePlatform",
        limit:
          "Only actual platform.rs assertions; no Tauri shell or desktop Unix adapter execution credit",
      },
      {
        name: "bootstrap-file",
        source: "crates/kiki-desktop/src/bootstrap_file.rs",
        harness: "scripts/bootstrap-file-tests.rs",
        obligation: "linux-bootstrap-file",
        reportKey: "bootstrapFile",
        limit:
          "Production filesystem-read decision only; no Linux BootstrapState parsing, projection or persistence execution credit. Full desktop bootstrap tests remain unchanged.",
      },
    ]) {
      const sourceBytes = readFileSync(join(workspace, unit.source));
      const harnessBytes = readFileSync(join(workspace, unit.harness));
      for (const [path, bytes] of [
        [unit.source, sourceBytes],
        [unit.harness, harnessBytes],
      ])
        assert.equal(
          sha256(bytes),
          sha256(
            execFileSync("git", ["show", `${checkout}:${path}`], {
              cwd: workspace,
            }),
          ),
          "Source-unit input differs from checkout",
        );
      const sourceExecutable = join(compilerTarget, `kiki-linux-${unit.name}`);
      await run(`${unit.name}-build`, "rustc", [
        "--test",
        "--edition=2021",
        "--target",
        report.target,
        join(workspace, unit.harness),
        "-o",
        sourceExecutable,
      ]);
      const sourceInventory = parseInventory(
        await run(`${unit.name}-list`, sourceExecutable, LIBTEST_LIST_ARGS),
      );
      const expectedSource = context.manifest.obligations.find(
        (o) => o.id === unit.obligation,
      ).expectedTests;
      assert.deepEqual(
        sourceInventory,
        [...expectedSource].sort(),
        "Missing/extra Linux source-unit test",
      );
      const sourceOutcomes = parseOutcomes(
        await run(`${unit.name}-tests`, sourceExecutable, [
          "--format",
          "pretty",
        ]),
        sourceInventory,
      );
      report[unit.reportKey] = {
        source: unit.source,
        sourceSha256: sha256(sourceBytes),
        harness: unit.harness,
        harnessSha256: sha256(harnessBytes),
        executableSha256: sha256(readFileSync(sourceExecutable)),
        inventory: sourceInventory,
        outcomes: sourceOutcomes,
        limit: unit.limit,
      };
      save();
    }
    await run("products", "node", [
      "rio/scripts/prepare-portable-products.cjs",
    ]);
    await run(
      "lifecycles",
      "node",
      ["scripts/portable-lifecycle.mjs", output],
      90_000,
    );
    await run(
      "simulation",
      "npm",
      ["--prefix", "rio", "run", "test:simulation"],
      180_000,
    );
    assert.equal(
      execFileSync("git", ["rev-parse", "HEAD"], {
        cwd: workspace,
        encoding: "utf8",
      }).trim(),
      checkout,
      "Linux source revision changed",
    );
    report.collection = "complete";
    report.qualification =
      "Pending independent fixed-inventory and native ownership review; collection is not qualification";
    return { output, reportFile, report };
  } catch (error) {
    report.error = String(error);
    throw error;
  } finally {
    report.finishedAt = new Date().toISOString();
    save();
  }
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  assert.equal(
    process.argv.length,
    2,
    "Usage: node scripts/collect-linux-portable.mjs (collection only, never lane qualification)",
  );
  const result = await collectLinuxPortable();
  console.log(
    JSON.stringify({
      report: relative(root, result.reportFile),
      laneQualified: false,
      collection: result.report.collection,
    }),
  );
}
