import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { resolve } from "node:path";
import { test } from "node:test";
import {
  collectWorkspaceFeatures,
  discoverNativeSources,
  loadOwnership,
  validateAppleBuild,
  validateAppleLane,
  validateExecution,
  validateOrdinaryRust,
  validateOwnership,
  validateRetainedCore,
} from "./ci-coverage.mjs";

test("ordinary Rust requires actual targets, default features and complete nonempty outcomes", async () => {
  const context = loadOwnership();
  const selected = ["kiki-api", "kiki-dcs", "kiki-test-util", "kiki-core"];
  const config = context.manifest.configurations.find(
    (c) => c.id === "linux-portable-coverage",
  );
  const obligations = context.manifest.obligations.filter(
    (o) =>
      o.configuration === config.id &&
      selected.includes(o.cargoTarget?.package),
  );
  const records = config.resolvedWorkspaceFeatures
    .filter((r) => selected.includes(r.package))
    .map((r) => {
      const p = context.metadata.packages.find((p) => p.name === r.package);
      const target = p.targets.find(
        (t) => t.name === r.name && t.kind.join() === r.kind.join(),
      );
      assert(target);
      return {
        reason: "compiler-artifact",
        package_id: p.id,
        target,
        profile: { test: r.context === "test" },
        features: r.features,
        executable: r.context === "test" ? `/tmp/${r.package}-${r.name}` : null,
      };
    });
  const sections = obligations.map((o) => {
    const tests = o.expectedTests;
    return `Running \`/tmp/${o.cargoTarget.package}-${o.cargoTarget.name}\`\n\nrunning ${tests.length} tests\n${tests.map((t) => `test ${t} ... ok`).join("\n")}\ntest result: ok. ${tests.length} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n`;
  });
  const docs = ["kiki_api", "kiki_dcs", "kiki_test_util", "kiki_core"].map(
    (name) =>
      `Doc-tests ${name}\n\nrunning 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s\n`,
  );
  const log = (rows = records, suites = sections, documentation = docs) =>
    [...rows, { reason: "build-finished", success: true }]
      .map((r) => JSON.stringify(r))
      .join("\n") +
    "\n" +
    [...suites, ...documentation].join("\n");
  const valid = log();
  assert.deepEqual(await validateOrdinaryRust(context, valid), {
    targets: obligations.length,
    tests: obligations.reduce((n, o) => n + o.expectedTests.length, 0),
  });
  const badFeatures = structuredClone(records);
  badFeatures.find((r) => r.features.includes("scenario-yaml")).features = [];
  for (const bad of [
    log(records.slice(1)),
    log(badFeatures),
    log(records, sections.slice(1)),
    log(records, [
      sections[0].replace(/^test .+ \.\.\. ok\n/m, ""),
      ...sections.slice(1),
    ]),
    log(records, [
      sections[0].replace(" ... ok", " ... FAILED"),
      ...sections.slice(1),
    ]),
    log(records, [
      sections[0].replace(" ... ok", " ... ignored"),
      ...sections.slice(1),
    ]),
    log(records, [
      sections[0].replace("0 filtered out", "1 filtered out"),
      ...sections.slice(1),
    ]),
    log(records, [
      sections[0].replace(
        /running \d+ tests[\s\S]*/,
        "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
      ),
      ...sections.slice(1),
    ]),
    log(records, sections, docs.slice(1)),
    valid.replace(
      '"reason":"build-finished","success":true',
      '"reason":"build-finished","success":false',
    ),
    valid.replace(
      "Running `/tmp/kiki-api-kiki_api`",
      "Running `/tmp/wrong-binary`",
    ),
  ])
    await assert.rejects(validateOrdinaryRust(context, bad));
});

test("retained core namespaces require complete actual execution and justified filtering", async () => {
  const context = loadOwnership();
  const core = context.metadata.packages.find((p) => p.name === "kiki-core");
  const target = core.targets.find((t) => t.kind.includes("lib"));
  const all = context.manifest.obligations.find(
    (o) => o.id === "linux-core-lib-kiki-core",
  ).expectedTests;
  const executable = "C:\\build\\kiki_core.exe";
  const record = {
    reason: "compiler-artifact",
    package_id: core.id,
    target,
    profile: { test: true },
    features: [],
    executable,
  };
  for (const namespace of ["paths", "ipc_token"]) {
    const expected = all.filter((n) => n.startsWith(`${namespace}::`));
    const summary = `test result: ok. ${expected.length} passed; 0 failed; 0 ignored; 0 measured; ${all.length - expected.length} filtered out; finished in 0.01s`;
    const log = [
      "     Running `C:\\rust\\rustc.exe --crate-name kiki_core --test`",
      JSON.stringify(record),
      JSON.stringify({ reason: "build-finished", success: true }),
      `Running \`${executable} ${namespace}::\``,
      `running ${expected.length} tests`,
      ...expected.map((n) => `test ${n} ... ok`),
      summary,
    ].join("\n");
    assert.deepEqual(await validateRetainedCore(context, log, namespace), {
      namespace,
      tests: expected.length,
    });
    const other = all.find((n) => !expected.includes(n));
    for (const bad of [
      log.replace(JSON.stringify(record), ""),
      log.replace(
        JSON.stringify(record),
        `${JSON.stringify(record)}\n${JSON.stringify(record)}`,
      ),
      log.replace('"success":true', '"success":false'),
      log.replace('"features":[]', '"features":["unexpected"]'),
      log.replace(JSON.stringify(core.id), JSON.stringify("wrong-package")),
      log.replace(`Running \`${executable}`, "Running `wrong-executable"),
      log.replace(`test ${expected[0]} ... ok\n`, ""),
      log.replace(
        `test ${expected[0]} ... ok`,
        `test ${expected[0]} ... ignored`,
      ),
      log.replace(
        `test ${expected[0]} ... ok`,
        `test ${expected[0]} ... FAILED`,
      ),
      log.replace(
        `test ${expected[0]} ... ok`,
        `test ${expected[0]} ... ok\ntest ${other} ... ok`,
      ),
      log.replace(
        `${all.length - expected.length} filtered out`,
        "0 filtered out",
      ),
      log.replace(`${expected.length} passed`, "0 passed"),
      `${log}\n${summary}`,
      log.replace('"profile":{"test":true}', '"profile":{"test":false}'),
    ])
      await assert.rejects(validateRetainedCore(context, bad, namespace));
    await assert.rejects(validateRetainedCore(context, log, "unknown"));
    const empty = structuredClone(context);
    empty.manifest.obligations.find(
      (o) => o.id === "linux-core-lib-kiki-core",
    ).expectedTests = [];
    await assert.rejects(validateRetainedCore(empty, log, namespace));
  }
});

