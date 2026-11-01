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
import {
  collectWorkspaceFeatures,
  loadOwnership,
  validateExecution,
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
  validateOwnership(context.manifest, context.metadata, context.sources);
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
    const obligation = context.manifest.obligations.find(
      (o) => o.id === unit.obligation,
    );
    assert.equal(obligation?.kind, "source-tests");
    assert.deepEqual(
      inventory,
      [...obligation.expectedTests].sort(),
      "Changed source membership",
    );
    const c = context.manifest.configurations.find(
      (v) => v.id === obligation.configuration,
    );
    assert.deepEqual(
      c.cargoTargets,
      [],
      "Cargo target in standalone source configuration",
    );
    assert.deepEqual(
      c.resolvedWorkspaceFeatures,
      [],
      "Missing standalone context evidence",
    );
    if (obligation.evidence.state !== "inventory")
      return {
        configuration: c.id,
        execution: "pending",
        laneQualified: false,
      };
    const { id: _id, lane: _lane, ...actual } = structuredClone(c);
    return validateExecution(
      context,
      c.id,
      {
        ...actual,
        checkout: expectedCheckout,
        suites: [
          {
            obligation: obligation.id,
            kind: obligation.kind,
            inventory,
            outcomes,
          },
        ],
      },
      expectedCheckout,
    );
  });
}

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

