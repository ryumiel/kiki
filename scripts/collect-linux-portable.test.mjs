import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { after, test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";
import { loadOwnership } from "./ci-coverage.mjs";
import {
  FALLBACK_INTEGRATION,
  LIBTEST_LIST_ARGS,
  PORTABLE_FEATURE_ARGS,
  PORTABLE_PACKAGES,
  parseInventory,
  parseOutcomes,
  selectHarnesses,
  selectToolsYamlDisabledHarness,
  TOOLS_YAML_DISABLED_TEST,
  validateToolsYamlDisabledResults,
} from "./collect-linux-portable.mjs";

test("production listings share one canonical libtest argument declaration", () => {
  const source = readFileSync(
    new URL("./collect-linux-portable.mjs", import.meta.url),
    "utf8",
  );
  assert.equal(
    [...source.matchAll(/["']--list["']/g)].length,
    1,
    "Every production listing must use LIBTEST_LIST_ARGS; a separate literal can silently retain an incompatible format",
  );
});

test("listing adapter consumes actual pinned source-built libtest output", () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const directory = mkdtempSync(join(tmpdir(), "kiki-libtest-list-"));
  const executable = join(
    directory,
    process.platform === "win32" ? "platform-tests.exe" : "platform-tests",
  );
  try {
    const declared = readFileSync(
      join(root, "rust-toolchain.toml"),
      "utf8",
    ).match(/^channel\s*=\s*"([0-9.]+)"/m)?.[1];
    assert(declared);
    assert(
      execFileSync("rustc", ["--version"], {
        cwd: root,
        encoding: "utf8",
      }).startsWith(`rustc ${declared} (`),
    );
    // Actual existing std-only source, compiled for this host. This checks the
    // external libtest invocation contract, not Linux behavior/qualification.
    execFileSync(
      "rustc",
      [
        "--test",
        "--edition=2021",
        join(root, "crates/kiki-desktop/src/platform.rs"),
        "-o",
        executable,
      ],
      { cwd: root, timeout: 30_000, stdio: "pipe" },
    );
    const pretty = execFileSync(executable, LIBTEST_LIST_ARGS, {
      encoding: "utf8",
      timeout: 10_000,
    });
    const names = parseInventory(pretty);
    assert(names.includes("tests::test_is_wsl_smoke"));
    assert.throws(
      () =>
        parseInventory(
          pretty.replace(/^\d+ tests?, \d+ benchmarks?\r?\n?/m, ""),
        ),
      /completion/,
    );
    assert.throws(
      () => parseInventory(pretty.replace(/^.+: test\r?\n/m, "")),
      /Truncated/,
    );
    const terse = execFileSync(executable, ["--list", "--format", "terse"], {
      encoding: "utf8",
      timeout: 10_000,
    });
    assert.throws(() => parseInventory(terse), /completion/);
    // A std-only formatter probe supplements the actual production source
    // listing above; it proves no application/native behavior.
    const panicSource = join(directory, "panic.rs");
    const panicExecutable = join(
      directory,
      process.platform === "win32" ? "panic-tests.exe" : "panic-tests",
    );
    writeFileSync(
      panicSource,
      '#[test]\n#[should_panic(expected="formatter fixture")]\nfn formatter_panic() { panic!("formatter fixture"); }\n',
      { flag: "wx" },
    );
    execFileSync(
      "rustc",
      ["--test", "--edition=2021", panicSource, "-o", panicExecutable],
      { cwd: root, timeout: 30_000, stdio: "pipe" },
    );
    const panicNames = parseInventory(
      execFileSync(panicExecutable, LIBTEST_LIST_ARGS, {
        encoding: "utf8",
        timeout: 10_000,
      }),
    );
    const panicOutput = execFileSync(panicExecutable, ["--format", "pretty"], {
      encoding: "utf8",
      timeout: 10_000,
    });
    assert.match(
      panicOutput,
      /^test formatter_panic - should panic \.\.\. ok$/m,
    );
    assert.deepEqual(
      { ...parseOutcomes(panicOutput, panicNames) },
      { formatter_panic: "ok" },
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("inventory rejects truncation, duplicates, benchmarks and mixed completion", () => {
  assert.deepEqual(
    parseInventory("b: test\na: test\n\n2 tests, 0 benchmarks\n"),
    ["a", "b"],
  );
  assert.deepEqual(parseInventory("0 tests, 0 benchmarks\n"), []);
  for (const output of [
    "a: test",
    "a: test\n2 tests, 0 benchmarks",
    "a: test\na: test\n2 tests, 0 benchmarks",
    "0 tests, 1 benchmark",
    "0 tests, 0 benchmarks\n0 tests, 0 benchmarks",
  ])
    assert.throws(() => parseInventory(output));
});

test("bootstrap source suite executes the actual private filesystem helper", () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const directory = mkdtempSync(join(tmpdir(), "kiki-bootstrap-source-"));
  const executable = join(
    directory,
    process.platform === "win32" ? "bootstrap-tests.exe" : "bootstrap-tests",
  );
  try {
    execFileSync(
      "rustc",
      [
        "--test",
        "--edition=2021",
        join(root, "scripts/bootstrap-file-tests.rs"),
        "-o",
        executable,
      ],
      { cwd: root, timeout: 30_000, stdio: "pipe" },
    );
    const manifest = JSON.parse(
      readFileSync(join(root, "scripts/ci-lanes.json"), "utf8"),
    );
    const expected = manifest.obligations.find(
      (o) => o.id === "linux-bootstrap-file",
    ).expectedTests;
    const inventory = parseInventory(
      execFileSync(executable, LIBTEST_LIST_ARGS, {
        encoding: "utf8",
        timeout: 10_000,
      }),
    );
    assert.deepEqual(
      inventory,
      expected
        .filter(
          (name) =>
            process.platform !== "win32" ||
            name !== "tests::dangling_symlink_is_error",
        )
        .sort(),
    );
    const outcomes = parseOutcomes(
      execFileSync(executable, ["--format", "pretty"], {
        encoding: "utf8",
        timeout: 10_000,
      }),
      inventory,
    );
    assert(Object.values(outcomes).every((outcome) => outcome === "ok"));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("pretty panic annotation maps the existing headless identity without weakening rejection", () => {
  const name = "tests::same_startup_inside_async_context_is_invalid";
  const summary =
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 7 filtered out; finished in 0.00s\n";
  const output = `test ${name} - should panic ... ok\n${summary}`;
  assert.deepEqual({ ...parseOutcomes(output, [name]) }, { [name]: "ok" });
  // An exact listed identity wins over display normalization.
  assert.deepEqual(
    { ...parseOutcomes(output, [`${name} - should panic`]) },
    { [`${name} - should panic`]: "ok" },
  );
  for (const bad of [
    output.replace(name, "unexpected"),
    output.replace(" - should panic", " - should panic - should panic"),
    output.replace("... ok", "... FAILED"),
    output.replace("1 passed", "2 passed"),
    output.replace(`test ${name}`, `test missing`),
    output.replace(summary, `test ${name} ... ok\n${summary}`),
  ])
    assert.throws(() => parseOutcomes(bad, [name]));
});

test("outcomes preserve ignored identities and fail missing, unknown or false completion", () => {
  const output =
    "test a ... ok\ntest b ... ignored, hardware\ntest result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
  assert.deepEqual(
    { ...parseOutcomes(output, ["b", "a"]) },
    { a: "ok", b: "ignored" },
  );
  for (const bad of [
    output.replace("test a ... ok\n", ""),
    output.replace("test a", "test unknown"),
    output.replace("1 passed", "2 passed"),
    output.replace("test a ... ok", "test a ... FAILED"),
    output + output,
  ])
    assert.throws(() => parseOutcomes(bad, ["a", "b"]));
  const special =
    "test __proto__ ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n";
  assert.equal(parseOutcomes(special, ["__proto__"]).__proto__, "ok");
});

function fixture() {
  const packages = PORTABLE_PACKAGES.map((name) => ({
    id: `path+file:///repo/crates/${name}#0.1.0`,
    name,
    targets: [
      {
        name: name.replaceAll("-", "_"),
        kind: ["lib"],
        test: true,
        doctest: true,
      },
    ],
  }));
  const metadata = { packages, workspace_members: packages.map((p) => p.id) };
  const records = packages.map((p) => ({
    reason: "compiler-artifact",
    package_id: p.id,
    target: p.targets[0],
    profile: { test: true, opt_level: "0" },
    features:
      p.name === "kiki-dcs"
        ? ["default", "scenario-yaml"]
        : p.name === "kiki-tools"
          ? ["scenario-yaml"]
          : [],
    executable: `/tmp/target/x86_64-unknown-linux-gnu/debug/deps/${p.name}-abc`,
  }));
  records.push({ reason: "build-finished", success: true });
  return { metadata, records };
}
const encode = (records) => records.map((r) => JSON.stringify(r)).join("\n");
test("exact portable features are enforced for test, dependency, example and build-script artifacts", () => {
  const { metadata, records } = fixture();
  const dcs = metadata.packages.find((p) => p.name === "kiki-dcs");
  for (const kind of ["lib", "example", "custom-build"]) {
    const artifact = {
      reason: "compiler-artifact",
      package_id: dcs.id,
      target: { name: "dependency", kind: [kind] },
      profile: { test: false, opt_level: "0" },
      features: ["default", "scenario-yaml"],
      executable: null,
    };
    const complete = [...records.slice(0, -1), artifact, records.at(-1)];
    assert.equal(
      selectHarnesses(encode(complete), metadata).length,
      PORTABLE_PACKAGES.length,
    );
    for (const features of [
      [],
      ["default"],
      ["scenario-yaml"],
      ["default", "scenario-yaml", "other"],
      ...["audio-hardware", "gamepad", "vosk-recognition"].map((feature) => [
        "default",
        "scenario-yaml",
        feature,
      ]),
    ]) {
      const changed = structuredClone(complete);
      changed.at(-2).features = features;
      assert.throws(
        () => selectHarnesses(encode(changed), metadata),
        /Unexpected selected portable features/,
      );
    }
  }
  for (const features of [
    ["default"],
    ["scenario-yaml"],
    ["audio-hardware"],
    ["gamepad"],
    ["vosk-recognition"],
  ]) {
    const changed = structuredClone(records);
    changed[0].features = features;
    assert.throws(
      () => selectHarnesses(encode(changed), metadata),
      /Unexpected selected portable features/,
    );
  }
});

test("harness selection requires every declared selected target and successful final Cargo completion", () => {
  const { metadata, records } = fixture();
  assert.equal(
    selectHarnesses(encode(records), metadata).length,
    PORTABLE_PACKAGES.length,
  );
  for (const mutate of [
    (r) => r.shift(),
    (r) => r.splice(0, 0, structuredClone(r[0])),
    (r) => {
      r[0].package_id = "foreign";
    },
    (r) => {
      r[0].target.kind = ["bin"];
    },
    (r) => {
      r[0].profile.opt_level = "3";
    },
    (r) => {
      r[0].features = ["audio-hardware"];
    },
    (r) => {
      r[0].executable = "relative";
    },
    (r) => {
      r.at(-1).success = false;
    },
    (r) => r.push({ reason: "compiler-artifact" }),
  ]) {
    const changed = structuredClone(records);
    mutate(changed);
    assert.throws(() => selectHarnesses(encode(changed), metadata));
  }
  const changed = structuredClone(metadata);
  changed.packages.pop();
  assert.throws(() => selectHarnesses(encode(records), changed));
});

function disabledFixture() {
  const { metadata } = fixture();
  const pkg = metadata.packages.find((p) => p.name === "kiki-tools");
  pkg.manifest_path = "/repo/crates/kiki-tools/Cargo.toml";
  pkg.targets[0].src_path = "/repo/crates/kiki-tools/src/lib.rs";
  const artifact = {
    reason: "compiler-artifact",
    package_id: pkg.id,
    manifest_path: pkg.manifest_path,
    target: { ...pkg.targets[0] },
    profile: { test: true, opt_level: "0" },
    features: [],
    executable:
      "/tmp/target/x86_64-unknown-linux-gnu/debug/deps/kiki_tools-abc",
  };
  return {
    metadata,
    records: [
      artifact,
      {
        ...artifact,
        profile: { test: false, opt_level: "0" },
        executable: null,
      },
      { reason: "build-finished", success: true },
    ],
  };
}

test("tools YAML is required in every primary compiler context", () => {
  const { metadata, records } = fixture();
  const tool = records.find(
    (r) =>
      r.package_id ===
      metadata.packages.find((p) => p.name === "kiki-tools").id,
  );
  for (const kind of ["lib", "example", "custom-build"]) {
    for (const features of [
      [],
      ["default"],
      ["scenario-yaml", "scenario-yaml"],
      ["scenario-yaml", "other"],
      ...["audio-hardware", "gamepad", "vosk-recognition"].map((f) => [
        "scenario-yaml",
        f,
      ]),
    ]) {
      const altered = [
        ...records.slice(0, -1),
        {
          ...tool,
          target: { name: "dependency", kind: [kind] },
          profile: { test: false, opt_level: "0" },
          features,
          executable: null,
        },
        records.at(-1),
      ];
      assert.throws(
        () => selectHarnesses(encode(altered), metadata),
        /Unexpected selected portable features/,
      );
    }
  }
});

test("disabled YAML selection requires exact empty features and actual declared library compiler context", () => {
  const { metadata, records } = disabledFixture();
  assert.equal(
    selectToolsYamlDisabledHarness(encode(records), metadata).executable,
    records[0].executable,
  );
  for (const mutate of [
    (r) => r.pop(),
    (r) => {
      r.at(-1).success = false;
    },
    (r) => r.push({ reason: "build-finished", success: true }),
    (r) => r.unshift({ ...r[0] }),
    (r) => {
      r[0].features = ["scenario-yaml"];
    },
    (r) => {
      r[1].features = ["scenario-yaml"];
    },
    (r) => {
      r[0].package_id = metadata.packages[0].id;
    },
    (r) => {
      r[0].target.kind = ["bin"];
    },
    (r) => {
      r[0].target.name = "other";
    },
    (r) => {
      r[0].target.test = false;
    },
    (r) => {
      r[0].target.doctest = false;
    },
    (r) => {
      r[0].target["required-features"] = ["other"];
    },
    (r) => {
      r[0].target.src_path = "/other/lib.rs";
    },
    (r) => {
      r[0].manifest_path = "/other/Cargo.toml";
    },
    (r) => {
      r[0].profile.opt_level = "1";
    },
    (r) => {
      r[0].profile.test = false;
    },
    (r) => {
      r[0].executable = null;
    },
    (r) => {
      r[0].executable = "relative";
    },
    (r) => {
      r[1].package_id = metadata.packages[0].id;
      r[1].features = ["audio-hardware"];
    },
  ]) {
    const changed = structuredClone(records);
    mutate(changed);
    assert.throws(() =>
      selectToolsYamlDisabledHarness(encode(changed), metadata),
    );
  }
});

test("disabled YAML proof rejects empty, ignored, failed, missing and extra outcomes", () => {
  const name = TOOLS_YAML_DISABLED_TEST;
  const listing = `${name}: test\n1 test, 0 benchmarks\n`;
  const success = `test ${name} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n`;
  assert.equal(
    validateToolsYamlDisabledResults(listing, success).outcomes[name],
    "ok",
  );
  for (const [list, out] of [
    [
      "0 tests, 0 benchmarks\n",
      "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n",
    ],
    [
      listing,
      success
        .replace("... ok", "... ignored")
        .replace("1 passed", "0 passed")
        .replace("0 ignored", "1 ignored"),
    ],
    [listing, success.replace("... ok", "... FAILED")],
    [listing, success.split("\n")[1]],
    [listing.replace(name, "other"), success],
    [listing, success.replace(name, "other")],
    [listing, `test ${name} ... ok\n${success}`],
    [listing, success.split("\n")[0]],
  ])
    assert.throws(() => validateToolsYamlDisabledResults(list, out));
});

test("portable YAML configuration and retained disabled obligation match their executable selections", () => {
  const manifest = JSON.parse(
    readFileSync(new URL("./ci-lanes.json", import.meta.url), "utf8"),
  );
  const primary = manifest.configurations.find(
    (c) => c.id === "linux-portable-coverage",
  );
  assert.deepEqual(PORTABLE_FEATURE_ARGS, [
    "--no-default-features",
    "--features",
    ...primary.enabledFeatures,
  ]);
  assert.equal(primary.defaultFeatures, false);
  assert.equal(primary.resolvedWorkspaceFeatures.length, 36);
  assert.equal(primary.cargoTargets.length, 20);
  const config = manifest.configurations.find(
    (c) => c.id === "linux-tools-yaml-disabled",
  );
  const obligation = manifest.obligations.find(
    (o) => o.configuration === config.id,
  );
  assert.equal(config.defaultFeatures, false);
  assert.deepEqual(config.enabledFeatures, []);
  assert.deepEqual(config.packages, ["kiki-tools"]);
  assert.deepEqual(config.cargoTargets, [obligation.cargoTarget]);
  assert.deepEqual(obligation.expectedTests, [TOOLS_YAML_DISABLED_TEST]);
  assert.deepEqual(obligation.requiredFamilies, [TOOLS_YAML_DISABLED_TEST]);
  assert.equal(config.resolvedWorkspaceFeatures.length, 9);
  assert.deepEqual(
    config.resolvedWorkspaceFeatures
      .filter((f) => f.features.length)
      .map((f) => ({ package: f.package, features: f.features })),
    [
      { package: "kiki-dcs", features: ["default", "scenario-yaml"] },
      { package: "kiki-dcs", features: ["default", "scenario-yaml"] },
    ],
  );
  assert.deepEqual(obligation.featureOwners, [
    "kiki-dcs/default",
    "kiki-dcs/scenario-yaml",
  ]);
  assert.equal(obligation.evidence.state, "inventory");
});

// Load the actual producer with test-only access to its private helpers. Relative
// imports still resolve to production modules; no durable export/API is added.
const privateDirectory = mkdtempSync(join(tmpdir(), "kiki-linux-private-"));
after(() => rmSync(privateDirectory, { recursive: true, force: true }));
const producerUrl = new URL("./collect-linux-portable.mjs", import.meta.url);
const privateModule = join(privateDirectory, "collector.mjs");
writeFileSync(
  privateModule,
  readFileSync(producerUrl, "utf8").replace(
    /from "(\.\/[^"]+)"/g,
    (_, specifier) =>
      `from ${JSON.stringify(new URL(specifier, producerUrl).href)}`,
  ) +
    "\nexport { validatePortableCollectedExecution, collectFallbackIntegration, validateSourceCollectedExecution, validateToolsYamlDisabledCollectedExecution };\n",
);
const {
  validatePortableCollectedExecution,
  collectFallbackIntegration,
  validateSourceCollectedExecution,
  validateToolsYamlDisabledCollectedExecution,
} = await import(pathToFileURL(privateModule).href);
const frozenManifest = JSON.parse(
  readFileSync(new URL("./ci-lanes.json", import.meta.url), "utf8"),
);
const actualOwnership = loadOwnership();
const coverageKey = (t) => `${t.package}/${t.kind.join("+")}/${t.name}`;
const fixtureHash = (value) => createHash("sha256").update(value).digest("hex");

function coverageFixture() {
  const manifest = structuredClone(frozenManifest);
  const configuration = manifest.configurations.find(
    (c) => c.id === "linux-portable-coverage",
  );
  const metadata = structuredClone(actualOwnership.metadata);
  const records = configuration.resolvedWorkspaceFeatures.map((f) => {
    const pkg = metadata.packages.find((p) => p.name === f.package);
    let declared = pkg.targets.find(
      (t) => coverageKey({ package: pkg.name, ...t }) === coverageKey(f),
    );
    if (!declared) {
      const fixedTarget = configuration.cargoTargets.find(
        (t) => coverageKey(t) === coverageKey(f),
      );
      declared = {
        name: f.name,
        kind: f.kind,
        test: fixedTarget?.test ?? false,
        doctest: fixedTarget?.doctest ?? false,
        "required-features": fixedTarget?.requiredFeatures ?? [],
      };
      pkg.targets.push(declared);
    }
    return {
      reason: "compiler-artifact",
      package_id: pkg.id,
      target: declared,
      profile: { test: f.context === "test", opt_level: "0" },
      features: f.features,
      executable:
        f.context === "test"
          ? join(privateDirectory, `${pkg.name}-${f.name}`)
          : null,
    };
  });
  records.push({ reason: "build-finished", success: true });
  const obligations = manifest.obligations.filter(
    (o) => o.configuration === configuration.id,
  );
  const harnesses = selectHarnesses(encode(records), metadata).map((h) => {
    const expected = obligations.find(
      (o) => coverageKey(o.cargoTarget) === coverageKey(h.cargoTarget),
    );
    const inventory = [...(expected?.expectedTests ?? [])];
    return {
      ...h,
      executableSha256: "a".repeat(64),
      inventory,
      outcomes: Object.fromEntries(
        inventory.map((n) => [
          n,
          n === FALLBACK_INTEGRATION ? "ignored" : "ok",
        ]),
      ),
      classification: inventory.length
        ? "test-execution"
        : "compile-only-no-test-credit",
    };
  });
  const runtime = harnesses.find(
    (h) => h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib"),
  );
  const checkout = "b".repeat(40);
  return {
    context: { manifest, metadata, sources: actualOwnership.sources },
    records,
    checkout,
    report: {
      ...Object.fromEntries(
        [
          "target",
          "packages",
          "defaultFeatures",
          "enabledFeatures",
          "profile",
          "resolvedWorkspaceFeatures",
        ].map((k) => [k, structuredClone(configuration[k])]),
      ),
      checkout,
      harnesses,
      explicitFallbackIntegration: {
        checkout,
        test: FALLBACK_INTEGRATION,
        cargoTarget: structuredClone(runtime.cargoTarget),
        executable: runtime.executable,
        executableSha256: runtime.executableSha256,
        compilerFeatures: [...runtime.compiler.features],
        // Exercise the actual parser shape retained by the live producer.
        outcomes: parseOutcomes(
          `test ${FALLBACK_INTEGRATION} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 420 filtered out; finished in 2.13s\n`,
          [FALLBACK_INTEGRATION],
        ),
      },
    },
  };
}
function checkCollected(f) {
  return validatePortableCollectedExecution(
    f.context,
    f.report,
    encode(f.records),
    f.checkout,
  );
}

test("fallback producer adapter accepts parser null-prototype own outcomes", () => {
  const f = coverageFixture();
  assert.equal(
    Object.getPrototypeOf(f.report.explicitFallbackIntegration.outcomes),
    null,
  );
  const result = checkCollected(f);
  assert.equal(result.fallback.execution, "valid");
  assert.equal(result.primary.execution, "pending");
  assert.equal(result.laneQualified, false);
});

for (const [name, inventory, stdout] of [
  [
    "missing",
    [],
    "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 421 filtered out; finished in 0.01s\n",
  ],
  [
    "extra",
    [FALLBACK_INTEGRATION, "unrelated"],
    `test ${FALLBACK_INTEGRATION} ... ok\ntest unrelated ... ok\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 419 filtered out; finished in 0.01s\n`,
  ],
  [
    "ignored",
    [FALLBACK_INTEGRATION],
    `test ${FALLBACK_INTEGRATION} ... ignored\ntest result: ok. 0 passed; 0 failed; 1 ignored; 0 measured; 420 filtered out; finished in 0.01s\n`,
  ],
  [
    "failed",
    [FALLBACK_INTEGRATION],
    `test ${FALLBACK_INTEGRATION} ... FAILED\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 420 filtered out; finished in 0.01s\n`,
  ],
]) {
  test(`fallback producer rejects ${name} parsed outcome content`, () => {
    const f = coverageFixture();
    assert.throws(() => {
      f.report.explicitFallbackIntegration.outcomes = parseOutcomes(
        stdout,
        inventory,
      );
      checkCollected(f);
    });
  });
}

test("fixed production adapter checks16/20/36/4 and keeps pending evidence unqualified", () => {
  const f = coverageFixture();
  assert.equal(f.report.harnesses.length, 20);
  assert.equal(f.records.length - 1, 36);
  assert.equal(f.report.harnesses.filter((h) => h.inventory.length).length, 16);
  assert.equal(f.report.harnesses.filter((h) => !h.inventory.length).length, 4);
  const result = checkCollected(f);
  assert.equal(result.state, "pending");
  assert.equal(result.laneQualified, false);
  assert.deepEqual(result.primary, {
    configuration: "linux-portable-coverage",
    execution: "pending",
    laneQualified: false,
  });
  assert.deepEqual(result.fallback, {
    configuration: "linux-runtime-fallback",
    execution: "valid",
    laneQualified: false,
  });
  // Accepted non-tools inventories cannot turn a 15-suite subset into primary
  // coverage, or remove the separately required ignored runtime invocation.
  const missingTools = coverageFixture();
  missingTools.report.harnesses = missingTools.report.harnesses.filter(
    (h) => !(h.package === "kiki-tools" && h.cargoTarget.kind.includes("lib")),
  );
  assert.throws(() => checkCollected(missingTools));
  const missingFallback = coverageFixture();
  delete missingFallback.report.explicitFallbackIntegration;
  assert.throws(() => checkCollected(missingFallback));
});

for (const [name, change] of [
  ["missing target", (f) => f.report.harnesses.pop()],
  ["extra target", (f) => f.report.harnesses.push(f.report.harnesses[0])],
  [
    "duplicate target",
    (f) => {
      f.report.harnesses[0] = f.report.harnesses[1];
    },
  ],
  ["missing compiler context", (f) => f.records.splice(0, 1)],
  ["extra compiler context", (f) => f.records.splice(0, 0, f.records[0])],
  [
    "duplicate compiler context",
    (f) => {
      f.records[0] = f.records[1];
    },
  ],
  [
    "changed resolved feature",
    (f) => {
      f.records[0].features = ["audio-hardware"];
    },
  ],
  [
    "empty required suite",
    (f) => {
      const h = f.report.harnesses.find((h) => h.inventory.length);
      h.inventory = [];
      h.outcomes = {};
    },
  ],
  [
    "lost fixed member",
    (f) => {
      const h = f.report.harnesses.find((h) => h.inventory.length);
      delete h.outcomes[h.inventory.pop()];
    },
  ],
  [
    "missing outcome",
    (f) => {
      const h = f.report.harnesses.find((h) => h.inventory.length);
      delete h.outcomes[h.inventory[0]];
    },
  ],
  [
    "failed outcome",
    (f) => {
      const h = f.report.harnesses.find((h) => h.inventory.length);
      h.outcomes[h.inventory[0]] = "FAILED";
    },
  ],
  [
    "ignored required witness",
    (f) => {
      const h = f.report.harnesses.find((h) => h.inventory.length);
      for (const n of h.inventory) h.outcomes[n] = "ignored";
    },
  ],
  [
    "compile-only becomes nonempty",
    (f) => {
      const h = f.report.harnesses.find((h) => !h.inventory.length);
      h.inventory = ["new-test"];
      h.outcomes = { "new-test": "ok" };
    },
  ],
  [
    "compile-only gets execution credit",
    (f) => {
      f.report.harnesses.find((h) => !h.inventory.length).classification =
        "test-execution";
    },
  ],
  [
    "missing separate fallback",
    (f) => {
      delete f.report.explicitFallbackIntegration;
    },
  ],
  [
    "wrong fallback binary",
    (f) => {
      f.report.explicitFallbackIntegration.executable += "-other";
    },
  ],
  [
    "wrong fallback digest",
    (f) => {
      f.report.explicitFallbackIntegration.executableSha256 = "c".repeat(64);
    },
  ],
  [
    "wrong fallback checkout",
    (f) => {
      f.report.explicitFallbackIntegration.checkout = "c".repeat(40);
    },
  ],
  [
    "wrong fallback features",
    (f) => {
      f.report.explicitFallbackIntegration.compilerFeatures = [
        "audio-hardware",
      ];
    },
  ],
  [
    "primary fallback relabeled passed",
    (f) => {
      const h = f.report.harnesses.find(
        (h) =>
          h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib"),
      );
      h.outcomes[FALLBACK_INTEGRATION] = "ok";
    },
  ],
  [
    "ignored supplemental fallback",
    (f) => {
      f.report.explicitFallbackIntegration.outcomes[FALLBACK_INTEGRATION] =
        "ignored";
    },
  ],
  [
    "extra supplemental outcome",
    (f) => {
      f.report.explicitFallbackIntegration.outcomes.extra = "ok";
    },
  ],
  [
    "narrowed supplemental contexts",
    (f) => {
      f.context.manifest.configurations
        .find((c) => c.id === "linux-runtime-fallback")
        .resolvedWorkspaceFeatures.pop();
    },
  ],
  [
    "changed supplemental defaults",
    (f) => {
      f.context.manifest.configurations.find(
        (c) => c.id === "linux-runtime-fallback",
      ).defaultFeatures = true;
    },
  ],
  [
    "missing supplemental obligation",
    (f) => {
      f.context.manifest.obligations = f.context.manifest.obligations.filter(
        (o) => o.configuration !== "linux-runtime-fallback",
      );
    },
  ],
]) {
  test(`fixed production adapter rejects ${name} even with pending ownership`, () => {
    const f = coverageFixture();
    change(f);
    assert.throws(() => checkCollected(f));
  });
}

test("exact fallback retains primary identity and rejects binary changes or ignored output", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-fallback-bytes-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const executable = join(directory, "runtime");
  const bytes = "owned fixture bytes; never executed";
  const runtime = {
    executable,
    executableSha256: fixtureHash(bytes),
    cargoTarget: {
      package: "kiki-runtime",
      kind: ["lib"],
      name: "kiki_runtime",
    },
    compiler: { features: [] },
  };
  const output = `test ${FALLBACK_INTEGRATION} ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 420 filtered out; finished in 0.01s\n`;
  writeFileSync(executable, bytes);
  const seen = [];
  const result = await collectFallbackIntegration(
    async (...args) => {
      seen.push(args);
      return output;
    },
    runtime,
    "b".repeat(40),
  );
  assert.equal(result.executableSha256, runtime.executableSha256);
  assert.equal(result.checkout, "b".repeat(40));
  assert.deepEqual(result.compilerFeatures, []);
  assert.deepEqual(seen, [
    [
      "fallback-integration",
      executable,
      [FALLBACK_INTEGRATION, "--ignored", "--exact", "--format", "pretty"],
      90_000,
    ],
  ]);
  writeFileSync(executable, "changed before run");
  await assert.rejects(
    collectFallbackIntegration(
      async () => {
        assert.fail("must not run changed binary");
      },
      runtime,
      "b".repeat(40),
    ),
    /before fallback/,
  );
  writeFileSync(executable, bytes);
  await assert.rejects(
    collectFallbackIntegration(
      async () => {
        writeFileSync(executable, "changed while running");
        return output;
      },
      runtime,
      "b".repeat(40),
    ),
    /during fallback/,
  );
  writeFileSync(executable, bytes);
  await assert.rejects(
    collectFallbackIntegration(
      async () =>
        output
          .replace("... ok", "... ignored")
          .replace(
            "1 passed; 0 failed; 0 ignored",
            "0 passed; 0 failed; 1 ignored",
          ),
      runtime,
      "b".repeat(40),
    ),
  );
});

// Synthetic in-memory acceptance exercises the real shared validator; production
// acceptance of tools is fixture-only; production tools/captured remain pending.
function inventoryCoverageFixture() {
  const f = coverageFixture();
  // Fixture-only tools admission lets the full primary API be exercised; it
  // does not change pending ownership or captured compatibility on disk.
  for (const o of f.context.manifest.obligations.filter((o) =>
    ["linux-portable-coverage", "linux-runtime-fallback"].includes(
      o.configuration,
    ),
  )) {
    o.evidence = {
      state: "inventory",
      url: "https://github.com/ryumiel/kiki/actions/runs/1",
      sourceHead: "c".repeat(40),
      checkout: f.checkout,
      reportSha256: "d".repeat(64),
      selectionSha256: fixtureHash(
        JSON.stringify({
          expectedTests: o.expectedTests,
          requiredFamilies: o.requiredFamilies,
        }),
      ),
    };
  }
  return f;
}

test("private projection reaches unchanged execution API only with both inventory configurations", () => {
  const f = inventoryCoverageFixture();
  const result = checkCollected(f);
  assert.equal(result.state, "validated");
  assert.equal(result.laneQualified, false);
  assert.equal(result.primary.execution, "valid");
  assert.equal(result.fallback.execution, "valid");
  const missingExclusion = inventoryCoverageFixture();
  missingExclusion.context.manifest.exclusions =
    missingExclusion.context.manifest.exclusions.filter(
      (e) => e.test !== FALLBACK_INTEGRATION,
    );
  assert.throws(
    () => checkCollected(missingExclusion),
    /Test did not execute as expected/,
  );
  const supplementalPending = inventoryCoverageFixture();
  supplementalPending.context.manifest.obligations.find(
    (o) => o.configuration === "linux-runtime-fallback",
  ).evidence = { state: "pending", reason: "No fixture acceptance" };
  const pending = checkCollected(supplementalPending);
  assert.equal(pending.state, "pending");
  assert.equal(pending.primary.execution, "valid");
  assert.equal(pending.fallback.execution, "pending");
  assert.equal(pending.laneQualified, false);
});

function sourceCollectionFixture() {
  const context = loadOwnership();
  const workspace = context.metadata.workspace_root;
  const compilerTarget = mkdtempSync(join(privateDirectory, "source-proof-"));
  const checkout = execFileSync("git", ["rev-parse", "HEAD"], {
    cwd: workspace,
    encoding: "utf8",
  }).trim();
  const release = readFileSync(
    join(workspace, "rust-toolchain.toml"),
    "utf8",
  ).match(/^channel\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"/m)[1];
  // Explicitly synthetic producer records test validation on any host. These
  // are never imported as Linux execution or accepted inventory evidence.
  const report = {
    checkout,
    target: "x86_64-unknown-linux-gnu",
    profile: "test",
    runner: { platform: "linux", architecture: "x64" },
    compilerTarget,
    compilerTargetInitiallyEmpty: true,
    compilerWrapper: null,
    rustc: `rustc ${release} (fixture)\nhost: x86_64-unknown-linux-gnu\nrelease: ${release}\n`,
    steps: [
      {
        name: "rustc",
        command: ["rustc", "--version", "--verbose"],
        success: true,
      },
    ],
  };
  for (const [name, source, harness, id, key] of [
    [
      "platform",
      "crates/kiki-desktop/src/platform.rs",
      "crates/kiki-desktop/src/platform.rs",
      "linux-source-platform",
      "sourcePlatform",
    ],
    [
      "bootstrap-file",
      "crates/kiki-desktop/src/bootstrap_file.rs",
      "scripts/bootstrap-file-tests.rs",
      "linux-bootstrap-file",
      "bootstrapFile",
    ],
  ]) {
    const executable = join(compilerTarget, `kiki-linux-${name}`);
    writeFileSync(executable, `synthetic ${name} executable bytes`);
    const inventory = [
      ...context.manifest.obligations.find((o) => o.id === id).expectedTests,
    ].sort();
    report[key] = {
      source,
      harness,
      sourceSha256: fixtureHash(readFileSync(join(workspace, source))),
      harnessSha256: fixtureHash(readFileSync(join(workspace, harness))),
      executable,
      executableSha256: fixtureHash(readFileSync(executable)),
      executableSha256After: fixtureHash(readFileSync(executable)),
      inventory,
      outcomes: Object.fromEntries(inventory.map((n) => [n, "ok"])),
      listOutput:
        inventory.map((n) => `${n}: test\n`).join("") +
        `\n${inventory.length} tests, 0 benchmarks\n`,
      testOutput:
        inventory.map((n) => `test ${n} ... ok\n`).join("") +
        `test result: ok. ${inventory.length} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n`,
    };
    report.steps.push(
      {
        name: `${name}-build`,
        command: [
          "rustc",
          "--test",
          "--edition=2021",
          "--target",
          report.target,
          join(workspace, harness),
          "-o",
          executable,
        ],
        success: true,
      },
      {
        name: `${name}-list`,
        command: [executable, ...LIBTEST_LIST_ARGS],
        success: true,
      },
      {
        name: `${name}-tests`,
        command: [executable, "--format", "pretty"],
        success: true,
      },
    );
  }
  return { context, report, checkout };
}

test("standalone producer authentication preserves pending seven/five source assertion limits", () => {
  const f = sourceCollectionFixture();
  for (const o of f.context.manifest.obligations.filter((o) =>
    ["linux-source-platform", "linux-bootstrap-file"].includes(o.id),
  ))
    o.evidence = { state: "pending", reason: "Synthetic pending admission" };
  assert.deepEqual(
    validateSourceCollectedExecution(f.context, f.report, f.checkout),
    [
      {
        configuration: "linux-source-platform",
        execution: "pending",
        laneQualified: false,
      },
      {
        configuration: "linux-bootstrap-file",
        execution: "pending",
        laneQualified: false,
      },
    ],
  );
});

for (const [label, change] of [
  [
    "checkout",
    (f) => {
      f.report.checkout = "0".repeat(40);
    },
  ],
  [
    "compiler host",
    (f) => {
      f.report.rustc = f.report.rustc.replace(
        "host: x86_64-unknown-linux-gnu",
        "host: aarch64-apple-darwin",
      );
    },
  ],
  [
    "compiler release",
    (f) => {
      f.report.rustc = f.report.rustc.replace(/release: .+/, "release: 0.0.0");
    },
  ],
  [
    "missing compiler proof",
    (f) => {
      f.report.steps.shift();
    },
  ],
  [
    "failed compiler invocation",
    (f) => {
      f.report.steps[1].success = false;
    },
  ],
  [
    "changed rustc arguments",
    (f) => {
      f.report.steps[1].command.push("--cfg", "forged");
    },
  ],
  [
    "missing source suite",
    (f) => {
      delete f.report.bootstrapFile;
    },
  ],
  [
    "source digest",
    (f) => {
      f.report.sourcePlatform.sourceSha256 = "0".repeat(64);
    },
  ],
  [
    "harness identity",
    (f) => {
      f.report.bootstrapFile.harness = "other.rs";
    },
  ],
  [
    "binary before/after",
    (f) => {
      f.report.sourcePlatform.executableSha256After = "0".repeat(64);
    },
  ],
  [
    "changed executable bytes",
    (f) => {
      writeFileSync(f.report.sourcePlatform.executable, "changed");
    },
  ],
  [
    "missing raw listing",
    (f) => {
      f.report.sourcePlatform.listOutput = "";
    },
  ],
  [
    "forged inventory",
    (f) => {
      f.report.sourcePlatform.inventory.pop();
    },
  ],
  [
    "forged outcomes",
    (f) => {
      f.report.bootstrapFile.outcomes[f.report.bootstrapFile.inventory[0]] =
        "ignored";
    },
  ],
  [
    "failed raw outcomes",
    (f) => {
      f.report.bootstrapFile.testOutput =
        f.report.bootstrapFile.testOutput.replace(" ... ok", " ... FAILED");
    },
  ],
  [
    "missing real workspace metadata",
    (f) => {
      f.context.metadata.workspace_members = [];
    },
  ],
]) {
  test(`standalone source evidence rejects ${label}`, () => {
    const f = sourceCollectionFixture();
    change(f);
    assert.throws(() =>
      validateSourceCollectedExecution(f.context, f.report, f.checkout),
    );
  });
}

test("reviewed standalone source inventory uses the unchanged execution API after producer authentication", () => {
  const f = sourceCollectionFixture();
  const result = validateSourceCollectedExecution(
    f.context,
    f.report,
    f.checkout,
  );
  assert.equal(result.length, 2);
  assert(
    result.every((v) => v.execution === "valid" && v.laneQualified === false),
  );
});

function yamlIntakeFixture() {
  const context = loadOwnership();
  const configuration = context.manifest.configurations.find(
    (c) => c.id === "linux-tools-yaml-disabled",
  );
  const output = mkdtempSync(join(privateDirectory, "yaml-intake-"));
  const compilerTarget = mkdtempSync(join(privateDirectory, "yaml-target-"));
  const executable = join(
    compilerTarget,
    configuration.target,
    "debug/deps/kiki_tools",
  );
  mkdirSync(dirname(executable), { recursive: true });
  writeFileSync(executable, "synthetic compiler output, never executed");
  const records = configuration.resolvedWorkspaceFeatures.map((f) => {
    const pkg = context.metadata.packages.find((p) => p.name === f.package);
    const target = pkg.targets.find(
      (t) => coverageKey({ package: pkg.name, ...t }) === coverageKey(f),
    );
    return {
      reason: "compiler-artifact",
      package_id: pkg.id,
      manifest_path: pkg.manifest_path,
      target: structuredClone(target),
      features: [...f.features],
      profile: { test: f.context === "test", opt_level: "0" },
      executable: f.context === "test" ? executable : null,
    };
  });
  records.push({ reason: "build-finished", success: true });
  const compiler = records.find((r) => r.profile?.test);
  const listing = `${TOOLS_YAML_DISABLED_TEST}: test\n1 test, 0 benchmarks\n`;
  const stdout = `test ${TOOLS_YAML_DISABLED_TEST} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n`;
  const raw = (name, value) =>
    writeFileSync(
      join(output, `tools-yaml-disabled-${name}.stdout.log`),
      value,
    );
  raw("build", encode(records));
  raw("list", listing);
  raw("test", stdout);
  const report = {
    checkout: "b".repeat(40),
    target: configuration.target,
    profile: "test",
    runner: { platform: "linux", architecture: "x64" },
    compilerWrapper: null,
    toolsYamlDisabled: {
      configuration: configuration.id,
      target: configuration.target,
      defaultFeatures: false,
      enabledFeatures: [],
      compilerTarget,
      compilerTargetInitiallyEmpty: true,
      compiler: structuredClone(compiler),
      executableSha256: fixtureHash(readFileSync(executable)),
      inventory: [TOOLS_YAML_DISABLED_TEST],
      outcomes: { [TOOLS_YAML_DISABLED_TEST]: "ok" },
    },
    steps: [
      {
        name: "tools-yaml-disabled-build",
        success: true,
        command: [
          "cargo",
          "test",
          "--locked",
          "--target",
          configuration.target,
          "--target-dir",
          compilerTarget,
          "-p",
          "kiki-tools",
          "--lib",
          "--no-default-features",
          "--no-run",
          "--message-format=json",
        ],
      },
      {
        name: "tools-yaml-disabled-list",
        success: true,
        command: [
          executable,
          TOOLS_YAML_DISABLED_TEST,
          "--exact",
          ...LIBTEST_LIST_ARGS,
        ],
      },
      {
        name: "tools-yaml-disabled-test",
        success: true,
        command: [
          executable,
          TOOLS_YAML_DISABLED_TEST,
          "--exact",
          "--format",
          "pretty",
        ],
      },
    ],
  };
  return {
    context,
    report,
    output,
    checkout: report.checkout,
    records,
    executable,
    listing,
    stdout,
    raw,
  };
}
const checkYamlIntake = (f) =>
  validateToolsYamlDisabledCollectedExecution(
    f.context,
    f.report,
    f.output,
    f.checkout,
  );

test("own YAML-disabled compiler evidence validates independently while primary tools remains pending", () => {
  const f = yamlIntakeFixture();
  assert.equal(
    f.context.manifest.obligations.find(
      (o) => o.id === "linux-tools-lib-kiki-tools",
    ).evidence.state,
    "pending",
  );
  assert.deepEqual(checkYamlIntake(f), {
    configuration: "linux-tools-yaml-disabled",
    execution: "valid",
    laneQualified: false,
  });
  f.context.manifest.obligations.find(
    (o) => o.id === "linux-tools-yaml-disabled",
  ).evidence = {
    state: "pending",
    reason: "Synthetic admission not yet accepted",
  };
  assert.deepEqual(checkYamlIntake(f), {
    configuration: "linux-tools-yaml-disabled",
    execution: "pending",
    laneQualified: false,
  });
  f.raw("test", f.stdout.replace("... ok", "... FAILED"));
  assert.throws(() => checkYamlIntake(f));
});

for (const [name, change] of [
  [
    "stale checkout",
    (f) => {
      f.report.checkout = "c".repeat(40);
    },
  ],
  [
    "wrong platform",
    (f) => {
      f.report.runner.platform = "darwin";
    },
  ],
  [
    "compiler wrapper",
    (f) => {
      f.report.compilerWrapper = "wrapper";
    },
  ],
  [
    "nonfresh target",
    (f) => {
      f.report.toolsYamlDisabled.compilerTargetInitiallyEmpty = false;
    },
  ],
  [
    "missing context",
    (f) => {
      f.records.splice(0, 1);
      f.raw("build", encode(f.records));
    },
  ],
  [
    "extra context",
    (f) => {
      f.records.splice(0, 0, f.records[0]);
      f.raw("build", encode(f.records));
    },
  ],
  [
    "duplicate raw context",
    (f) => {
      f.records[0] = structuredClone(f.records[1]);
      f.raw("build", encode(f.records));
    },
  ],
  [
    "primary build substituted",
    (f) => {
      f.raw("build", encode(coverageFixture().records));
    },
  ],
  [
    "incomplete build",
    (f) => {
      f.records.pop();
      f.raw("build", encode(f.records));
    },
  ],
  [
    "changed DCS contexts",
    (f) => {
      f.records.find((r) => r.features?.includes("scenario-yaml")).features =
        [];
      f.raw("build", encode(f.records));
    },
  ],
  [
    "nonempty tools features",
    (f) => {
      f.records.find((r) => r.profile?.test).features = ["scenario-yaml"];
      f.raw("build", encode(f.records));
    },
  ],
  [
    "changed hardware feature",
    (f) => {
      f.records[0].features = ["audio-hardware"];
      f.raw("build", encode(f.records));
    },
  ],
  [
    "changed declared source",
    (f) => {
      f.records.find((r) => r.profile?.test).target.src_path += "-other";
      f.raw("build", encode(f.records));
    },
  ],
  [
    "changed compiler receipt",
    (f) => {
      f.report.toolsYamlDisabled.compiler.executable += "-other";
    },
  ],
  [
    "binary changed after tests",
    (f) => {
      writeFileSync(f.executable, "changed");
    },
  ],
  [
    "nonregular executable",
    (f) => {
      rmSync(f.executable);
      mkdirSync(f.executable);
    },
  ],
  [
    "symlink executable",
    (f) => {
      const other = f.executable + "-real";
      writeFileSync(other, readFileSync(f.executable));
      rmSync(f.executable);
      symlinkSync(other, f.executable);
    },
  ],
  [
    "wrong owned target",
    (f) => {
      f.report.toolsYamlDisabled.compilerTarget = f.output;
    },
  ],
  [
    "wrong command selection",
    (f) => {
      f.report.steps[0].command.push("--features", "scenario-yaml");
    },
  ],
  [
    "wrong command order",
    (f) => {
      f.report.steps.reverse();
    },
  ],
  [
    "failed command",
    (f) => {
      f.report.steps[1].success = false;
    },
  ],
  [
    "missing command",
    (f) => {
      f.report.steps.pop();
    },
  ],
  [
    "duplicate command",
    (f) => {
      f.report.steps.push(f.report.steps[0]);
    },
  ],
  [
    "missing raw log",
    (f) => {
      rmSync(join(f.output, "tools-yaml-disabled-list.stdout.log"));
    },
  ],
  [
    "empty singleton",
    (f) => {
      f.raw("list", "0 tests, 0 benchmarks\n");
    },
  ],
  [
    "ignored singleton",
    (f) => {
      f.raw(
        "test",
        f.stdout
          .replace("... ok", "... ignored")
          .replace(
            "1 passed; 0 failed; 0 ignored",
            "0 passed; 0 failed; 1 ignored",
          ),
      );
    },
  ],
  [
    "failed singleton",
    (f) => {
      f.raw("test", f.stdout.replace("... ok", "... FAILED"));
    },
  ],
  [
    "forged inventory",
    (f) => {
      f.report.toolsYamlDisabled.inventory = ["other"];
    },
  ],
  [
    "forged outcome",
    (f) => {
      f.report.toolsYamlDisabled.outcomes[TOOLS_YAML_DISABLED_TEST] = "ignored";
    },
  ],
]) {
  test(`YAML-disabled intake rejects ${name}`, (t) => {
    const f = yamlIntakeFixture();
    try {
      change(f);
    } catch (error) {
      if (
        name === "symlink executable" &&
        process.platform === "win32" &&
        error.code === "EPERM"
      ) {
        t.skip("Windows host does not permit creating a file symlink");
        return;
      }
      throw error;
    }
    assert.throws(() => checkYamlIntake(f));
  });
}