const checkoutContext = loadOwnership();
// The consumer's reviewed headless startup regression adds #[cfg(unix)].
// Keep this source fixture explicit: the guard's own older checkout has only
// the Windows branch. Unioning the fixture preserves every discovered source;
// production validation still rejects any missing or unknown source owner.
const headlessPath = "crates/kiki-headless/src/main.rs";
const integrationSources = [...checkoutContext.sources];
for (const source of discoverNativeSources(
  [headlessPath],
  () => `
  #[cfg(unix)]
  #[test]
  fn sigint_during_startup_is_retained_until_shutdown() {}
`,
)) {
  if (
    !integrationSources.some(
      (s) => s.path === source.path && s.platform === source.platform,
    )
  )
    integrationSources.push(source);
}
const baseline = { ...checkoutContext, sources: integrationSources };
const clone = () => structuredClone(baseline);
const apple = "apple-macos-desktop-tests";
const checkout = "a".repeat(40);
test("accepted Linux inventory preserves historical provenance and the complete pending primary gate", () => {
  const manifest = baseline.manifest;
  const primary = manifest.configurations.find(
    (c) => c.id === "linux-portable-coverage",
  );
  const suites = manifest.obligations.filter(
    (o) => o.configuration === primary.id,
  );
  assert.equal(primary.cargoTargets.length, 20);
  assert.equal(primary.resolvedWorkspaceFeatures.length, 36);
  assert.equal(suites.length, 16);
  assert.equal(
    suites.reduce((n, o) => n + o.expectedTests.length, 0),
    1989,
  );
  const accepted = manifest.obligations.filter(
    (o) => o.id.startsWith("linux-") && o.evidence.state === "inventory",
  );
  assert.equal(accepted.length, 19);
  for (const o of accepted) {
    assert.equal(
      o.evidence.sourceHead,
      "ea93390a6283d22bc03a99a6c1639beb65bb801c",
    );
    assert.equal(
      o.evidence.checkout,
      "ea93390a6283d22bc03a99a6c1639beb65bb801c",
    );
    assert.equal(
      o.evidence.reportSha256,
      "ee7ea831e000321051b2d6839f720957bf7adabac2bf623d8cab7cd4e15b5c29",
    );
  }
  const tools = suites.find((o) => o.id === "linux-tools-lib-kiki-tools");
  assert.equal(tools.expectedTests.length, 148);
  assert.equal(tools.evidence.state, "pending");
  assert(!manifest.exclusions.some((e) => e.obligation === tools.id));
  assert.throws(
    () => validateExecution(baseline, primary.id, {}, checkout),
    /Unqualified configuration/,
  );
  for (const id of [
    "linux-source-platform",
    "linux-bootstrap-file",
    "linux-tools-yaml-disabled",
    "linux-runtime-fallback",
  ])
    assert.throws(
      () => validateExecution(baseline, id, {}, checkout),
      /Unknown or missing keys/,
    );
});

test("accepted Linux filesystem bootstrap inventory remains separate from execution", () => {
  const bootstrap = baseline.manifest.obligations.find(
    (o) => o.id === "linux-bootstrap-file",
  );
  assert.equal(bootstrap.kind, "source-tests");
  assert.deepEqual(bootstrap.sourceAnchors, [
    { path: "crates/kiki-desktop/src/bootstrap.rs", platform: "linux" },
  ]);
  assert(bootstrap.expectedTests.includes("tests::dangling_symlink_is_error"));
  assert.equal(bootstrap.evidence.state, "inventory");
  assert(
    !baseline.manifest.obligations
      .filter((o) => o.configuration === "linux-portable-coverage")
      .some((o) =>
        o.sourceAnchors.some(
          (s) => s.path === "crates/kiki-desktop/src/bootstrap.rs",
        ),
      ),
  );
  assert.throws(
    () => validateExecution(baseline, bootstrap.configuration, {}, checkout),
    /Unknown or missing keys/,
  );
  const missing = clone();
  missing.manifest.obligations.find(
    (o) => o.id === "linux-bootstrap-file",
  ).sourceAnchors = [];
  assert.throws(
    () =>
      validateOwnership(missing.manifest, missing.metadata, missing.sources),
    /Missing native source owner/,
  );
});
const mediaAddition =
  "native_media::tests::raw_packet_queue_reports_loss_when_worker_is_held";

test("reviewed Apple source addition preserves immutable historical inventory and rejects stale execution", () => {
  const obligation = baseline.manifest.obligations.find((o) => o.id === apple);
  assert(obligation.expectedTests.includes(mediaAddition));
  assert.deepEqual(obligation.evidence, {
    state: "inventory",
    url: "https://github.com/ryumiel/kiki/actions/runs/41002420994",
    sourceHead: "1ffeaa912a1536cdd184219bbdbc2e4dbb07e655",
    checkout: "6a7ac3c8be418e6c7aa91b3e91ed6b024e5fecab",
    reportSha256:
      "0bf9e21e068829fe2c861afe928abaf081420068f333ccaf67bf61a40a40bb1f",
    selectionSha256:
      "2ca8ff0f72a7e71d294e8e1eb199ae8858a2b8169fca4d51ab703e9045c86da8",
  });
  const bytes = readFileSync(
    new URL("./fixtures/apple-desktop-coverage.json", import.meta.url),
  );
  assert.equal(
    createHash("sha256").update(bytes).digest("hex"),
    "e984d9d6bbbaa6d52d37ef2b005bd9106fb79803bff688d42a59ec5106f90053",
  );
  const historical = JSON.parse(bytes);
  assert.equal(historical.inventory.length, 223);
  assert(!historical.inventory.includes(mediaAddition));
  const actual = injected();
  actual.suites[0].inventory = historical.inventory;
  actual.suites[0].outcomes = historical.outcomes;
  assert.throws(
    () => validateExecution(baseline, apple, actual, checkout),
    /Missing or unexpected expected test member/,
  );
});

