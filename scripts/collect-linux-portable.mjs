import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import os from "node:os";
import { dirname, isAbsolute, join, relative, resolve, sep } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { runOwnedCommand } from "./apple-command.mjs";
import { collectWorkspaceFeatures, loadCoverage } from "./ci-coverage.mjs";
import {
  allocateJobData,
  assertNativeWorkspaceAvailable,
} from "./ci-native-workspace.mjs";

import {
  LIBTEST_LIST_ARGS,
  parseInventory,
  parseOutcomes,
} from "./libtest-results.mjs";

export const PORTABLE_PACKAGES = Object.freeze([
  "kiki-core",
  "kiki-api",
  "kiki-dcs",
  "kiki-speech",
  "kiki-runtime",
  "kiki-tools",
  "kiki-cli",
  "kiki-test-util",
  "kiki-headless",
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
const SOURCE_UNITS = [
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
];

function validateSourceCollectedExecution(context, report, expectedCheckout) {
  assert.equal(report.checkout, expectedCheckout, "Changed source checkout");
  assert.equal(report.target, "x86_64-unknown-linux-gnu");
  assert.equal(report.profile, "test");
  assert.equal(report.runner.platform, "linux");
  assert.equal(report.runner.architecture, "x64");
  assert.equal(report.compilerWrapper, null, "Unexpected compiler wrapper");
  assert.equal(
    report.compilerTargetInitiallyEmpty,
    true,
    "Source target was not fresh",
  );
  assert(isAbsolute(report.compilerTarget), "Missing source compiler target");
  const workspace = context.metadata.workspace_root;
  const rust = readFileSync(
    join(workspace, "rust-toolchain.toml"),
    "utf8",
  ).match(/^channel\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"/m)?.[1];
  assert(rust && report.rustc.startsWith(`rustc ${rust} (`));
  for (const line of [`host: ${report.target}`, `release: ${rust}`])
    assert.equal(
      report.rustc.split(/\r?\n/).filter((v) => v === line).length,
      1,
      "Changed standalone compiler identity",
    );
  const step = (name, command) => {
    const matches = report.steps.filter((s) => s.name === name);
    assert.equal(matches.length, 1, "Missing/duplicate source command");
    assert.equal(matches[0].success, true, "Source command failed");
    assert.deepEqual(matches[0].command, command, "Changed source command");
    return report.steps.indexOf(matches[0]);
  };
  const compilerStep = step("rustc", ["rustc", "--version", "--verbose"]);
  return SOURCE_UNITS.map((unit) => {
    const record = report[unit.reportKey];
    assert(record && typeof record === "object", "Missing source evidence");
    assert.equal(record.source, unit.source, "Changed source selection");
    assert.equal(record.harness, unit.harness, "Changed source harness");
    for (const key of ["source", "harness"]) {
      const bytes = readFileSync(join(workspace, unit[key]));
      const committed = execFileSync(
        "git",
        ["show", `${expectedCheckout}:${unit[key]}`],
        { cwd: workspace },
      );
      assert.equal(sha256(bytes), sha256(committed), "Changed source input");
      assert.equal(
        record[`${key}Sha256`],
        sha256(committed),
        "Forged source digest",
      );
    }
    const executable = join(report.compilerTarget, `kiki-linux-${unit.name}`);
    assert.equal(record.executable, executable, "Changed source executable");
    assert(
      lstatSync(executable).isFile(),
      "Source executable is not a regular file",
    );
    const executableHash = sha256(readFileSync(executable));
    assert.equal(
      record.executableSha256,
      executableHash,
      "Changed source binary",
    );
    assert.equal(
      record.executableSha256After,
      executableHash,
      "Source binary changed during execution",
    );
    const built = step(`${unit.name}-build`, [
      "rustc",
      "--test",
      "--edition=2021",
      "--target",
      report.target,
      join(workspace, unit.harness),
      "-o",
      executable,
    ]);
    const listed = step(`${unit.name}-list`, [
      executable,
      ...LIBTEST_LIST_ARGS,
    ]);
    const tested = step(`${unit.name}-tests`, [
      executable,
      "--format",
      "pretty",
    ]);
    assert(
      compilerStep < built && built < listed && listed < tested,
      "Invalid source command order",
    );
    const inventory = parseInventory(record.listOutput);
    assert.deepEqual(inventory, record.inventory, "Forged source inventory");
    const outcomes = parseOutcomes(record.testOutput, inventory);
    assert.deepEqual(
      Object.entries(outcomes).sort(),
      Object.entries(record.outcomes).sort(),
      "Forged source outcomes",
    );
    assert(inventory.length > 0, "Empty required Linux source suite");
    assert(
      Object.values(outcomes).every((o) => o === "ok"),
      "Source tests must execute",
    );
    return {
      configuration: unit.obligation,
      execution: "valid",
      laneQualified: false,
    };
  });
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
    assert.deepEqual(
      record.features,
      record.package === "kiki-dcs" ? ["default", "scenario-yaml"] : [],
      "Unexpected disabled YAML compiler features",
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
    dirname(disabled.manifest_path),
  );
  const disabledStdout = await run(
    "tools-yaml-disabled-test",
    disabled.executable,
    [TOOLS_YAML_DISABLED_TEST, "--exact", "--format", "pretty"],
    180_000,
    dirname(disabled.manifest_path),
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

// Keep the existing exact fallback command bound to its primary executable.
async function collectFallbackIntegration(run, runtime, checkout, cwd) {
  const fallbackSha256 = sha256(readFileSync(runtime.executable));
  assert.equal(
    fallbackSha256,
    runtime.executableSha256,
    "Runtime changed before fallback",
  );
  const integration = parseOutcomes(
    await run(
      "fallback-integration",
      runtime.executable,
      [FALLBACK_INTEGRATION, "--ignored", "--exact", "--format", "pretty"],
      90_000,
      cwd,
    ),
    [FALLBACK_INTEGRATION],
  );
  assert.equal(integration[FALLBACK_INTEGRATION], "ok");
  assert.equal(
    sha256(readFileSync(runtime.executable)),
    fallbackSha256,
    "Runtime changed during fallback",
  );
  return {
    checkout,
    cargoTarget: runtime.cargoTarget,
    executable: runtime.executable,
    executableSha256: fallbackSha256,
    compilerFeatures: runtime.compiler.features,
    test: FALLBACK_INTEGRATION,
    outcomes: integration,
  };
}

// Current-run intake only: metadata/compiler discovery, independent raw lists,
// actual outcomes and byte identity. No archived names or target counts.
function validatePortableCollectedExecution(
  context,
  report,
  compiled,
  checkout,
  output,
) {
  assert.equal(report.checkout, checkout, "Changed source checkout");
  assert.equal(report.target, "x86_64-unknown-linux-gnu");
  assert.equal(report.profile, "test");
  assert.equal(report.defaultFeatures, false);
  assert.deepEqual(report.packages, PORTABLE_PACKAGES);
  assert.deepEqual(report.enabledFeatures, ["kiki-tools/scenario-yaml"]);
  const selected = selectHarnesses(compiled, context.metadata);
  const key = (h) => targetKey(h.package, h.cargoTarget);
  assert.deepEqual(
    report.harnesses.map(key).sort(),
    selected.map(key).sort(),
    "Missing/duplicate current harness",
  );
  const contexts = compilerRecords(compiled).filter(
    (r) =>
      r.reason === "compiler-artifact" &&
      context.metadata.workspace_members.includes(r.package_id),
  );
  const ids = contexts.map(
    (r) =>
      `${r.package_id}/${r.target.kind.join("+")}/${r.target.name}/${r.profile.test}`,
  );
  assert.equal(new Set(ids).size, ids.length, "Duplicate compiler context");
  assert.deepEqual(
    report.resolvedWorkspaceFeatures,
    collectWorkspaceFeatures(compiled, context.metadata),
  );
  let suites = 0;
  for (const [index, h] of report.harnesses.entries()) {
    const compiler = selected.find((s) => key(s) === key(h));
    assert.deepEqual(h.compiler, compiler.compiler, "Changed compiler receipt");
    assert.deepEqual(h.cargoTarget, compiler.cargoTarget);
    assert.equal(h.executable, compiler.executable);
    assert.equal(
      sha256(readFileSync(h.executable)),
      h.executableSha256,
      "Changed collected binary",
    );
    const inventory = parseInventory(
      readFileSync(join(output, `list-${index}.stdout.log`), "utf8"),
    );
    const outcomes = parseOutcomes(
      readFileSync(join(output, `test-${index}.stdout.log`), "utf8"),
      inventory,
    );
    assert.deepEqual(h.inventory, inventory, "Forged current listing");
    assert.deepEqual(
      Object.entries(h.outcomes).sort(),
      Object.entries(outcomes).sort(),
      "Incomplete raw outcomes",
    );
    assert.equal(
      h.classification,
      inventory.length ? "test-execution" : "compile-only-no-test-credit",
    );
    for (const [name, outcome] of Object.entries(outcomes))
      assert.equal(
        outcome,
        name === FALLBACK_INTEGRATION && h.package === "kiki-runtime"
          ? "ignored"
          : "ok",
        "Unexpected ignored current test",
      );
    if (inventory.length) suites++;
  }
  const runtime = report.harnesses.find(
    (h) => h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib"),
  );
  assert.equal(
    runtime?.outcomes[FALLBACK_INTEGRATION],
    "ignored",
    "Required primary fallback missing",
  );
  const fallback = report.explicitFallbackIntegration;
  assert(fallback, "Separate runtime fallback pass required");
  assert.equal(fallback.checkout, checkout);
  assert.equal(fallback.test, FALLBACK_INTEGRATION);
  assert.equal(fallback.executable, runtime.executable);
  assert.equal(fallback.executableSha256, runtime.executableSha256);
  assert.deepEqual(fallback.cargoTarget, runtime.cargoTarget);
  assert.deepEqual(fallback.compilerFeatures, runtime.compiler.features);
  const actualFallback = parseOutcomes(
    readFileSync(join(output, "fallback-integration.stdout.log"), "utf8"),
    [FALLBACK_INTEGRATION],
  );
  assert.equal(actualFallback[FALLBACK_INTEGRATION], "ok");
  assert.deepEqual(
    Object.entries(fallback.outcomes),
    Object.entries(actualFallback),
  );
  return {
    execution: "validated",
    laneQualified: false,
    suites,
    primary: { execution: "valid", laneQualified: false },
    fallback: { execution: "valid", laneQualified: false },
  };
}

// Producer-local intake of the separate build, while its actual binary and
// command logs still exist. This is not a report import or a new public API.
function validateToolsYamlDisabledCollectedExecution(
  context,
  report,
  output,
  checkout,
) {
  assert.equal(report.checkout, checkout, "Changed disabled YAML checkout");
  assert.equal(report.target, "x86_64-unknown-linux-gnu");
  assert.equal(report.profile, "test");
  assert.equal(report.runner.platform, "linux");
  assert.equal(report.runner.architecture, "x64");
  assert.equal(report.compilerWrapper, null);
  const record = report.toolsYamlDisabled;
  assert.equal(record.configuration, "linux-tools-yaml-disabled");
  assert.equal(record.target, report.target);
  assert.equal(record.defaultFeatures, false);
  assert.deepEqual(record.enabledFeatures, []);
  assert.equal(record.compilerTargetInitiallyEmpty, true);
  assert(isAbsolute(record.compilerTarget));
  const raw = (name) =>
    readFileSync(join(output, `${name}.stdout.log`), "utf8");
  const compiled = raw("tools-yaml-disabled-build");
  const members = new Set(context.metadata.workspace_members);
  const contexts = compilerRecords(compiled).filter(
    (r) => r.reason === "compiler-artifact" && members.has(r.package_id),
  );
  const identities = contexts.map(
    (r) =>
      `${r.package_id}/${r.target.kind.join("+")}/${r.target.name}/${r.profile.test ? "test" : "build"}`,
  );
  assert.equal(
    new Set(identities).size,
    identities.length,
    "Duplicate disabled YAML compiler context",
  );
  const compiler = selectToolsYamlDisabledHarness(compiled, context.metadata);
  assert.deepEqual(
    record.compiler,
    compiler,
    "Changed disabled YAML compiler receipt",
  );
  const executable = compiler.executable;
  assert(
    lstatSync(executable).isFile(),
    "Disabled YAML executable is not a regular file",
  );
  const path = relative(
    realpathSync(record.compilerTarget),
    realpathSync(executable),
  );
  assert(
    !isAbsolute(path) &&
      !path.startsWith("..") &&
      path.startsWith(`${join(report.target, "debug")}${sep}`),
    "Disabled YAML executable outside owned target",
  );
  assert.equal(
    sha256(readFileSync(executable)),
    record.executableSha256,
    "Changed disabled YAML binary",
  );
  const step = (name, command) => {
    const matches = report.steps.filter((s) => s.name === name);
    assert.equal(matches.length, 1, "Missing/duplicate disabled YAML command");
    assert.equal(matches[0].success, true, "Disabled YAML command failed");
    assert.deepEqual(
      matches[0].command,
      command,
      "Changed disabled YAML command",
    );
    return report.steps.indexOf(matches[0]);
  };
  const built = step("tools-yaml-disabled-build", [
    "cargo",
    "test",
    "--locked",
    "--target",
    report.target,
    "--target-dir",
    record.compilerTarget,
    "-p",
    "kiki-tools",
    "--lib",
    "--no-default-features",
    "--no-run",
    "--message-format=json",
  ]);
  const listed = step("tools-yaml-disabled-list", [
    executable,
    TOOLS_YAML_DISABLED_TEST,
    "--exact",
    ...LIBTEST_LIST_ARGS,
  ]);
  const tested = step("tools-yaml-disabled-test", [
    executable,
    TOOLS_YAML_DISABLED_TEST,
    "--exact",
    "--format",
    "pretty",
  ]);
  assert(
    built < listed && listed < tested,
    "Changed disabled YAML command order",
  );
  const results = validateToolsYamlDisabledResults(
    raw("tools-yaml-disabled-list"),
    raw("tools-yaml-disabled-test"),
  );
  assert.deepEqual(
    record.inventory,
    results.inventory,
    "Forged disabled YAML inventory",
  );
  assert.deepEqual(
    Object.entries(record.outcomes).sort(),
    Object.entries(results.outcomes).sort(),
    "Forged disabled YAML outcomes",
  );
  return {
    configuration: record.configuration,
    execution: "valid",
    laneQualified: false,
  };
}

// Collection reports current execution only and never supplies native/RC lane qualification.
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
    writeFileSync(reportFile, `${JSON.stringify(report, null, 2)}\n`);
  async function run(
    name,
    executable,
    args,
    timeoutMs = 600_000,
    cwd = workspace,
  ) {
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
        cwd,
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
    const context = loadCoverage(workspace);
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
    // Direct libtest invocations need the same package directory as cargo test.
    const packageDirectories = new Map(
      context.metadata.packages.map((pkg) => [
        pkg.id,
        dirname(pkg.manifest_path),
      ]),
    );
    for (let index = 0; index < harnesses.length; index++) {
      const h = harnesses[index];
      const cwd = packageDirectories.get(h.compiler.package_id);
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
        await run(
          `list-${index}`,
          h.executable,
          LIBTEST_LIST_ARGS,
          30_000,
          cwd,
        ),
      );
      const outcomes = parseOutcomes(
        await run(
          `test-${index}`,
          h.executable,
          ["--format", "pretty"],
          180_000,
          cwd,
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
    report.explicitFallbackIntegration = await collectFallbackIntegration(
      run,
      runtime,
      checkout,
      packageDirectories.get(runtime.compiler.package_id),
    );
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
    for (const unit of SOURCE_UNITS) {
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
      const executableSha256 = sha256(readFileSync(sourceExecutable));
      const listOutput = await run(
        `${unit.name}-list`,
        sourceExecutable,
        LIBTEST_LIST_ARGS,
      );
      const sourceInventory = parseInventory(listOutput);
      assert(sourceInventory.length > 0, "Empty required Linux source suite");
      const testOutput = await run(`${unit.name}-tests`, sourceExecutable, [
        "--format",
        "pretty",
      ]);
      const sourceOutcomes = parseOutcomes(testOutput, sourceInventory);
      const executableSha256After = sha256(readFileSync(sourceExecutable));
      assert.equal(
        executableSha256After,
        executableSha256,
        "Source binary changed during execution",
      );
      report[unit.reportKey] = {
        source: unit.source,
        sourceSha256: sha256(sourceBytes),
        harness: unit.harness,
        harnessSha256: sha256(harnessBytes),
        executable: sourceExecutable,
        executableSha256,
        executableSha256After,
        listOutput,
        testOutput,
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
    report.portableValidation = validatePortableCollectedExecution(
      context,
      report,
      compiled,
      checkout,
      output,
    );
    report.toolsYamlDisabled.validation =
      validateToolsYamlDisabledCollectedExecution(
        context,
        report,
        output,
        checkout,
      );
    report.sourceValidation = validateSourceCollectedExecution(
      context,
      report,
      checkout,
    );
    report.collection = "complete";
    report.qualification =
      "Current collection only; no native/RC qualification or exact captured compatibility claim";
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