// Keep the existing exact fallback command bound to its primary executable.
async function collectFallbackIntegration(run, runtime, checkout) {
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

// Fixed Linux evidence adaptation only. The shared execution contract stays
// closed; empty compiler harnesses never become execution obligations.
function validatePortableCollectedExecution(
  context,
  report,
  compiled,
  checkout,
) {
  const configuration = context.manifest.configurations.find(
    (c) => c.id === "linux-portable-coverage",
  );
  assert(configuration, "Missing frozen portable configuration");
  assert.equal(configuration.cargoTargets.length, 20);
  assert.equal(configuration.resolvedWorkspaceFeatures?.length, 36);
  const obligations = context.manifest.obligations.filter(
    (o) => o.configuration === configuration.id,
  );
  assert.equal(obligations.length, 16, "Expected fixed nonempty suites");
  assert(obligations.every((o) => o.kind === "rust-tests" && o.cargoTarget));
  const key = (t) => targetKey(t.package, t);
  const expectedKeys = configuration.cargoTargets.map(key).sort();
  const suiteKeys = obligations.map((o) => key(o.cargoTarget));
  assert.equal(new Set(suiteKeys).size, 16, "Duplicate suite target");
  assert(suiteKeys.every((k) => expectedKeys.includes(k)));
  const selected = selectHarnesses(compiled, context.metadata);
  assert.deepEqual(
    selected.map((h) => key(h.cargoTarget)).sort(),
    expectedKeys,
  );
  assert.deepEqual(
    report.harnesses.map((h) => key(h.cargoTarget)).sort(),
    expectedKeys,
  );
  // collectWorkspaceFeatures deliberately coalesces identical contexts for its
  // other callers. This fixed evidence adapter must reject duplicate raw ones.
  const members = new Set(context.metadata.workspace_members);
  const contexts = compilerRecords(compiled).filter(
    (a) => a.reason === "compiler-artifact" && members.has(a.package_id),
  );
  const contextKeys = contexts.map(
    (a) =>
      `${a.package_id}/${a.target.kind.join("+")}/${a.target.name}/${a.profile.test ? "test" : "build"}`,
  );
  assert.equal(contextKeys.length, 36, "Missing/extra raw compiler context");
  assert.equal(new Set(contextKeys).size, 36, "Duplicate raw compiler context");
  const features = collectWorkspaceFeatures(compiled, context.metadata);
  assert.deepEqual(report.resolvedWorkspaceFeatures, features);
  const suites = [];
  for (const h of report.harnesses) {
    const compiler = selected.find(
      (s) => key(s.cargoTarget) === key(h.cargoTarget),
    );
    assert.equal(h.package, compiler.package);
    assert.deepEqual(h.cargoTarget, compiler.cargoTarget);
    assert.deepEqual(h.compiler, compiler.compiler);
    assert.equal(h.executable, compiler.executable);
    const obligation = obligations.find(
      (o) => key(o.cargoTarget) === key(h.cargoTarget),
    );
    if (!obligation) {
      assert.equal(h.classification, "compile-only-no-test-credit");
      assert.deepEqual(h.inventory, []);
      assert.deepEqual(Object.keys(h.outcomes), []);
      continue;
    }
    assert.equal(h.classification, "test-execution");
    assert.deepEqual(
      Object.keys(h.outcomes).sort(),
      [...h.inventory].sort(),
      "Incomplete raw outcomes",
    );
    assert(
      Object.values(h.outcomes).every((v) => v === "ok" || v === "ignored"),
      "Failed raw outcome",
    );
    for (const family of obligation.requiredFamilies)
      assert(
        h.inventory.some((n) => n.startsWith(family) && h.outcomes[n] === "ok"),
        "Missing successful fixed witness",
      );
    assert(h.inventory.length > 0, "Empty required suite");
    assert.deepEqual(
      [...h.inventory].sort(),
      [...obligation.expectedTests].sort(),
      "Changed fixed member inventory",
    );
    suites.push({
      obligation: obligation.id,
      kind: "rust-tests",
      inventory: h.inventory,
      outcomes: h.outcomes,
    });
  }
  const actual = {
    checkout: report.checkout,
    target: report.target,
    packages: report.packages,
    defaultFeatures: report.defaultFeatures,
    enabledFeatures: report.enabledFeatures,
    profile: report.profile,
    cargoTargets: report.harnesses.map((h) => h.cargoTarget),
    resolvedWorkspaceFeatures: features,
    suites,
  };
  assert.equal(report.checkout, checkout);
  for (const field of [
    "target",
    "packages",
    "defaultFeatures",
    "enabledFeatures",
    "profile",
    "cargoTargets",
    "resolvedWorkspaceFeatures",
  ])
    assert.deepEqual(
      actual[field],
      configuration[field],
      `Changed fixed selection: ${field}`,
    );
  const runtime = report.harnesses.find(
    (h) => h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib"),
  );
  assert.equal(runtime.outcomes[FALLBACK_INTEGRATION], "ignored");
  const fallback = report.explicitFallbackIntegration;
  assert(fallback, "Separate runtime fallback pass required");
  assert.equal(fallback.checkout, checkout);
  assert.equal(fallback.test, FALLBACK_INTEGRATION);
  assert.deepEqual({ ...fallback.outcomes }, { [FALLBACK_INTEGRATION]: "ok" });
  assert.equal(fallback.executable, runtime.executable);
  assert.equal(fallback.executableSha256, runtime.executableSha256);
  assert.deepEqual(fallback.cargoTarget, runtime.cargoTarget);
  assert.deepEqual(fallback.compilerFeatures, runtime.compiler.features);
  const supplemental = context.manifest.configurations.find(
    (c) => c.id === "linux-runtime-fallback",
  );
  assert(supplemental, "Missing separately frozen fallback obligation");
  for (const field of ["target", "defaultFeatures", "profile"])
    assert.deepEqual(
      supplemental[field],
      actual[field],
      `Changed fallback selection: ${field}`,
    );
  assert.deepEqual(supplemental.packages, actual.packages);
  assert.deepEqual(supplemental.enabledFeatures, actual.enabledFeatures);
  assert.deepEqual(supplemental.resolvedWorkspaceFeatures, features);
  assert.deepEqual(supplemental.cargoTargets, [runtime.cargoTarget]);
  const fallbackObligations = context.manifest.obligations.filter(
    (o) => o.configuration === supplemental.id,
  );
  assert.equal(fallbackObligations.length, 1);
  assert.deepEqual(fallbackObligations[0].expectedTests, [
    FALLBACK_INTEGRATION,
  ]);
  // Admission is independent per configuration. The pending primary tools
  // obligation must not suppress validation of the separately admitted fallback.
  const pending = (id) => ({
    configuration: id,
    execution: "pending",
    laneQualified: false,
  });
  const fallbackValidation = fallbackObligations.every(
    (o) => o.evidence.state === "inventory",
  )
    ? validateExecution(
        context,
        supplemental.id,
        {
          ...actual,
          cargoTargets: [runtime.cargoTarget],
          suites: [
            {
              obligation: fallbackObligations[0].id,
              kind: "rust-tests",
              inventory: [FALLBACK_INTEGRATION],
              outcomes: fallback.outcomes,
            },
          ],
        },
        checkout,
      )
    : pending(supplemental.id);
  const primaryValidation = obligations.every(
    (o) => o.evidence.state === "inventory",
  )
    ? validateExecution(context, configuration.id, actual, checkout)
    : pending(configuration.id);
  return {
    state:
      primaryValidation.execution === "valid" &&
      fallbackValidation.execution === "valid"
        ? "validated"
        : "pending",
    laneQualified: false,
    primary: primaryValidation,
    fallback: fallbackValidation,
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
    identities.length,
    9,
    "Missing/extra disabled YAML compiler context",
  );
  assert.equal(
    new Set(identities).size,
    9,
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
  const declared = context.metadata.packages
    .find((p) => p.name === "kiki-tools")
    .targets.find(
      (t) =>
        targetKey("kiki-tools", t) === targetKey("kiki-tools", compiler.target),
    );
  const obligations = context.manifest.obligations.filter(
    (o) => o.configuration === record.configuration,
  );
  assert.equal(obligations.length, 1);
  const obligation = obligations[0];
  validateOwnership(context.manifest, context.metadata, context.sources);
  if (obligation.evidence.state !== "inventory")
    return {
      configuration: record.configuration,
      execution: "pending",
      laneQualified: false,
    };
  return validateExecution(
    context,
    record.configuration,
    {
      checkout: report.checkout,
      target: record.target,
      packages: ["kiki-tools"],
      defaultFeatures: record.defaultFeatures,
      enabledFeatures: record.enabledFeatures,
      profile: "test",
      cargoTargets: [
        {
          package: "kiki-tools",
          name: declared.name,
          kind: declared.kind,
          test: declared.test,
          doctest: declared.doctest,
          requiredFeatures: declared["required-features"] || [],
        },
      ],
      resolvedWorkspaceFeatures: collectWorkspaceFeatures(
        compiled,
        context.metadata,
      ),
      suites: [{ obligation: obligation.id, kind: "rust-tests", ...results }],
    },
    checkout,
  );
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
    report.explicitFallbackIntegration = await collectFallbackIntegration(
      run,
      runtime,
      checkout,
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
      const expectedSource = context.manifest.obligations.find(
        (o) => o.id === unit.obligation,
      ).expectedTests;
      assert.deepEqual(
        sourceInventory,
        [...expectedSource].sort(),
        "Missing/extra Linux source-unit test",
      );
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