test("Apple source supplement rejects omission, duplicates, unrelated changes and a changed source snapshot", () => {
  for (const mutate of [
    (o) => {
      o.expectedTests = o.expectedTests.filter(
        (name) => name !== mediaAddition,
      );
    },
    (o) => {
      o.expectedTests.push(mediaAddition);
    },
    (o) => {
      o.expectedTests.push("native_media::tests::unreviewed");
    },
    (o) => {
      o.expectedTests.splice(0, 1);
    },
    (o) => {
      o.requiredFamilies.push("unreviewed::");
    },
  ]) {
    const context = clone();
    mutate(context.manifest.obligations.find((o) => o.id === apple));
    assert.throws(() =>
      validateOwnership(context.manifest, context.metadata, context.sources),
    );
  }
  const directory = mkdtempSync(resolve(tmpdir(), "kiki-apple-source-"));
  try {
    const path = resolve(directory, "crates/kiki-desktop/src/native_media.rs");
    mkdirSync(resolve(path, ".."), { recursive: true });
    writeFileSync(path, "// Unreviewed source snapshot\n", { flag: "wx" });
    const context = clone();
    context.metadata.workspace_root = directory;
    assert.throws(
      () =>
        validateOwnership(context.manifest, context.metadata, context.sources),
      /Changed reviewed Apple desktop source/,
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

function injected(context = baseline) {
  const c = context.manifest.configurations.find((v) => v.id === apple);
  const { id: _id, lane: _lane, ...configuration } = structuredClone(c);
  const o = context.manifest.obligations.find((v) => v.id === apple);
  return {
    ...configuration,
    checkout,
    suites: [
      {
        obligation: o.id,
        kind: o.kind,
        inventory: [...o.expectedTests],
        outcomes: Object.fromEntries(
          o.expectedTests.map((name) => [
            name,
            context.manifest.exclusions.some(
              (e) => e.obligation === o.id && e.test === name,
            )
              ? "ignored"
              : "ok",
          ]),
        ),
      },
    ],
  };
}

test("integration source fixture ownership is explicit; pending configurations never qualify", () => {
  const result = validateOwnership(
    baseline.manifest,
    baseline.metadata,
    baseline.sources,
  );
  assert.equal(result.ownership, "valid");
  assert(result.pending.includes("windows-workspace"));
  assert(!result.pending.includes("linux-headless-bin-kiki-headless"));
  assert(!result.pending.includes("linux-desktop-init-pending"));
  assert(!result.pending.includes("linux-runtime-fallback"));
  assert(result.pending.includes("linux-tools-lib-kiki-tools"));
  assert(result.pending.includes("apple-ios-library-tests"));
  assert.throws(
    () => validateExecution(baseline, "windows-workspace", {}, checkout),
    /Unqualified/,
  );
  assert.throws(
    () => validateExecution(baseline, "apple-ios-library-tests", {}, checkout),
    /Unqualified/,
  );
  const result2 = validateExecution(baseline, apple, injected(), checkout);
  assert.equal(result2.execution, "valid");
  assert.equal(result2.laneQualified, false);
});

function reviewedSourceFixture() {
  const context = clone();
  const o = context.manifest.obligations.find(
    (v) => v.id === "linux-source-platform",
  );
  o.requiredFamilies = ["tests::"];
  o.evidence = {
    state: "inventory",
    url: "https://github.com/ryumiel/kiki/actions/runs/123",
    sourceHead: checkout,
    checkout,
    reportSha256: "b".repeat(64),
    selectionSha256: createHash("sha256")
      .update(
        JSON.stringify({
          expectedTests: o.expectedTests,
          requiredFamilies: o.requiredFamilies,
        }),
      )
      .digest("hex"),
  };
  const c = context.manifest.configurations.find(
    (v) => v.id === o.configuration,
  );
  const { id: _id, lane: _lane, ...actual } = structuredClone(c);
  return {
    context,
    configuration: c,
    obligation: o,
    actual: {
      ...actual,
      checkout,
      suites: [
        {
          obligation: o.id,
          kind: o.kind,
          inventory: [...o.expectedTests],
          outcomes: Object.fromEntries(o.expectedTests.map((n) => [n, "ok"])),
        },
      ],
    },
  };
}

test("reviewed standalone source tests accept explicit empty contexts without qualifying the lane", () => {
  // Synthetic inventory admission exercises the API, not Linux execution.
  const f = reviewedSourceFixture();
  assert.deepEqual(f.configuration.cargoTargets, []);
  assert.deepEqual(f.configuration.resolvedWorkspaceFeatures, []);
  assert.deepEqual(
    validateExecution(f.context, f.configuration.id, f.actual, checkout),
    {
      configuration: f.configuration.id,
      execution: "valid",
      laneQualified: false,
    },
  );
});

test("empty contexts remain invalid for Cargo, mixed obligations and missing workspace ownership", () => {
  for (const change of [
    (f) => {
      f.configuration.cargoTargets.push(
        structuredClone(f.context.manifest.configurations[0].cargoTargets[0]),
      );
    },
    (f) => {
      f.obligation.kind = "rust-build";
    },
    (f) => {
      f.context.manifest.obligations.push({
        ...structuredClone(f.obligation),
        id: "mixed-build",
        kind: "rust-build",
      });
    },
    (f) => {
      f.configuration.resolvedWorkspaceFeatures = null;
    },
    (f) => {
      f.context.metadata.workspace_members = [];
    },
  ]) {
    const f = reviewedSourceFixture();
    change(f);
    assert.throws(() =>
      validateExecution(f.context, f.configuration.id, f.actual, checkout),
    );
  }
  const cargo = clone();
  cargo.manifest.configurations.find(
    (c) => c.id === apple,
  ).resolvedWorkspaceFeatures = [];
  assert.throws(
    () => validateOwnership(cargo.manifest, cargo.metadata, cargo.sources),
    /Empty resolved feature evidence/,
  );
});

test("standalone actual metadata cannot omit or forge contexts, targets, members or results", () => {
  for (const change of [
    (a) => {
      delete a.resolvedWorkspaceFeatures;
    },
    (a) => {
      a.resolvedWorkspaceFeatures = null;
    },
    (a) => {
      a.resolvedWorkspaceFeatures = [{ forged: true }];
    },
    (a) => {
      a.cargoTargets = [baseline.manifest.configurations[0].cargoTargets[0]];
    },
    (a) => {
      a.suites[0].inventory.pop();
    },
    (a) => {
      a.suites[0].outcomes[a.suites[0].inventory[0]] = "ignored";
    },
  ]) {
    const f = reviewedSourceFixture();
    change(f.actual);
    assert.throws(() =>
      validateExecution(f.context, f.configuration.id, f.actual, checkout),
    );
  }
});

test("the explicit GUI exclusion is source-bound, owned and never an execution obligation", () => {
  const exclusion = baseline.manifest.exclusions.find((e) => "source" in e);
  assert.equal(exclusion.source, "crates/kiki-desktop/src/main.rs");
  assert.equal(exclusion.platform, "linux");
  assert(
    !baseline.manifest.obligations.some(
      (o) => o.id === "linux-desktop-init-pending",
    ),
  );
  for (const platform of ["windows", "macos"])
    assert(
      baseline.manifest.obligations.some((o) =>
        o.sourceAnchors.some(
          (s) => s.path === exclusion.source && s.platform === platform,
        ),
      ),
    );
  for (const mutate of [
    (c) => {
      c.manifest.exclusions = c.manifest.exclusions.filter(
        (e) => !("source" in e),
      );
    },
    (c) => {
      c.manifest.exclusions.push(structuredClone(exclusion));
    },
    ...[
      "owner",
      "reason",
      "revisit",
      "sourceSha256",
      "regionSha256",
      "platform",
      "source",
    ].map((key) => (c) => {
      c.manifest.exclusions.find((e) => "source" in e)[key] = "";
    }),
    (c) => {
      c.manifest.exclusions.find((e) => "source" in e).endLine++;
    },
  ]) {
    const c = clone();
    assert.throws(() => {
      mutate(c);
      validateOwnership(c.manifest, c.metadata, c.sources);
    });
  }
});

test("headless Unix startup regression retains both platform owners without automatic execution credit", () => {
  const result = validateOwnership(
    baseline.manifest,
    baseline.metadata,
    baseline.sources,
  );
  for (const [platform, configuration] of [
    ["linux", "linux-headless-bin-kiki-headless"],
    ["macos", "apple-macos-products"],
  ]) {
    assert.equal(result.pending.includes(configuration), platform === "macos");
    const c = clone();
    const o = c.manifest.obligations.find((v) => v.id === configuration);
    assert(
      o.sourceAnchors.some(
        (s) => s.path === headlessPath && s.platform === platform,
      ),
    );
    o.sourceAnchors = o.sourceAnchors.filter(
      (s) => !(s.path === headlessPath && s.platform === platform),
    );
    assert.throws(
      () => validateOwnership(c.manifest, c.metadata, c.sources),
      /Missing native source owner/,
    );
    assert.throws(
      () => validateExecution(baseline, o.configuration, {}, checkout),
      /Unqualified configuration/,
    );
  }
});

test("a new workspace member or target is unassigned even when the old crate names remain", () => {
  for (const mutate of [
    (c) => {
      const p = structuredClone(c.metadata.packages[0]);
      p.id = "new-member";
      p.name = "new-member";
      c.metadata.packages.push(p);
      c.metadata.workspace_members.push(p.id);
    },
    (c) => {
      c.metadata.packages[0].targets.push({
        name: "new-native-test",
        kind: ["test"],
      });
    },
  ]) {
    const c = clone();
    mutate(c);
    assert.throws(
      () => validateOwnership(c.manifest, c.metadata, c.sources),
      /Unassigned/,
    );
  }
});

test("removed native lane, platform source and declared/resolved feature owners fail static validation", () => {
  for (const mutate of [
    (m) => {
      m.configurations.find((c) => c.id === apple).lane = "windows-native";
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).sourceAnchors.pop();
    },
    (m) => {
      for (const o of m.obligations)
        o.featureOwners = o.featureOwners.filter(
          (f) => f !== "kiki-runtime/gamepad",
        );
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).featureOwners = m.obligations
        .find((o) => o.id === apple)
        .featureOwners.filter((f) => f !== "kiki-speech/vosk-recognition");
    },
  ]) {
    const c = clone();
    mutate(c.manifest);
    assert.throws(() => validateOwnership(c.manifest, c.metadata, c.sources));
  }
  const c = clone();
  c.sources.push({
    path: "crates/kiki-runtime/src/new_native.rs",
    platform: "windows",
  });
  assert.throws(
    () => validateOwnership(c.manifest, c.metadata, c.sources),
    /Missing native source owner/,
  );
});

test("Cargo test, doctest and required-feature selection changes cannot hide behind unchanged target names", () => {
  for (const mutate of [
    (target) => {
      target.test = false;
    },
    (target) => {
      target.doctest = true;
    },
    (target) => {
      target["required-features"] = ["vosk-recognition"];
    },
  ]) {
    const c = clone();
    const target = c.metadata.packages
      .find((p) => p.name === "kiki-desktop")
      .targets.find((t) => t.name === "kiki-desktop");
    mutate(target);
    assert.throws(
      () => validateOwnership(c.manifest, c.metadata, c.sources),
      /Changed Cargo test/,
    );
  }
});

test("obligation target policy must exactly match its validated configuration for imported and pending inventories", () => {
  for (const id of [apple, "apple-ios-library-tests"]) {
    for (const mutate of [
      (target) => {
        target.doctest = { invalid: true };
      },
      (target) => {
        target.test = "yes";
      },
      (target) => {
        target.requiredFeatures = null;
      },
      (target) => {
        target.doctest = !target.doctest;
      },
      (target) => {
        target.requiredFeatures = ["vosk-recognition"];
      },
    ]) {
      const c = clone();
      mutate(c.manifest.obligations.find((o) => o.id === id).cargoTarget);
      assert.throws(
        () => validateOwnership(c.manifest, c.metadata, c.sources),
        /Obligation target policy/,
      );
    }
  }
});

test("removing one expected native member and outcome fails even when every family survives", () => {
  const actual = injected();
  // A non-family binding-export test demonstrates why family/count-only proof is insufficient.
  const removed = "audio_status::export_bindings_audiostatussnapshot";
  actual.suites[0].inventory = actual.suites[0].inventory.filter(
    (n) => n !== removed,
  );
  delete actual.suites[0].outcomes[removed];
  assert.throws(
    () => validateExecution(baseline, apple, actual, checkout),
    /expected test member/,
  );
  const c = clone();
  c.manifest.obligations.find((o) => o.id === apple).expectedTests =
    actual.suites[0].inventory;
  assert.throws(
    () => validateOwnership(c.manifest, c.metadata, c.sources),
    /Changed expected test selection/,
  );
});

test("missing suite, unexpected member, duplicate identity and incomplete/failed/neutral outcomes are rejected", () => {
  for (const mutate of [
    (a) => {
      a.suites = [];
    },
    (a) => {
      a.suites.push(a.suites[0]);
    },
    (a) => {
      a.suites[0].inventory.push("test_placeholder");
    },
    (a) => {
      a.suites[0].inventory.push(a.suites[0].inventory[0]);
    },
    (a) => {
      delete a.suites[0].outcomes[a.suites[0].inventory[0]];
    },
    ...["FAILED", "skipped", "cancelled", "neutral", "ignored"].map(
      (value) => (a) => {
        a.suites[0].outcomes[a.suites[0].inventory[0]] = value;
      },
    ),
  ]) {
    const a = injected();
    mutate(a);
    assert.throws(() => validateExecution(baseline, apple, a, checkout));
  }
});

test("unknown/empty exclusions, all-ignored witnesses and placeholder-only execution cannot pass", () => {
  for (const field of ["owner", "reason", "alternativeEvidence", "revisit"]) {
    const c = clone();
    c.manifest.exclusions[0][field] = " ";
    assert.throws(() => validateOwnership(c.manifest, c.metadata, c.sources));
  }
  const c = clone();
  c.manifest.exclusions[0].test = "unknown";
  assert.throws(
    () => validateOwnership(c.manifest, c.metadata, c.sources),
    /Unknown excluded test/,
  );
  const allIgnored = clone();
  const o = allIgnored.manifest.obligations.find((v) => v.id === apple);
  for (const name of o.expectedTests.filter((n) =>
    n.startsWith(o.requiredFamilies[0]),
  ))
    allIgnored.manifest.exclusions.push({
      obligation: o.id,
      test: name,
      owner: "#387",
      reason: "injected",
      alternativeEvidence: "injected",
      revisit: "injected",
    });
  assert.throws(
    () =>
      validateOwnership(
        allIgnored.manifest,
        allIgnored.metadata,
        allIgnored.sources,
      ),
    /Ignored-only/,
  );
  for (const inventory of [[], ["placeholder::no_op"]]) {
    const a = injected();
    a.suites[0].inventory = inventory;
    a.suites[0].outcomes = {};
    assert.throws(() => validateExecution(baseline, apple, a, checkout));
  }
});

test("changed target/features/profile/build context and stale/zero checkout are rejected", () => {
  for (const mutate of [
    (a) => {
      a.target = "aarch64-apple-ios-sim";
    },
    (a) => {
      a.defaultFeatures = true;
    },
    (a) => {
      a.enabledFeatures.push("kiki-desktop/vosk-recognition");
    },
    (a) => {
      a.packages.push("kiki-runtime");
    },
    (a) => {
      a.profile = "dev";
    },
    (a) => {
      a.cargoTargets = [];
    },
    (a) => {
      a.resolvedWorkspaceFeatures[0].context = "test";
    },
    (a) => {
      a.resolvedWorkspaceFeatures.find(
        (f) => f.package === "kiki-runtime",
      ).features = [];
    },
    (a) => {
      a.checkout = "b".repeat(40);
    },
    (a) => {
      a.suites[0].kind = "compile-link";
    },
  ]) {
    const a = injected();
    mutate(a);
    assert.throws(() => validateExecution(baseline, apple, a, checkout));
  }
  assert.throws(
    () => validateExecution(baseline, apple, injected(), "0".repeat(40)),
    /expected checkout/,
  );
});

test("strict schema, empty witnesses, duplicate owners and unknown metadata features are rejected", () => {
  for (const mutate of [
    (m) => {
      m.version = 99;
    },
    (m) => {
      m.unknown = true;
    },
    (m) => {
      m.configurations.push(m.configurations[0]);
    },
    (m) => {
      m.obligations[0].featureOwners.push("kiki-runtime/unknown");
    },
    (m) => {
      m.obligations[0].sourceAnchors.push(m.obligations[0].sourceAnchors[0]);
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).requiredFamilies = [];
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).expectedTests = [];
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).evidence = {
        state: "pending",
        reason: "",
      };
    },
  ]) {
    const c = clone();
    mutate(c.manifest);
    assert.throws(() => validateOwnership(c.manifest, c.metadata, c.sources));
  }
});

