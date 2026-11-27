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
import {
  collectWorkspaceFeatures as collectFeatures,
  loadCoverage,
} from "./ci-coverage.mjs";
import {
  FALLBACK_INTEGRATION,
  PORTABLE_PACKAGES,
  selectHarnesses,
  selectToolsYamlDisabledHarness,
  TOOLS_YAML_DISABLED_TEST,
  validateToolsYamlDisabledResults,
} from "./collect-linux-portable.mjs";
import {
  LIBTEST_LIST_ARGS,
  parseInventory,
  parseOutcomes,
} from "./libtest-results.mjs";

test("bootstrap source suite executes all current private filesystem helper tests", () => {
  const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
  const dir = mkdtempSync(join(tmpdir(), "kiki-bootstrap-"));
  const executable = join(
    dir,
    process.platform === "win32" ? "tests.exe" : "tests",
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
      { timeout: 30000 },
    );
    const inventory = parseInventory(
      execFileSync(executable, LIBTEST_LIST_ARGS, {
        encoding: "utf8",
        timeout: 10000,
      }),
    );
    assert(inventory.length > 0);
    const outcomes = parseOutcomes(
      execFileSync(executable, ["--format", "pretty"], {
        encoding: "utf8",
        timeout: 10000,
      }),
      inventory,
    );
    assert(Object.values(outcomes).every((o) => o === "ok"));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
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

const actualCoverage = loadCoverage();
const fixtureHash = (value) => createHash("sha256").update(value).digest("hex");
const listing = (names) =>
  names.map((n) => `${n}: test`).join("\n") +
  `\n${names.length} tests, 0 benchmarks\n`;
const outputFor = (outcomes) =>
  Object.entries(outcomes)
    .map(([n, o]) => `test ${n} ... ${o}`)
    .join("\n") +
  `\ntest result: ok. ${Object.values(outcomes).filter((o) => o === "ok").length} passed; 0 failed; ${Object.values(outcomes).filter((o) => o === "ignored").length} ignored; 0 measured; 0 filtered out;\n`;
function coverageFixture() {
  const context = structuredClone(actualCoverage),
    metadata = context.metadata;
  const directory = mkdtempSync(join(privateDirectory, "primary-"));
  const records = metadata.packages
    .filter((p) => PORTABLE_PACKAGES.includes(p.name))
    .flatMap((p) =>
      p.targets
        .filter(
          (t) =>
            t.test &&
            t.kind.some((k) => ["lib", "test", "bin"].includes(k)) &&
            !t["required-features"]?.length,
        )
        .map((t, index) => ({
          reason: "compiler-artifact",
          package_id: p.id,
          target: t,
          profile: { test: true, opt_level: "0" },
          features:
            p.name === "kiki-dcs"
              ? ["default", "scenario-yaml"]
              : p.name === "kiki-tools"
                ? ["scenario-yaml"]
                : [],
          executable: join(directory, `${p.name}-${index}`),
        })),
    );
  records.push({ reason: "build-finished", success: true });
  const harnesses = selectHarnesses(encode(records), metadata).map(
    (h, index) => {
      writeFileSync(h.executable, "synthetic binary bytes");
      const inventory = [
        "synthetic::current_case",
        ...(h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib")
          ? [FALLBACK_INTEGRATION]
          : []),
      ].sort();
      const outcomes = Object.fromEntries(
        inventory.map((n) => [
          n,
          n === FALLBACK_INTEGRATION ? "ignored" : "ok",
        ]),
      );
      writeFileSync(
        join(directory, `list-${index}.stdout.log`),
        listing(inventory),
      );
      writeFileSync(
        join(directory, `test-${index}.stdout.log`),
        outputFor(outcomes),
      );
      return {
        ...h,
        inventory,
        outcomes,
        executableSha256: fixtureHash(readFileSync(h.executable)),
        classification: "test-execution",
      };
    },
  );
  const runtime = harnesses.find(
    (h) => h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib"),
  );
  const fallback = {
    checkout: "a".repeat(40),
    test: FALLBACK_INTEGRATION,
    executable: runtime.executable,
    executableSha256: runtime.executableSha256,
    cargoTarget: runtime.cargoTarget,
    compilerFeatures: runtime.compiler.features,
    outcomes: { [FALLBACK_INTEGRATION]: "ok" },
  };
  writeFileSync(
    join(directory, "fallback-integration.stdout.log"),
    outputFor(fallback.outcomes),
  );
  return {
    context,
    records,
    output: directory,
    checkout: fallback.checkout,
    report: {
      checkout: fallback.checkout,
      target: "x86_64-unknown-linux-gnu",
      profile: "test",
      defaultFeatures: false,
      packages: [...PORTABLE_PACKAGES],
      enabledFeatures: ["kiki-tools/scenario-yaml"],
      harnesses,
      resolvedWorkspaceFeatures: collectFeatures(encode(records), metadata),
      explicitFallbackIntegration: fallback,
    },
  };
}
const checkCollected = (f) =>
  validatePortableCollectedExecution(
    f.context,
    f.report,
    encode(f.records),
    f.checkout,
    f.output,
  );
test("current metadata discovery accepts new members without a manifest expectation", () => {
  const f = coverageFixture();
  assert.equal(checkCollected(f).laneQualified, false);
  const h = f.report.harnesses[0];
  h.inventory.push("synthetic::new_case");
  h.inventory.sort();
  h.outcomes["synthetic::new_case"] = "ok";
  writeFileSync(join(f.output, "list-0.stdout.log"), listing(h.inventory));
  writeFileSync(join(f.output, "test-0.stdout.log"), outputFor(h.outcomes));
  assert.equal(checkCollected(f).execution, "validated");
  delete h.outcomes["synthetic::new_case"];
  assert.throws(() => checkCollected(f));
});
for (const [name, mutate] of [
  ["missing harness", (f) => f.report.harnesses.pop()],
  ["duplicate harness", (f) => f.report.harnesses.push(f.report.harnesses[0])],
  ["missing compiler target", (f) => f.records.splice(0, 1)],
  ["duplicate compiler context", (f) => f.records.splice(0, 0, f.records[0])],
  ["changed features", (f) => (f.records[0].features = ["audio-hardware"])],
  [
    "forged inventory",
    (f) => f.report.harnesses[0].inventory.push("not_discovered"),
  ],
  [
    "ignored outcome",
    (f) => {
      const h = f.report.harnesses[0];
      h.outcomes["synthetic::current_case"] = "ignored";
      writeFileSync(join(f.output, "test-0.stdout.log"), outputFor(h.outcomes));
    },
  ],
  [
    "changed binary",
    (f) => writeFileSync(f.report.harnesses[0].executable, "replaced"),
  ],
  ["missing fallback", (f) => delete f.report.explicitFallbackIntegration],
  [
    "wrong fallback binary",
    (f) => (f.report.explicitFallbackIntegration.executable += "-wrong"),
  ],
  [
    "wrong fallback bytes",
    (f) =>
      (f.report.explicitFallbackIntegration.executableSha256 = "f".repeat(64)),
  ],
  [
    "wrong fallback checkout",
    (f) => (f.report.explicitFallbackIntegration.checkout = "b".repeat(40)),
  ],
  [
    "wrong fallback features",
    (f) =>
      (f.report.explicitFallbackIntegration.compilerFeatures = [
        "audio-hardware",
      ]),
  ],
  [
    "primary fallback relabeled pass",
    (f) => {
      const h = f.report.harnesses.find(
        (h) =>
          h.package === "kiki-runtime" && h.cargoTarget.kind.includes("lib"),
      );
      h.outcomes[FALLBACK_INTEGRATION] = "ok";
    },
  ],
  ["missing raw listing", (f) => rmSync(join(f.output, "list-0.stdout.log"))],
  [
    "missing supplemental pass",
    (f) => rmSync(join(f.output, "fallback-integration.stdout.log")),
  ],
])
  test(`current collection rejects ${name}`, () => {
    const f = coverageFixture();
    mutate(f);
    assert.throws(() => checkCollected(f));
  });
test("exact fallback retains primary identity and rejects binary changes or ignored output", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-fallback-bytes-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const executable = join(directory, "runtime");
  const packageDirectory = join(directory, "crates", "kiki-runtime");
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
  const output = outputFor({ [FALLBACK_INTEGRATION]: "ok" });
  writeFileSync(executable, bytes);
  const seen = [];
  const result = await collectFallbackIntegration(
    async (...args) => {
      seen.push(args);
      return output;
    },
    runtime,
    "b".repeat(40),
    packageDirectory,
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
      packageDirectory,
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
      packageDirectory,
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
      packageDirectory,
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
      packageDirectory,
    ),
  );
});

