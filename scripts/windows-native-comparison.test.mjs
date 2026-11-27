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
import { dirname, join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { LIBTEST_LIST_ARGS, parseInventory } from "./libtest-results.mjs";
import {
  compareSelections,
  compilerRecords,
  completeOutcomes,
  docInventory,
  docOutcomes,
  recordCommand,
  selectHarnesses,
  selectProduct,
  validateFeatures,
  validateWitnesses,
} from "./windows-native-comparison.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const summary = (passed, ignored = 0, filtered = 0) =>
  `test result: ok. ${passed} passed; 0 failed; ${ignored} ignored; 0 measured; ${filtered} filtered out; finished in 0.00s\n`;
const target = { name: "native", kind: ["lib"], test: true, doctest: true };
const metadata = {
  workspace_members: ["native"],
  packages: [
    {
      id: "native",
      name: "native",
      manifest_path: join(root, "native/Cargo.toml"),
      targets: [target],
    },
  ],
};
const artifact = {
  reason: "compiler-artifact",
  package_id: "native",
  target,
  profile: { test: true },
  features: ["default"],
  executable: "native.exe",
};
const messages = (records) =>
  [...records, { reason: "build-finished", success: true }]
    .map((r) => JSON.stringify(r))
    .join("\n");

test("pinned libtest and rustdoc listings and results match Kiki's parsers", () => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-windows-formatter-"));
  try {
    const version = readFileSync(
      join(root, "rust-toolchain.toml"),
      "utf8",
    ).match(/^channel\s*=\s*"([0-9.]+)"/m)?.[1];
    assert(version);
    assert(
      execFileSync("rustc", ["--version"], {
        cwd: root,
        encoding: "utf8",
      }).startsWith(`rustc ${version} (`),
    );
    const source = join(directory, "probe.rs"),
      binary = join(
        directory,
        process.platform === "win32" ? "probe.exe" : "probe",
      );
    writeFileSync(
      source,
      `/// \`\`\`\n/// assert_eq!(2+2,4);\n/// \`\`\`\npub fn good() {}\n/// \`\`\`compile_fail\n/// let x: u8 = "bad";\n/// \`\`\`\npub fn fail() {}\n#[test]\n#[should_panic(expected="probe")]\nfn panics() { panic!("probe"); }\n#[test]\n#[ignore="fixture-only"]\nfn ignored() {}\n`,
    );
    execFileSync("rustc", ["--test", "--edition=2021", source, "-o", binary], {
      cwd: root,
      timeout: 30_000,
    });
    const list = execFileSync(binary, LIBTEST_LIST_ARGS, {
      encoding: "utf8",
      timeout: 10_000,
    });
    const inventory = parseInventory(list);
    assert.deepEqual(inventory, ["ignored", "panics"]);
    const output = execFileSync(binary, ["--format", "pretty"], {
      encoding: "utf8",
      timeout: 10_000,
    });
    assert.deepEqual(
      { ...completeOutcomes(output, inventory) },
      { panics: "ok", ignored: "ignored" },
    );
    assert.deepEqual(
      { ...completeOutcomes(output.replace(/\r?\n/g, "\r\n"), inventory) },
      { panics: "ok", ignored: "ignored" },
    );
    assert.match(output, /^test panics - should panic \.\.\. ok\r?$/m);
    for (const edition of ["2021", "2024"]) {
      const argv = ["--test", `--edition=${edition}`, source, "--test-args"];
      const docList = execFileSync(
        "rustdoc",
        [...argv, LIBTEST_LIST_ARGS.join(" ")],
        { cwd: root, encoding: "utf8", timeout: 30_000 },
      );
      const docNames = docInventory(docList);
      const docResult = execFileSync("rustdoc", [...argv, "--format pretty"], {
        cwd: root,
        encoding: "utf8",
        timeout: 30_000,
      });
      const outcomes = docOutcomes(docResult, docNames);
      assert.equal(docNames.inventory.length, 2);
      assert(
        docNames.inventory.some((name) => / - good \(line \d+\)$/.test(name)),
      );
      assert(
        docNames.inventory.some((name) => / - fail \(line \d+\)$/.test(name)),
      );
      assert.deepEqual(Object.values(outcomes), ["ok", "ok"]);
      assert.match(
        docResult,
        /^test .+ - fail \(line \d+\) - compile fail \.\.\. ok\r?$/m,
      );
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("doctest evidence rejects missing listing and execution entries and unexpected trailers", () => {
  const good = "probe.rs - good (line 1)";
  const fail = "probe.rs - fail (line 5)";
  const listing = `${good}: test\n${fail}: test\n\n2 tests, 0 benchmarks\n`;
  const inventory = docInventory(listing);
  const output = `test ${good} ... ok\ntest ${fail} - compile fail ... ok\n${summary(2)}`;
  assert.deepEqual(
    { ...docOutcomes(output, inventory) },
    { [good]: "ok", [fail]: "ok" },
  );
  for (const invalid of [
    listing.replace(`${good}: test\n`, ""),
    `${listing}missing: test\n`,
  ])
    assert.throws(() => docInventory(invalid));
  for (const invalid of [
    output.replace(`test ${good} ... ok\n`, ""),
    `${output}test missing ... ok\n`,
  ])
    assert.throws(() => docOutcomes(invalid, inventory));
});

test("outcomes reject filtered, truncated, duplicate, unknown and failed results", () => {
  const good = `test required ... ok\n${summary(1)}`;
  assert.equal(completeOutcomes(good, ["required"]).required, "ok");
  for (const bad of [
    good.replace(summary(1), ""),
    good + summary(1),
    good.replace("... ok", "... FAILED"),
    good.replace("required", "unknown"),
    good.replace("0 filtered", "1 filtered"),
    `test required ... ok\n${good}`,
    good.replace("1 passed", "2 passed"),
  ])
    assert.throws(() => completeOutcomes(bad, ["required"]));
  assert.throws(() =>
    completeOutcomes(
      `test required - compile fail - compile fail ... ok\n${summary(1)}`,
      ["required"],
      true,
    ),
  );
});

test("compiler inventories reject missing, duplicate and unexpected targets and feature gaps", () => {
  assert.equal(
    selectHarnesses(messages([artifact]), metadata, ["native"])[0].cwd,
    dirname(metadata.packages[0].manifest_path),
  );
  for (const rows of [
    [],
    [artifact, artifact],
    [{ ...artifact, executable: null }],
    [{ ...artifact, target: { ...target, name: "unknown" } }],
  ])
    assert.throws(() => selectHarnesses(messages(rows), metadata, ["native"]));
  assert.throws(() =>
    compilerRecords(`${messages([artifact])}\n${JSON.stringify(artifact)}`),
  );
  assert.throws(() =>
    compilerRecords(
      messages([artifact]).replace('"success":true', '"success":false'),
    ),
  );
  assert.throws(() =>
    validateFeatures(messages([artifact]), metadata, { native: [] }),
  );
  assert.throws(() =>
    validateFeatures(messages([artifact]), metadata, {
      native: ["default"],
      missing: [],
    }),
  );
  assert.equal(
    validateFeatures(messages([artifact]), metadata, { native: ["default"] })
      .length,
    1,
  );
  const multi = { ...target, kind: ["staticlib", "cdylib", "rlib"] };
  const m = structuredClone(metadata);
  m.packages[0].targets = [multi];
  assert.equal(
    selectHarnesses(messages([{ ...artifact, target: multi }]), m, ["native"])
      .length,
    1,
  );
});

test("native witnesses reject no-op platforms, empty selections and ignored execution", () => {
  const suites = [
    {
      package: "native",
      target: "native",
      kind: "lib",
      expectedRequiredWitnesses: ["windows::real"],
    },
  ];
  for (const [inventory, outcomes] of [
    [[], {}],
    [["placeholder"], { placeholder: "ok" }],
    [["windows::real"], { "windows::real": "ignored" }],
  ])
    assert.throws(() =>
      validateWitnesses(
        { harnesses: [{ package: "native", target, inventory, outcomes }] },
        suites,
      ),
    );
  validateWitnesses(
    {
      harnesses: [
        {
          package: "native",
          target,
          inventory: ["windows::real"],
          outcomes: { "windows::real": "ok" },
        },
      ],
    },
    suites,
  );
});

test("comparison captures every removed libtest/doctest identity without accepting Linux mapping", () => {
  const h = {
    package: "native",
    target,
    compiler: artifact,
    inventory: ["real"],
    outcomes: { real: "ok" },
  };
  const portable = { ...h, package: "portable" };
  const focused = {
    harnesses: [h],
    doctests: [
      { package: "native", inventory: ["doc"], outcomes: { doc: "ok" } },
    ],
  };
  const full = {
    harnesses: [h, portable],
    doctests: [
      ...focused.doctests,
      {
        package: "portable",
        inventory: ["old-doc"],
        outcomes: { "old-doc": "ok" },
      },
    ],
  };
  const removed = compareSelections(full, focused, ["native"]);
  assert.equal(removed.length, 2);
  assert(removed.every((r) => r.linuxMapping.startsWith("pending")));
  for (const change of [
    (p) => p.harnesses[0].inventory.push("extra"),
    (p) => {
      p.harnesses[0].compiler.features = [];
    },
    (p) => {
      p.harnesses[0].outcomes.real = "ignored";
    },
    (p) => p.doctests[0].inventory.push("unknown"),
  ]) {
    const bad = structuredClone(focused);
    change(bad);
    assert.throws(() => compareSelections(full, bad, ["native"]));
  }
  assert.throws(() =>
    compareSelections(full, focused, ["native", "unassigned"]),
  );
});

test("default product rejects test/optimized/escaped artifacts and desktop without embedded frontend", () => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-native-product-"));
  try {
    const executable = join(directory, "native.exe");
    writeFileSync(executable, "source formatter fixture, not native binary");
    const r = {
      ...artifact,
      executable,
      target: { ...target, kind: ["bin"] },
      profile: { test: false, opt_level: "0", debug_assertions: true },
    };
    const recipe = { package: "native", binary: "native" };
    assert.equal(
      selectProduct(messages([r]), metadata, recipe, directory).executable,
      executable,
    );
    for (const profile of [
      { ...r.profile, test: true },
      { ...r.profile, opt_level: "3" },
      { ...r.profile, debug_assertions: false },
    ])
      assert.throws(() =>
        selectProduct(
          messages([{ ...r, profile }]),
          metadata,
          recipe,
          directory,
        ),
      );
    assert.throws(() =>
      selectProduct(messages([r, r]), metadata, recipe, directory),
    );
    mkdirSync(join(directory, "other"));
    assert.throws(() =>
      selectProduct(messages([r]), metadata, recipe, join(directory, "other")),
    );
    const desktop = structuredClone(metadata);
    desktop.packages[0].name = "kiki-desktop";
    assert.throws(
      () =>
        selectProduct(
          messages([r]),
          desktop,
          { package: "kiki-desktop", binary: "native" },
          directory,
        ),
      /custom-protocol/,
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("command recorder retains complete stdout/stderr and partial failures/timeouts", async () => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-native-recorder-"));
  try {
    const options = {
      cwd: directory,
      env: process.env,
      output: directory,
      timeoutMs: 5_000,
    };
    const result = await recordCommand(
      process.execPath,
      [
        "-e",
        'process.stdout.write("x".repeat(200000));process.stderr.write("diagnostic");',
      ],
      { ...options, label: "success" },
    );
    assert.equal(result.length, 200000);
    assert.equal(
      readFileSync(join(directory, "success/stderr.log"), "utf8"),
      "diagnostic",
    );
    await assert.rejects(
      recordCommand(
        process.execPath,
        ["-e", 'console.log("retained");process.exit(7)'],
        { ...options, label: "failed" },
      ),
    );
    assert.equal(
      JSON.parse(readFileSync(join(directory, "failed/command.json"))).code,
      7,
    );
    await assert.rejects(
      recordCommand(process.execPath, ["-e", "setInterval(()=>{},1000)"], {
        ...options,
        label: "timeout",
        timeoutMs: 50,
      }),
    );
    assert.equal(
      JSON.parse(readFileSync(join(directory, "timeout/command.json")))
        .timedOut,
      true,
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