test("Cargo artifact collection preserves transitive features/build contexts and rejects conflicting records", () => {
  const p = baseline.metadata.packages.find((v) => v.name === "kiki-runtime");
  const record = (test, features) => ({
    reason: "compiler-artifact",
    package_id: p.id,
    target: { kind: ["lib"], name: "kiki_runtime" },
    profile: { test },
    features,
  });
  const compile = [
    record(false, ["gamepad", "audio-hardware"]),
    record(true, ["audio-hardware", "gamepad"]),
  ];
  const got = collectWorkspaceFeatures(
    compile.map(JSON.stringify).join("\n"),
    baseline.metadata,
  );
  assert.equal(got.length, 2);
  assert.deepEqual(
    got.map((r) => r.context),
    ["build", "test"],
  );
  assert.deepEqual(got[0].features, ["audio-hardware", "gamepad"]);
  assert.throws(
    () =>
      collectWorkspaceFeatures(
        [compile[0], record(false, [])].map(JSON.stringify).join("\n"),
        baseline.metadata,
      ),
    /Conflicting/,
  );
  assert.throws(
    () => collectWorkspaceFeatures("", baseline.metadata),
    /No workspace/,
  );
});

const desktopTransportPath = "crates/kiki-desktop/src/client_transport.rs";
function appleTransportSources() {
  return new Map([
    [
      desktopTransportPath,
      '#[cfg(unix)] fn socket() {}\n#[cfg(target_os="ios")] fn mobile() {}',
    ],
    [
      "crates/kiki-desktop/src/main.rs",
      '#[cfg(target_os = "macos")]\nmod client_transport;',
    ],
    [
      "crates/kiki-desktop/src/lib.rs",
      '#[cfg(target_os = "ios")]\nmod client_transport;',
    ],
  ]);
}
function discoverFixture(sources) {
  return discoverNativeSources([...sources.keys()], (path) =>
    sources.get(path),
  );
}