// Synthetic in-memory acceptance exercises the real shared validator; production
// Current synthetic input exercises validators; it supplies no native qualification.
function sourceCollectionFixture() {
  const context = loadCoverage();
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
    const inventory = [`synthetic::${id}_case`];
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

test("current standalone source execution authenticates both real source units without archived names", () => {
  const f = sourceCollectionFixture();
  assert(
    validateSourceCollectedExecution(f.context, f.report, f.checkout).every(
      (r) => r.execution === "valid" && !r.laneQualified,
    ),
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
]) {
  test(`standalone source evidence rejects ${label}`, () => {
    const f = sourceCollectionFixture();
    change(f);
    assert.throws(() =>
      validateSourceCollectedExecution(f.context, f.report, f.checkout),
    );
  });
}

function yamlIntakeFixture() {
  const context = loadCoverage();
  const configuration = {
    id: "linux-tools-yaml-disabled",
    target: "x86_64-unknown-linux-gnu",
  };
  const output = mkdtempSync(join(privateDirectory, "yaml-intake-"));
  const compilerTarget = mkdtempSync(join(privateDirectory, "yaml-target-"));
  const executable = join(
    compilerTarget,
    configuration.target,
    "debug/deps/kiki_tools",
  );
  mkdirSync(dirname(executable), { recursive: true });
  writeFileSync(executable, "synthetic compiler output, never executed");
  const records = ["kiki-tools", "kiki-dcs", "kiki-core"].map((name) => {
    const pkg = context.metadata.packages.find((p) => p.name === name);
    const target = pkg.targets.find((t) => t.kind.includes("lib"));
    return {
      reason: "compiler-artifact",
      package_id: pkg.id,
      manifest_path: pkg.manifest_path,
      target: structuredClone(target),
      features: name === "kiki-dcs" ? ["default", "scenario-yaml"] : [],
      profile: { test: name === "kiki-tools", opt_level: "0" },
      executable: name === "kiki-tools" ? executable : null,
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

test("own YAML-disabled current compiler evidence is validated without inventory promotion", () => {
  const f = yamlIntakeFixture();
  assert.equal(checkYamlIntake(f).execution, "valid");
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
      const other = `${f.executable}-real`;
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
