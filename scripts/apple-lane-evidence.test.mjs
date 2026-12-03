import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import evidence from "./apple-build-evidence.cjs";
import {
  desktopTestBuildArgs,
  validateDesktopCoverage,
} from "./apple-coverage.mjs";
import {
  appleBuildReceipt,
  assembleAppleEvidence,
} from "./apple-lane-evidence.mjs";
import { loadCoverage, validateAppleLane } from "./ci-coverage.mjs";

const fixture = JSON.parse(
  readFileSync(
    new URL("./fixtures/apple-desktop-coverage.json", import.meta.url),
  ),
);
const journey = JSON.parse(
  readFileSync(
    new URL("./fixtures/apple-journey-output.json", import.meta.url),
  ),
);
const checkout = "a".repeat(40),
  host = "aarch64-apple-darwin";
const result = () => ({ code: 0, signal: null, ownedGroupAbsent: true });
// Synthetic compiler variants exercise the producer-to-real-guard boundary.
// They never serve as expected production selections or native qualification.
function inputs() {
  const context = loadCoverage();
  const desktop = context.metadata.packages.find(
    (p) => p.name === "kiki-desktop",
  );
  const tauri = {
    id: "registry+synthetic#tauri@2.12.0",
    name: "tauri",
    version: "2.12.0",
    features: { "custom-protocol": [] },
    targets: [{ name: "tauri", kind: ["lib"] }],
  };
  context.dependencyMetadata = {
    ...context.metadata,
    packages: [...context.metadata.packages, tauri],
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
  const files = new Map();
  const report = {
    checkout,
    rustHost: host,
    buildCaptures: {},
    steps: [],
    journeys: [],
    lifecycles: [],
  };
  const base = structuredClone(fixture.compilerArtifacts);
  function bin(pkg, name, features) {
    return {
      package: pkg,
      target: { name, kind: ["bin"] },
      profile: { test: false },
      features,
      executable: true,
    };
  }
  function make(id, command, variants, scope = id, dependency = false) {
    const artifacts = variants.map((a) => ({
      reason: "compiler-artifact",
      package_id: context.metadata.packages.find((p) => p.name === a.package)
        .id,
      target: a.target,
      profile: { ...a.profile, opt_level: "0" },
      features: a.features,
      filenames: [`/synthetic/${scope}/${a.target.name}`],
      executable: a.executable ? `/synthetic/${scope}/${a.target.name}` : null,
    }));
    if (dependency)
      artifacts.push({
        reason: "compiler-artifact",
        package_id: tauri.id,
        target: { name: "tauri", kind: ["lib"] },
        profile: { test: false, opt_level: "0" },
        features: ["custom-protocol"],
        filenames: [`/synthetic/${scope}/libtauri.rlib`],
        executable: null,
      });
    const compilerMessages = [
      ...artifacts,
      { reason: "build-finished", success: true },
    ]
      .map((a) => JSON.stringify(a))
      .join("\n");
    const file = `${scope}.capture`;
    const capture = {
      invocation: {
        checkout,
        host,
        cwd: context.metadata.workspace_root,
        command,
      },
      processResult: { code: 0, signal: null },
      compilerMessages,
    };
    files.set(file, capture);
    return { file, capture };
  }
  function primary(id, command, variants, dep = false) {
    const captured = make(id, command, variants, id, dep);
    report.steps.push({ name: id, command, success: true, result: result() });
    report.buildCaptures[id] = { file: captured.file, step: id };
    return captured;
  }
  const dt = primary("desktopTests", ["cargo", ...desktopTestBuildArgs], base);
  report.desktopCoverage = validateDesktopCoverage(
    context,
    {
      args: desktopTestBuildArgs,
      compilerMessages: dt.capture.compilerMessages,
      checkout,
      inventory: fixture.inventory,
      outcomes: fixture.outcomes,
      listing: fixture.listing,
      output: fixture.output,
    },
    checkout,
  );
  const defaultDesktop = base.map((a) =>
    a.package === "kiki-desktop"
      ? {
          ...a,
          profile: { test: false },
          features: ["default", "vosk-recognition"],
        }
      : a.package === "kiki-desktop-app"
        ? { ...a, features: ["vosk-recognition"] }
        : a,
  );
  primary(
    "macosApp",
    [
      "npm",
      "run",
      "--prefix",
      "desktop",
      "bundle:macos",
      "--",
      "--debug",
      "--bundles",
      "app",
      "--no-sign",
      "--",
      "--locked",
      "--message-format=json",
    ],
    defaultDesktop,
    true,
  );
  const joint = structuredClone(base).filter(
    (a) =>
      ![
        "kiki-desktop",
        "kiki-desktop-app",
        "kiki-tools",
        "kiki-vr",
        "kiki-vr-compositor",
      ].includes(a.package),
  );
  for (const a of joint)
    if (a.package === "kiki-runtime")
      a.features = a.features.filter((f) => f !== "default");
  joint.push(
    bin("kiki-headless", "kiki-headless", [
      "audio-hardware",
      "default",
      "gamepad",
      "vosk-recognition",
    ]),
    bin("kiki-cli", "kiki-cli", [
      "audio-hardware",
      "default",
      "gamepad",
      "scenario-yaml",
      "vosk-recognition",
    ]),
  );
  primary(
    "cliHeadless",
    [
      "cargo",
      "build",
      "--locked",
      "-p",
      "kiki-cli",
      "--bin",
      "kiki-cli",
      "-p",
      "kiki-headless",
      "--bin",
      "kiki-headless",
      "--message-format=json",
    ],
    joint,
  );
  const ios = base.filter(
    (a) =>
      (a.package === "kiki-desktop" && !a.target.kind.includes("bin")) ||
      a.package === "kiki-desktop-contracts",
  );
  primary(
    "iosLibrary",
    [
      "cargo",
      "test",
      "--locked",
      "-p",
      "kiki-desktop",
      "--lib",
      "--target",
      "aarch64-apple-ios-sim",
      "--no-default-features",
      "--no-run",
      "--message-format=json",
    ],
    ios.map((a) => ({
      ...a,
      profile: {
        test:
          a.package === "kiki-desktop" &&
          !a.target.kind.includes("custom-build"),
      },
      executable:
        a.package === "kiki-desktop" && !a.target.kind.includes("custom-build"),
      features:
        a.package === "kiki-desktop-contracts" ? ["typegen"] : a.features,
    })),
  );
  primary(
    "iosApp",
    [
      "npm",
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
    ios.map((a) => ({
      ...a,
      features:
        a.package === "kiki-desktop"
          ? ["default", "vosk-recognition"]
          : a.features,
    })),
    true,
  );
  const simulation = base
    .filter(
      (a) =>
        ![
          "kiki-desktop",
          "kiki-desktop-app",
          "kiki-tools",
          "kiki-vr",
          "kiki-vr-compositor",
        ].includes(a.package),
    )
    .map((a) =>
      ["kiki-runtime", "kiki-speech"].includes(a.package)
        ? { ...a, features: [] }
        : a,
    );
  simulation.push(bin("kiki-headless", "kiki-headless", []));
  for (const transport of ["local", "protected"]) {
    const worker = make(
      "journeyWorker",
      [
        "cargo",
        "test",
        "-p",
        "kiki-desktop",
        "--bin",
        "kiki-desktop",
        "--no-default-features",
        "--no-run",
        "--locked",
        "--message-format=json",
      ],
      base,
      `${transport}/worker`,
    );
    worker.capture.selectedExecutable = `/synthetic/${transport}/worker/kiki-desktop`;
    const sim = make(
      "journeySimulation",
      [
        "cargo",
        "build",
        "-p",
        "kiki-headless",
        "--no-default-features",
        "--locked",
        "--message-format=json",
      ],
      simulation,
      `${transport}/simulation`,
    );
    sim.capture.selectedExecutable = `/synthetic/${transport}/simulation/kiki-headless`;
    const command = [
      "npm",
      "run",
      transport === "local"
        ? "test:v3-offline-local"
        : "test:v3-offline-protected",
    ];
    report.steps.push({
      name: transport,
      command,
      success: true,
      result: result(),
    });
    report.journeys.push({
      transport,
      step: transport,
      checkout,
      command,
      phases: evidence.captureJourneyPhases(journey.stdout),
      buildCaptures: [worker.file, sim.file],
      success: true,
    });
  }
  report.steps.push({
    name: "macos-rio-sidecar",
    success: true,
    result: result(),
  });
  report.steps.push({
    name: "native-lifecycle",
    success: true,
    result: result(),
  });
  for (const [name, executable] of [
    ["kiki-cli", "/synthetic/cliHeadless/kiki-cli"],
    ["kiki-headless", "/synthetic/cliHeadless/kiki-headless"],
    ["macos-app", "/synthetic/Kiki.app/Contents/MacOS/kiki-desktop"],
  ])
    report.lifecycles.push({
      name,
      executable,
      success: true,
      authenticatedReadiness: true,
      health: { status: "ok", uptime_seconds: 1, ready: false },
      exit: { code: 0, signal: null },
      cleanup:
        "Owned process group absent; private data retained for diagnostics",
      finishedAt: "2026-10-30T00:00:00Z",
    });
  const assemble = () =>
    assembleAppleEvidence(context, report, checkout, (file) => files.get(file));
  const check = () => validateAppleLane(context, assemble(), checkout);
  return { context, report, files, assemble, check };
}

test("independent invocation/compiler normalization reaches the real full API only with all synthetic roles", () => {
  const f = inputs();
  const actual = f.assemble();
  assert.deepEqual(f.check(), { lane: "apple-native", laneQualified: true });
  assert.equal(f.report.desktopCoverage.guard.laneQualified, false);
  assert.deepEqual(
    actual.builds.find((b) => b.id === "macosApp").dependencyFeatures,
    [{ package: "tauri", version: "2.12.0", feature: "custom-protocol" }],
  );
  assert.equal(actual.journeys[0].simulation.defaultFeatures, false);
  assert.equal(
    actual.lifecycles.find((l) => l.product === "macos-app").compiledExecutable,
    "/synthetic/macosApp/kiki-desktop",
  );
});
test("Apple qualification rejects an omitted or failed packaged Rio smoke", () => {
  const missing = inputs();
  missing.report.steps = missing.report.steps.filter(
    (step) => step.name !== "macos-rio-sidecar",
  );
  assert.throws(missing.check, /Owned step did not succeed: macos-rio-sidecar/);

  const failed = inputs();
  failed.report.steps.find(
    (step) => step.name === "macos-rio-sidecar",
  ).success = false;
  assert.throws(failed.check, /Owned step did not succeed: macos-rio-sidecar/);
});

for (const [name, mutate] of [
  [
    "stale checkout",
    (f) => {
      f.files.get("iosApp.capture").invocation.checkout = "b".repeat(40);
    },
  ],
  [
    "missing primary",
    (f) => {
      delete f.report.buildCaptures.iosApp;
    },
  ],
  [
    "unknown cleanup",
    (f) => {
      f.report.steps.find(
        (s) => s.name === "protected",
      ).result.ownedGroupAbsent = false;
    },
  ],
  [
    "wrong full command",
    (f) => {
      f.report.journeys[0].command.push("--general-only");
      f.report.steps.find((s) => s.name === "local").command = [
        ...f.report.journeys[0].command,
      ];
    },
  ],
  [
    "same count wrong phase",
    (f) => {
      f.report.journeys[0].phases[0].name = "unknown";
    },
  ],
  [
    "failed lifecycle",
    (f) => {
      f.report.lifecycles[0].authenticatedReadiness = false;
    },
  ],
  [
    "wrong actual peer",
    (f) => {
      f.files.get("protected/worker.capture").selectedExecutable =
        "/wrong/peer";
    },
  ],
  [
    "default headless substituted for simulation",
    (f) => {
      f.files.get("protected/simulation.capture").invocation.command =
        f.files.get("cliHeadless.capture").invocation.command;
    },
  ],
  [
    "missing locked dependency metadata",
    (f) => {
      delete f.context.dependencyMetadata;
    },
  ],
])
  test(`real API rejects producer evidence: ${name}`, () => {
    const f = inputs();
    mutate(f);
    assert.throws(f.check);
  });
test("wrapper intent cannot fake actual injected dependency compilation", () => {
  const f = inputs();
  const c = f.files.get("iosApp.capture");
  c.compilerMessages = c.compilerMessages
    .split("\n")
    .map((line) => {
      const m = JSON.parse(line);
      if (m.package_id?.includes("tauri@")) m.features = [];
      return JSON.stringify(m);
    })
    .join("\n");
  assert.throws(
    () => appleBuildReceipt(f.context, "iosApp", c, result()),
    /injected feature/,
  );
});
test("workload cannot set completed before calling and accepting the shared full aggregate", () => {
  const source = readFileSync(
    new URL("./apple-qualification.mjs", import.meta.url),
    "utf8",
  );
  assert(
    source.indexOf("report.appleCoverage = validateAppleLane(") <
      source.indexOf("report.completed = true"),
  );
  assert(
    source.includes(
      "report.laneQualified = report.appleCoverage.laneQualified",
    ),
  );
});