test("only the exact closed Apple transport entrypoints correct its unreachable Linux anchor", () => {
  const sources = discoverFixture(appleTransportSources());
  assert.deepEqual(
    sources
      .filter((s) => s.path === desktopTransportPath)
      .map((s) => s.platform)
      .sort(),
    ["ios", "macos"],
  );
  assert(
    !baseline.sources.some(
      (s) => s.path === desktopTransportPath && s.platform === "linux",
    ),
  );
  for (const platform of ["macos", "ios"])
    assert(
      baseline.manifest.obligations.some((o) =>
        o.sourceAnchors.some(
          (s) => s.path === desktopTransportPath && s.platform === platform,
        ),
      ),
    );
  const reopened = [
    ...baseline.sources,
    { path: desktopTransportPath, platform: "linux" },
  ];
  assert.throws(
    () => validateOwnership(baseline.manifest, baseline.metadata, reopened),
    /Missing native source owner/,
  );
});

test("changed, missing or extra transport entrypoints and unclassified includes keep Linux discovery", () => {
  for (const mutate of [
    (m) => m.set("crates/kiki-desktop/src/main.rs", "mod client_transport;"),
    (m) =>
      m.set(
        "crates/kiki-desktop/src/main.rs",
        '#[cfg(any(target_os="macos",target_os="linux"))] mod client_transport;',
      ),
    (m) => m.delete("crates/kiki-desktop/src/lib.rs"),
    (m) => m.set("crates/other/src/lib.rs", "mod client_transport;"),
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        '#[path="../../kiki-desktop/src/client_transport.rs"] mod alias;',
      ),
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        'include!(concat!("client_", "transport.rs"));',
      ),
    (m) =>
      m.set("crates/other/src/lib.rs", '#[path="linked-transport"] mod alias;'),
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        '#[path=r"linked-transport"] mod alias;',
      ),
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        '#[cfg_attr(unix, path="linked-transport")] mod alias;',
      ),
    (m) =>
      m.set(
        "crates/kiki-desktop/src/main.rs",
        '#[cfg(target_os="macos")] mod client_transport;\n#[cfg(target_os="linux")] mod r#client_transport;',
      ),
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        "mod /* retained separator */ client_transport;",
      ),
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        "macro_rules! declare { ($name:ident) => { mod $name; } } declare!(client_transport);",
      ),
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        '#[r#cfg_attr(unix, path="linked-transport")] mod alias;',
      ),
    // Raw unknown references must not hide behind the ordinary cfg scanner's
    // comment stripping (the URL contains a literal double slash).
    (m) =>
      m.set(
        "crates/other/src/lib.rs",
        'const URL: &str = "https://example.test"; mod client_transport;',
      ),
  ]) {
    const sources = appleTransportSources();
    mutate(sources);
    assert(
      discoverFixture(sources).some(
        (s) => s.path === desktopTransportPath && s.platform === "linux",
      ),
    );
  }
});

