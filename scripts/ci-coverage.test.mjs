import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  collectWorkspaceFeatures,
  discoverOrdinaryRust,
  loadCoverage,
  ORDINARY_RUST_PACKAGES,
  validateAppleBuild,
  validateAppleLane,
  validateCoveragePolicy,
  validateDesktopExecution,
  validateOrdinaryRust,
} from "./ci-coverage.mjs";

const baseline = loadCoverage();
const clone = () => structuredClone(baseline);
const checkout = "a".repeat(40);
const fixture = JSON.parse(
  readFileSync(
    new URL("./fixtures/apple-desktop-coverage.json", import.meta.url),
  ),
);
test("active policy has no historical names, source pins, receipts or global assignment ledger", () => {
  assert.deepEqual(Object.keys(baseline.manifest).sort(), [
    "appleLane",
    "version",
  ]);
  assert.deepEqual(validateCoveragePolicy(baseline), { policy: "valid" });
  for (const b of baseline.manifest.appleLane.builds)
    assert(!Object.hasOwn(b, "resolvedWorkspaceFeatures"));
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
    const policyRecords = [
      ...b.outputs.map((o) => ({
        ...o,
        features: b.workspaceFeatures[o.package],
      })),
    ];
    for (const [name, features] of Object.entries(b.workspaceFeatures)) {
      if (b.outputs.some((o) => o.package === name)) continue;
      const p = context.metadata.packages.find((p) => p.name === name);
      const t = p.targets.find((t) => t.kind.includes("lib"));
      policyRecords.push({
        package: name,
        kind: t.kind,
        name: t.name,
        context: "build",
        features,
      });
    }
    const records = policyRecords.map((r) => ({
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
    desktop: null,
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
  const desktopReceipt = actual.builds.find((b) => b.id === "desktopTests");
  const messages = desktopReceipt.compilerMessages;
  const pkg = context.metadata.packages.find((p) => p.name === "kiki-desktop");
  const target = pkg.targets.find((t) => t.kind.includes("bin"));
  actual.desktop = {
    checkout,
    target: desktopReceipt.target,
    packages: desktopReceipt.packages,
    defaultFeatures: desktopReceipt.defaultFeatures,
    enabledFeatures: [],
    profile: "test",
    cargoTargets: [
      {
        package: pkg.name,
        name: target.name,
        kind: target.kind,
        test: target.test,
        doctest: target.doctest,
        requiredFeatures: target["required-features"] ?? [],
      },
    ],
    resolvedWorkspaceFeatures: collectWorkspaceFeatures(
      messages,
      context.metadata,
    ),
    suites: [
      {
        obligation: "apple-macos-desktop-tests",
        kind: "rust-tests",
        inventory: fixture.inventory,
        outcomes: fixture.outcomes,
        listing: fixture.listing,
        output: fixture.output,
      },
    ],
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
    validateDesktopExecution(context, actual.desktop, checkout).laneQualified,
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

test("Apple compile receipts reject changed selection, missing outputs and unfinished/mixed compiler streams", () => {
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
function cliRuntimeFeatures(args = []) {
  const output = execFileSync(
    "cargo",
    [
      "tree",
      "--locked",
      "--offline",
      "--target",
      "x86_64-unknown-linux-gnu",
      "-p",
      "kiki-cli",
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
  assert(lines.length, "Missing actual CLI runtime dependency");
  return [
    ...new Set(
      lines.flatMap((l) => l.split("|")[1].split(",").filter(Boolean)),
    ),
  ].sort();
}
test("CLI defaults retain runtime hardware capabilities while no-default selection disables them transitively", () => {
  const hardware = ["audio-hardware", "gamepad", "vosk-recognition"];
  assert.deepEqual(cliRuntimeFeatures(), hardware);
  assert.deepEqual(cliRuntimeFeatures(["--no-default-features"]), []);
  for (const feature of hardware)
    assert.deepEqual(
      cliRuntimeFeatures([
        "--no-default-features",
        "--features",
        `kiki-cli/${feature}`,
      ]),
      [feature],
    );
});

test("standalone portable Tools excludes Runtime, VR and wgpu from normal and dev dependencies", () => {
  for (const args of [[], ["--no-default-features"]]) {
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
        "normal,dev",
        "--prefix",
        "none",
        "--format",
        "{p}",
        ...args,
      ],
      { encoding: "utf8" },
    );
    assert.match(output, /^kiki-tools /m);
    assert.doesNotMatch(
      output,
      /^(?:kiki-runtime|kiki-vr(?:-compositor)?|wgpu(?:-[^ ]*)?) /m,
    );
  }
});

function ordinaryFixture(extra = false) {
  const packages = ORDINARY_RUST_PACKAGES.map((name) => ({
    id: `fixture:${name}`,
    name,
    features: { default: [] },
    targets: [
      {
        name: name.replaceAll("-", "_"),
        kind: ["lib"],
        test: true,
        doctest: true,
      },
    ],
  }));
  if (extra)
    packages[0].targets.push({
      name: "new_integration",
      kind: ["test"],
      test: true,
      doctest: false,
    });
  const context = {
    metadata: { packages, workspace_members: packages.map((p) => p.id) },
  };
  const records = packages.flatMap((p) =>
    p.targets.map((target) => ({
      reason: "compiler-artifact",
      package_id: p.id,
      target,
      profile: { test: true },
      features: ["default"],
      executable: `/fixture/${p.name}/${target.name}`,
    })),
  );
  const tests = new Map(
    records.map((r) => [
      r.executable,
      ["current::case", "current::newly_added"],
    ]),
  );
  const build = (rows = records, success = true) =>
    [...rows, { reason: "build-finished", success }]
      .map((r) => JSON.stringify(r))
      .join("\n");
  const list = (path) =>
    `${tests
      .get(path)
      .map((n) => `${n}: test`)
      .join("\n")}\n${tests.get(path).length} tests, 0 benchmarks\n`;
  const fingerprint = () => "f".repeat(64);
  const discovery = discoverOrdinaryRust(context, build(), list, fingerprint);
  const output = () =>
    build() +
    "\n" +
    records
      .map(
        (r) =>
          `Running \`${r.executable}\`\n` +
          tests
            .get(r.executable)
            .map((n) => `test ${n} ... ok`)
            .join("\n") +
          `\ntest result: ok. ${tests.get(r.executable).length} passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n`,
      )
      .join("\n") +
    packages
      .map(
        (p) =>
          `Doc-tests ${p.targets[0].name}\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;\n`,
      )
      .join("\n");
  return {
    context,
    records,
    build,
    tests,
    list,
    fingerprint,
    discovery,
    output,
  };
}
test("ordinary current targets and independently discovered new tests need no historical manifest", async () => {
  const f = ordinaryFixture(true);
  assert.deepEqual(
    await validateOrdinaryRust(
      f.context,
      f.output(),
      f.discovery,
      f.fingerprint,
    ),
    { targets: 5, tests: 10 },
  );
  assert(!Object.hasOwn(f.context, "manifest"));
});
for (const [name, change] of [
  ["missing discovery", (f) => f.discovery.pop()],
  ["duplicate discovery", (f) => f.discovery.push(f.discovery[0])],
  ["wrong executable", (f) => (f.discovery[0].executable += "-different")],
  [
    "changed binary",
    (f) => {
      f.fingerprint = () => "e".repeat(64);
    },
  ],
  [
    "missing actual outcome",
    (f) => {
      const output = f.output();
      f.output = () => output.replace("test current::newly_added ... ok", "");
    },
  ],
  [
    "failed outcome",
    (f) => {
      const output = f.output();
      f.output = () => output.replace("... ok", "... FAILED");
    },
  ],
  [
    "ignored result",
    (f) => {
      const output = f.output();
      f.output = () => output.replace("... ok", "... ignored");
    },
  ],
  [
    "unexpected outcome",
    (f) => {
      const output = f.output();
      f.output = () =>
        output.replace("test current::newly_added", "test unknown::member");
    },
  ],
  [
    "missing harness execution",
    (f) => {
      const output = f.output();
      f.output = () =>
        output.replace("Running `/fixture/kiki-api/kiki_api`", "");
    },
  ],
  [
    "missing doctests",
    (f) => {
      const output = f.output();
      f.output = () => output.replace("Doc-tests kiki_api", "");
    },
  ],
  [
    "missing default features",
    (f) => {
      f.records[0].features = [];
    },
  ],
  ["missing compiler target", (f) => f.records.pop()],
  ["duplicate compiler target", (f) => f.records.push(f.records[0])],
])
  test(`ordinary execution rejects ${name}`, async () => {
    const f = ordinaryFixture();
    change(f);
    await assert.rejects(
      validateOrdinaryRust(f.context, f.output(), f.discovery, f.fingerprint),
    );
  });
test("discovery rejects missing compiler targets, incomplete builds, duplicate/empty listings and changing binary", () => {
  const f = ordinaryFixture();
  for (const output of [f.build(f.records.slice(1)), f.build(f.records, false)])
    assert.throws(() =>
      discoverOrdinaryRust(f.context, output, f.list, f.fingerprint),
    );
  for (const text of [
    "0 tests, 0 benchmarks\n",
    "one: test\none: test\n2 tests, 0 benchmarks\n",
  ])
    assert.throws(() =>
      discoverOrdinaryRust(f.context, f.build(), () => text, f.fingerprint),
    );
  let count = 0;
  assert.throws(() =>
    discoverOrdinaryRust(f.context, f.build(), f.list, () =>
      String(count++).repeat(64),
    ),
  );
});