test("ordinary and raw conditional cooked path aliases require an actual Linux source owner", () => {
  const root = baseline.metadata.workspace_root;
  const files = execFileSync("git", ["ls-files", "-z", "--", "crates"], {
    cwd: root,
    encoding: "utf8",
  }).split("\0");
  const main = "crates/kiki-desktop/src/main.rs";
  for (const declaration of [
    String.raw`#[cfg(target_os = "linux")]
#[cfg_attr(target_os = "linux", path = "clien\u{74}_transport.rs")]
mod linux_alias;`,
    String.raw`#[cfg(target_os = "linux")]
#[r#cfg_attr(target_os = "linux", path = "clien\u{74}_transport.rs")]
mod linux_alias;`,
  ]) {
    const sources = discoverNativeSources(
      files,
      (path) =>
        readFileSync(resolve(root, path), "utf8") +
        (path === main ? `\n${declaration}\n` : ""),
    );
    assert(
      sources.some(
        (s) => s.path === desktopTransportPath && s.platform === "linux",
      ),
      "An unknown conditional path must retain the Linux source obligation",
    );
    assert.throws(
      () => validateOwnership(baseline.manifest, baseline.metadata, sources),
      /Missing native source owner/,
    );
  }
});

test("tracked Rust cfg discovery observes source/platform ownership without claiming branch execution", () => {
  const sources = discoverNativeSources(
    ["crates/example/src/lib.rs", "docs/example.md"],
    () => `
    // #[cfg(windows)] ignored comment
    #[cfg(any(unix, target_os = "ios"))] fn native() {}
  `,
  );
  assert.deepEqual(sources.map((s) => s.platform).sort(), [
    "ios",
    "linux",
    "macos",
  ]);
});

// Entirely synthetic compiler/process receipts exercise rejection and aggregation.
// They never claim this machine built or executed an Apple product. Production
// expectations were derived separately from locked source/metadata, not these.
function appleFixture() {
  const context = clone();
  const tauri = {
    id: "registry+locked#tauri@2.12.0",
    name: "tauri",
    version: "2.12.0",
    features: { "custom-protocol": [] },
    targets: [{ name: "tauri", kind: ["lib"] }],
  };
  const desktop = context.metadata.packages.find(
    (p) => p.name === "kiki-desktop",
  );
  context.dependencyMetadata = {
    ...structuredClone(context.metadata),
    packages: [...structuredClone(context.metadata.packages), tauri],
    resolve: {
      nodes: [
        ...context.metadata.packages.map((p) => ({
          id: p.id,
          deps: p.id === desktop.id ? [{ pkg: tauri.id }] : [],
        })),
        { id: tauri.id, deps: [] },
      ],
    },
  };
  const policy = context.manifest.appleLane;
  function receipt(id, scope = id) {
    const b = policy.builds.find((v) => v.id === id);
    const records = b.resolvedWorkspaceFeatures.map((r) => ({
      reason: "compiler-artifact",
      package_id: context.metadata.packages.find((p) => p.name === r.package)
        .id,
      target: { kind: r.kind, name: r.name },
      profile: { test: r.context === "test", opt_level: "0" },
      features: r.features,
      filenames: [`/synthetic/${scope}/${r.package}-${r.name}`],
      executable:
        r.kind.includes("bin") || r.context === "test"
          ? `/synthetic/${scope}/${r.package}-${r.name}`
          : null,
    }));
    if (b.dependencyFeatures.length)
      records.push({
        reason: "compiler-artifact",
        package_id: tauri.id,
        target: { name: "tauri", kind: ["lib"] },
        profile: { test: false },
        features: ["custom-protocol"],
        filenames: ["/synthetic/libtauri.rlib"],
        executable: null,
      });
    return {
      id,
      scope,
      checkout,
      command: [...b.command],
      targetMode: b.targetMode,
      host: "aarch64-apple-darwin",
      target: b.target,
      packages: [...b.packages],
      defaultFeatures: b.defaultFeatures,
      enabledFeatures: [...b.enabledFeatures],
      profile: b.profile,
      dependencyFeatures: structuredClone(b.dependencyFeatures),
      compilerMessages: [
        ...records,
        { reason: "build-finished", success: true },
      ]
        .map((r) => JSON.stringify(r))
        .join("\n"),
      result: { code: 0, signal: null, ownedGroupAbsent: true },
    };
  }
  const actual = {
    checkout,
    desktop: injected(context),
    builds: policy.primaryBuilds.map((id) => receipt(id)),
    journeys: policy.journeys.map((j) => {
      const worker = receipt("journeyWorker", `${j.transport}/worker`);
      const simulation = receipt(
        "journeySimulation",
        `${j.transport}/simulation`,
      );
      const executable = (r, target) =>
        JSON.parse(
          r.compilerMessages
            .split("\n")
            .find((l) => JSON.parse(l).target?.name === target),
        ).executable;
      return {
        ...structuredClone(j),
        checkout,
        worker,
        simulation,
        workerExecutable: executable(worker, "kiki-desktop"),
        simulationExecutable: executable(simulation, "kiki-headless"),
        phases: policy.phases.map((name) => ({ name, outcome: "ok" })),
        result: { code: 0, signal: null, ownedGroupAbsent: true },
      };
    }),
    lifecycles: policy.lifecycles.map((l) => {
      const compiledExecutable = `/synthetic/${l.build}/${l.package}-${l.target}`;
      const packagedExecutable =
        l.product === "macos-app"
          ? "/synthetic/Kiki.app/Contents/MacOS/Kiki"
          : null;
      return {
        product: l.product,
        checkout,
        build: l.build,
        compiledExecutable,
        packagedExecutable,
        record: {
          name: l.product,
          executable: packagedExecutable ?? compiledExecutable,
          health: { status: "ok", uptime_seconds: 1, ready: false },
          authenticatedReadiness: true,
          cleanup:
            "Owned process group absent; private data retained for diagnostics",
          exit: { code: 0, signal: null },
          finishedAt: "2026-10-30T00:00:00Z",
          success: true,
        },
        result: { code: 0, signal: null, ownedGroupAbsent: true },
      };
    }),
  };
  return { context, actual };
}
function mutateMessages(receipt, fn) {
  const records = receipt.compilerMessages
    .split("\n")
    .map((l) => JSON.parse(l));
  fn(records);
  receipt.compilerMessages = records.map((r) => JSON.stringify(r)).join("\n");
}

test("full Apple aggregate requires distinct builds, complete journeys and lifecycles while desktop remains partial", () => {
  const { context, actual } = appleFixture();
  assert.equal(
    validateAppleLane(context, actual, checkout).laneQualified,
    true,
  );
  assert.equal(
    validateExecution(context, apple, actual.desktop, checkout).laneQualified,
    false,
  );
  assert.equal(
    validateAppleBuild(
      context,
      "iosLibrary",
      actual.builds.find((b) => b.id === "iosLibrary"),
      checkout,
    ).laneQualified,
    false,
  );
  assert(
    validateOwnership(
      context.manifest,
      context.metadata,
      context.sources,
    ).pending.includes("windows-workspace"),
  );
  for (const role of context.manifest.appleLane.primaryBuilds) {
    const a = structuredClone(actual);
    a.builds = a.builds.filter((b) => b.id !== role);
    assert.throws(
      () => validateAppleLane(context, a, checkout),
      /Missing Apple build receipt/,
    );
  }
  for (const key of ["builds", "journeys", "lifecycles"]) {
    const a = structuredClone(actual);
    a[key].pop();
    assert.throws(() => validateAppleLane(context, a, checkout));
  }
});

test("Apple compile receipts reject changed selection, pending expectations, missing outputs and unfinished/mixed compiler streams", () => {
  const mutations = [
    (a) =>
      mutateMessages(a, (rs) => {
        rs[0].profile.opt_level = "3";
      }),
    (a) => {
      a.command.push("--release");
    },
    (a) => {
      a.target = "x86_64-apple-darwin";
    },
    (a) => {
      a.host = "x86_64-apple-darwin";
    },
    (a) => {
      a.profile = "test";
    },
    (a) => {
      a.defaultFeatures = false;
    },
    (a) => {
      a.checkout = "b".repeat(40);
    },
    (a) => {
      a.result.ownedGroupAbsent = false;
    },
    (a) => {
      a.result.code = 1;
    },
    (a) => {
      a.compilerMessages = "";
    },
    (a) => {
      a.compilerMessages += '\n{"reason":"build-finished","success":true}';
    },
    (a) =>
      mutateMessages(a, (rs) => {
        rs.at(-1).success = false;
      }),
    (a) =>
      mutateMessages(a, (rs) => {
        rs.splice(0, 1);
      }),
    (a) =>
      mutateMessages(a, (rs) => {
        rs[0].features = ["default"];
      }),
    (a) =>
      mutateMessages(a, (rs) => {
        rs.find((r) => r.target?.name === "kiki-cli").executable = null;
      }),
    (a) =>
      mutateMessages(a, (rs) => {
        rs.find((r) => r.target?.name === "kiki-cli").profile.test = true;
      }),
  ];
  for (const mutate of mutations) {
    const { context, actual } = appleFixture();
    mutate(actual.builds.find((b) => b.id === "cliHeadless"));
    assert.throws(() => validateAppleLane(context, actual, checkout));
  }
  const { context, actual } = appleFixture();
  context.manifest.appleLane.builds.find(
    (b) => b.id === "iosApp",
  ).resolvedWorkspaceFeatures = null;
  assert.throws(
    () => validateAppleLane(context, actual, checkout),
    /Pending Apple compiler expectations/,
  );
  assert.throws(() =>
    validateAppleLane(context, { checkout, desktop: actual.desktop }, checkout),
  );
});

test("Tauri dependency intent requires declared reachable exact locked dependency and actual custom-protocol compiler record", () => {
  const cases = [
    (c) => {
      delete c.dependencyMetadata;
    },
    (c) => {
      c.dependencyMetadata.packages.find((p) => p.name === "tauri").version =
        "2.11.0";
    },
    (c) => {
      c.dependencyMetadata.packages.find((p) => p.name === "tauri").features =
        {};
    },
    (c) => {
      for (const n of c.dependencyMetadata.resolve.nodes) n.deps = [];
    },
    (_c, a) =>
      mutateMessages(
        a.builds.find((b) => b.id === "iosApp"),
        (rs) => {
          rs.find(
            (r) => r.package_id === "registry+locked#tauri@2.12.0",
          ).features = [];
        },
      ),
    (_c, a) => {
      a.builds.find((b) => b.id === "macosApp").dependencyFeatures = [];
    },
    (_c, a) => {
      a.builds.find((b) => b.id === "macosApp").enabledFeatures = [
        "tauri/custom-protocol",
      ];
    },
  ];
  for (const mutate of cases) {
    const { context, actual } = appleFixture();
    mutate(context, actual);
    assert.throws(() => validateAppleLane(context, actual, checkout));
  }
});

test("both full transports require all six named phases, their own actual peer build receipts and final cleanup", () => {
  const mutations = [
    (j) => {
      j.phases.pop();
    },
    (j) => {
      j.phases[0].name = "unknown phase";
    },
    (j) => {
      j.phases[0].outcome = "failed";
    },
    (j) => {
      j.phases[0] = j.phases[1];
    },
    (j) => {
      j.command.push("--general-only");
    },
    (j) => {
      j.result.code = 1;
    },
    (j) => {
      j.result.ownedGroupAbsent = false;
    },
    (j) => {
      j.worker.scope = "desktopTests";
    },
    (j) => {
      j.simulation.defaultFeatures = true;
    },
    (j) => {
      delete j.worker;
    },
    (j) => {
      j.simulationExecutable = "/synthetic/wrong";
    },
  ];
  for (const transport of ["unix", "tcp"])
    for (const mutate of mutations) {
      const { context, actual } = appleFixture();
      mutate(actual.journeys.find((j) => j.transport === transport));
      assert.throws(() => validateAppleLane(context, actual, checkout));
    }
  const { context, actual } = appleFixture();
  actual.journeys[1].worker = structuredClone(actual.journeys[0].worker);
  assert.throws(() => validateAppleLane(context, actual, checkout), /scope/);
});

test("each product requires authenticated healthy normal exit and consistent owned cleanup/current artifact", () => {
  const mutations = [
    (l) => {
      l.record.authenticatedReadiness = false;
    },
    (l) => {
      l.record.health.status = "failed";
    },
    (l) => {
      l.record.exit.code = 1;
    },
    (l) => {
      l.record.exit.signal = "SIGKILL";
    },
    (l) => {
      l.record.success = false;
    },
    (l) => {
      l.result.ownedGroupAbsent = false;
    },
    (l) => {
      l.record.cleanup = "unknown";
    },
    (l) => {
      l.record.cleanupError = "cleanup failed";
    },
    (l) => {
      l.compiledExecutable = "/wrong/product";
    },
    (l) => {
      l.record.executable = "/wrong/product";
    },
    (l) => {
      l.checkout = "b".repeat(40);
    },
    (l) => {
      l.build = "iosApp";
    },
  ];
  for (const product of ["macos-app", "kiki-cli", "kiki-headless"])
    for (const mutate of mutations) {
      const { context, actual } = appleFixture();
      mutate(actual.lifecycles.find((l) => l.product === product));
      assert.throws(() => validateAppleLane(context, actual, checkout));
    }
});

// Resolve actual Linux dependency selections without compiling or requiring
// hardware. These tests catch transitive defaults escaping the tools boundary.
function toolsRuntimeFeatures(args = []) {
  const output = execFileSync(
    "cargo",
    [
      "tree",
      "--locked",
      "--offline",
      "--target",
      "x86_64-unknown-linux-gnu",
      "-p",
      "kiki-tools",
      "--edges",
      "normal,build",
      "--prefix",
      "none",
      "--format",
      "{p}|{f}",
      ...args,
    ],
    { encoding: "utf8" },
  );
  const lines = output.split("\n").filter((l) => l.startsWith("kiki-runtime "));
  assert(lines.length, "Missing actual tools runtime dependency");
  return [
    ...new Set(
      lines.flatMap((l) => l.split("|")[1].split(",").filter(Boolean)),
    ),
  ].sort();
}
test("tools defaults retain runtime hardware capabilities while no-default selection disables them transitively", () => {
  const hardware = ["audio-hardware", "gamepad", "vosk-recognition"];
  assert.deepEqual(toolsRuntimeFeatures(), hardware);
  assert.deepEqual(toolsRuntimeFeatures(["--no-default-features"]), []);
  for (const feature of hardware)
    assert.deepEqual(
      toolsRuntimeFeatures([
        "--no-default-features",
        "--features",
        `kiki-tools/${feature}`,
      ]),
      [feature],
    );
});

test("a changed main source cannot silently extend the approved GUI exclusion", () => {
  const directory = mkdtempSync(resolve(tmpdir(), "kiki-gui-scope-"));
  try {
    const context = clone();
    for (const file of [
      "crates/kiki-desktop/src/main.rs",
      "crates/kiki-desktop/src/native_media.rs",
    ]) {
      const target = resolve(directory, file);
      mkdirSync(resolve(target, ".."), { recursive: true });
      const bytes = readFileSync(
        resolve(context.metadata.workspace_root, file),
      );
      writeFileSync(
        target,
        file.endsWith("main.rs")
          ? `${bytes}\n#[cfg(target_os = "linux")] fn unreviewed_behavior() {}\n`
          : bytes,
      );
    }
    context.metadata.workspace_root = directory;
    assert.throws(
      () =>
        validateOwnership(context.manifest, context.metadata, context.sources),
      /Changed excluded Linux GUI source/,
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
