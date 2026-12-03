import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { stripVTControlCharacters } from "node:util";
import {
  LIBTEST_LIST_ARGS,
  parseInventory,
  parseOutcomes,
} from "./libtest-results.mjs";

const LANE_TARGETS = {
  "apple-native": ["aarch64-apple-darwin", "aarch64-apple-ios-sim"],
};
const sha = (v) =>
  typeof v === "string" && /^[a-f0-9]{40}$/.test(v) && !/^0+$/.test(v);
const hash = (v) => typeof v === "string" && /^[a-f0-9]{64}$/.test(v);
function text(v) {
  assert(
    typeof v === "string" && v.trim() === v && v.length > 0,
    "Expected nonempty text",
  );
}
function keys(v, names) {
  assert(v && typeof v === "object" && !Array.isArray(v), "Expected object");
  assert.deepEqual(
    Object.keys(v).sort(),
    [...names].sort(),
    "Unknown or missing keys",
  );
}
function unique(values, label = "identities") {
  assert(Array.isArray(values), `Invalid ${label}`);
  assert.equal(new Set(values).size, values.length, `Duplicate ${label}`);
}
function strings(values, nonempty = false) {
  unique(values);
  if (nonempty) assert(values.length, "Empty required selection");
  values.forEach(text);
}
const sorted = (v) => [...v].sort();
const targetKey = (v) => `${v.package}/${sorted(v.kind).join("+")}/${v.name}`;
const featureKey = (v) => `${targetKey(v)}/${v.context}`;
export function collectWorkspaceFeatures(messages, metadata) {
  const packages = new Map(
    metadata.packages
      .filter((p) => metadata.workspace_members.includes(p.id))
      .map((p) => [p.id, p.name]),
  );
  const records = new Map();
  for (const line of messages.split(/\r?\n/).filter(Boolean)) {
    const a = JSON.parse(line);
    if (a.reason !== "compiler-artifact" || !packages.has(a.package_id))
      continue;
    assert.equal(typeof a.profile.test, "boolean");
    strings(a.features);
    const r = {
      package: packages.get(a.package_id),
      kind: a.target.kind,
      name: a.target.name,
      context: a.profile.test ? "test" : "build",
      features: sorted(a.features),
    };
    const key = featureKey(r);
    if (records.has(key))
      assert.deepEqual(
        records.get(key),
        r,
        "Conflicting compiler feature contexts",
      );
    records.set(key, r);
  }
  assert(records.size > 0, "No workspace compiler artifacts");
  return [...records.values()].sort((a, b) =>
    featureKey(a).localeCompare(featureKey(b)),
  );
}

export const APPLE_NATIVE_FAMILIES = [
  "client_transport::tests::",
  "native_media::tests::",
  "media_policy::tests::",
  "native_client::tests::",
];
export const APPLE_IGNORED = {
  "client::tests::local_connect_and_recover_leave_the_former_voice_socket_idle":
    "Manual macOS lifecycle coverage requiring an idle account without a managed Rio",
  "client_transport::owned_general_discards_capture_when_launch_retires_during_begin":
    "Frontend sidecar integration coverage requiring a staged Frontend test executable and matching Go sidecar",
  "frontend_rio::cli::tests::cli_preview_cancel_confirm_and_replacement":
    "Managed CLI integration coverage requiring a built deterministic CLI and an unused same-user endpoint",
  "frontend_rio::foreground::tests::general_recovery_reuses_the_child_after_device_selection_and_disconnect":
    "Frontend sidecar integration coverage requiring a staged Frontend test executable and matching Go sidecar",
  "client_transport::client_transport_offline_peer_driver::offline_native_peer_driver":
    "Executed as an owned child by both full offline journeys",
  "client_transport::client_transport_live_training_driver::live_desktop_training_driver":
    "Live cloud/physical CPAL qualification; outside offline CI, revisit with device qualification",
};
export function validateNativeOutcomes(inventory, ignored, output) {
  strings(inventory, true);
  strings(ignored);
  for (const family of APPLE_NATIVE_FAMILIES)
    assert(
      inventory.some((name) => name.startsWith(family)),
      `Missing native family ${family}`,
    );
  for (const name of ignored) {
    assert(Object.hasOwn(APPLE_IGNORED, name), `Unowned ignored test ${name}`);
    assert(inventory.includes(name), "Unknown ignored identity");
  }
  const outcomes = parseOutcomes(output, inventory);
  for (const name of inventory)
    assert.equal(
      outcomes[name],
      ignored.includes(name) ? "ignored" : "ok",
      `Test ${name} did not execute successfully`,
    );
  return outcomes;
}
export function validateCoveragePolicy(context) {
  keys(context.manifest, ["version", "appleLane"]);
  assert.equal(context.manifest.version, 3, "Unknown coverage policy version");
  validateApplePolicy(context.manifest.appleLane, context.metadata);
  return { policy: "valid" };
}
export function validateDesktopExecution(context, actual, expectedCheckout) {
  validateCoveragePolicy(context);
  assert(sha(expectedCheckout), "Independent expected checkout required");
  keys(actual, [
    "checkout",
    "target",
    "packages",
    "defaultFeatures",
    "enabledFeatures",
    "profile",
    "cargoTargets",
    "resolvedWorkspaceFeatures",
    "suites",
  ]);
  assert.equal(actual.checkout, expectedCheckout, "Changed source checkout");
  const build = context.manifest.appleLane.builds.find(
    (b) => b.id === "desktopTests",
  );
  for (const k of [
    "target",
    "packages",
    "defaultFeatures",
    "enabledFeatures",
    "profile",
  ])
    assert.deepEqual(actual[k], build[k], `Changed configuration: ${k}`);
  const pkg = context.metadata.packages.find((p) => p.name === "kiki-desktop");
  const target = pkg.targets.find(
    (t) => t.name === "kiki-desktop" && t.kind.includes("bin"),
  );
  assert.deepEqual(
    actual.cargoTargets,
    [
      {
        package: pkg.name,
        kind: target.kind,
        name: target.name,
        test: target.test,
        doctest: target.doctest,
        requiredFeatures: target["required-features"] ?? [],
      },
    ],
    "Changed Cargo target policy",
  );
  assert(target.test, "Desktop target no longer selects tests");
  unique(actual.resolvedWorkspaceFeatures.map(featureKey));
  for (const r of actual.resolvedWorkspaceFeatures)
    assert.deepEqual(
      sorted(r.features),
      build.workspaceFeatures[r.package],
      "Changed desktop compiler features",
    );
  assert.deepEqual(
    sorted([
      ...new Set(actual.resolvedWorkspaceFeatures.map((r) => r.package)),
    ]),
    sorted(Object.keys(build.workspaceFeatures)),
    "Missing desktop compiler context",
  );
  assert.equal(actual.suites.length, 1, "Missing desktop suite");
  const suite = actual.suites[0];
  keys(suite, [
    "obligation",
    "kind",
    "inventory",
    "outcomes",
    "listing",
    "output",
  ]);
  assert.equal(suite.obligation, "apple-macos-desktop-tests");
  assert.equal(suite.kind, "rust-tests");
  const inventory = parseInventory(suite.listing);
  assert.deepEqual(
    suite.inventory,
    inventory,
    "Changed independent desktop listing",
  );
  const ignored = Object.keys(suite.outcomes).filter(
    (name) => suite.outcomes[name] === "ignored",
  );
  const outcomes = validateNativeOutcomes(inventory, ignored, suite.output);
  assert.deepEqual(
    Object.entries(suite.outcomes).sort(),
    Object.entries(outcomes).sort(),
    "Incomplete desktop outcomes",
  );
  return {
    configuration: "apple-macos-desktop-tests",
    execution: "valid",
    laneQualified: false,
  };
}
// Selection expectations below come from locked source/metadata, not the run
// being judged. Compiler receipts prove a matching build; they do not prove
// execution. Full lane qualification additionally requires every runtime role.
function validateApplePolicy(policy, metadata) {
  keys(policy, ["builds", "primaryBuilds", "journeys", "phases", "lifecycles"]);
  const primary = [
    "desktopTests",
    "macosApp",
    "cliHeadless",
    "iosLibrary",
    "iosApp",
  ];
  strings(policy.primaryBuilds, true);
  assert.deepEqual(
    sorted(policy.primaryBuilds),
    sorted(primary),
    "Missing primary Apple build role",
  );
  unique(
    policy.builds.map((b) => b.id),
    "Apple build roles",
  );
  assert.deepEqual(
    sorted(policy.builds.map((b) => b.id)),
    sorted([...primary, "journeyWorker", "journeySimulation"]),
    "Missing Apple build selection",
  );
  const packages = new Map(
    metadata.packages
      .filter((p) => metadata.workspace_members.includes(p.id))
      .map((p) => [p.name, p]),
  );
  const declarations = new Set(
    [...packages.values()].flatMap((p) =>
      p.targets.map((t) => targetKey({ package: p.name, ...t })),
    ),
  );
  for (const b of policy.builds) {
    keys(b, [
      "id",
      "command",
      "targetMode",
      "target",
      "packages",
      "defaultFeatures",
      "enabledFeatures",
      "profile",
      "dependencyFeatures",
      "workspaceFeatures",
      "outputs",
    ]);
    argv(b.command);
    assert(["host", "explicit", "tauri"].includes(b.targetMode));
    assert(LANE_TARGETS["apple-native"].includes(b.target));
    strings(b.packages, true);
    for (const name of b.packages)
      assert(packages.has(name), "Unknown selected Apple package");
    assert.equal(typeof b.defaultFeatures, "boolean");
    strings(b.enabledFeatures);
    for (const f of b.enabledFeatures) {
      const [name, feature, extra] = f.split("/");
      assert(
        !extra && packages.get(name)?.features[feature],
        "Unknown workspace feature selection",
      );
    }
    assert(["test", "dev"].includes(b.profile));
    unique(
      b.dependencyFeatures.map((f) => `${f.package}/${f.version}/${f.feature}`),
    );
    for (const f of b.dependencyFeatures) {
      keys(f, ["package", "version", "feature"]);
      Object.values(f).forEach(text);
      assert(
        !packages.has(f.package),
        "Dependency feature is not a workspace flag",
      );
    }
    assert(b.workspaceFeatures && typeof b.workspaceFeatures === "object");
    assert(
      Object.keys(b.workspaceFeatures).length,
      "Empty Apple feature policy",
    );
    for (const [name, features] of Object.entries(b.workspaceFeatures)) {
      assert(packages.has(name), "Unknown Apple feature package");
      strings(features);
      for (const feature of features)
        assert(
          Object.hasOwn(packages.get(name).features, feature),
          "Undeclared Apple compiler feature",
        );
    }
    assert(
      Array.isArray(b.outputs) && b.outputs.length,
      "Empty Apple output selection",
    );
    unique(b.outputs.map(featureKey));
    for (const r of b.outputs) {
      keys(r, ["package", "kind", "name", "context"]);
      assert(declarations.has(targetKey(r)), "Unknown Apple compiler target");
      assert(["test", "build"].includes(r.context));
      assert(b.packages.includes(r.package), "Output outside selected package");
    }
  }
  unique(policy.journeys.map((j) => j.transport));
  assert.deepEqual(sorted(policy.journeys.map((j) => j.transport)), [
    "local",
    "protected",
  ]);
  for (const j of policy.journeys) {
    keys(j, ["transport", "command"]);
    argv(j.command);
  }
  strings(policy.phases, true);
  assert.equal(
    policy.phases.length,
    2,
    "Require native playback and supplemental service outcomes",
  );
  unique(policy.lifecycles.map((l) => l.product));
  assert.deepEqual(sorted(policy.lifecycles.map((l) => l.product)), [
    "kiki-cli",
    "kiki-headless",
    "macos-app",
  ]);
  for (const l of policy.lifecycles) {
    keys(l, ["product", "build", "package", "target"]);
    assert(
      policy.builds
        .find((b) => b.id === l.build)
        ?.outputs.some(
          (o) =>
            o.package === l.package &&
            o.name === l.target &&
            o.context === "build",
        ),
      "Lifecycle lacks actual product build selection",
    );
  }
}

function argv(values) {
  assert(Array.isArray(values) && values.length, "Missing actual invocation");
  values.forEach(text);
}
function completed(result) {
  keys(result, ["code", "signal", "ownedGroupAbsent"]);
  assert.equal(result.code, 0, "Owned command failed");
  assert.equal(result.signal, null, "Owned command signaled");
  assert.equal(result.ownedGroupAbsent, true, "Owned cleanup incomplete");
}
function sameFeatures(actual, expected) {
  const order = (rs) =>
    rs
      .map((r) => ({ ...r, features: sorted(r.features) }))
      .sort((a, b) => featureKey(a).localeCompare(featureKey(b)));
  assert.deepEqual(
    order(actual),
    order(expected),
    "Changed Apple compiler features/contexts",
  );
}
function appleContext(context, expectedCheckout) {
  validateCoveragePolicy(context);
  assert(sha(expectedCheckout), "Independent expected checkout required");
  return context.manifest.appleLane;
}

export function validateAppleBuild(context, id, actual, expectedCheckout) {
  const policy = appleContext(context, expectedCheckout);
  return appleBuild(context, policy, id, actual, expectedCheckout);
}
function appleBuild(context, policy, id, actual, expectedCheckout, scope = id) {
  const b = policy.builds.find((v) => v.id === id);
  assert(b, "Unknown Apple build role");
  keys(actual, [
    "id",
    "scope",
    "checkout",
    "command",
    "targetMode",
    "host",
    "target",
    "packages",
    "defaultFeatures",
    "enabledFeatures",
    "profile",
    "dependencyFeatures",
    "compilerMessages",
    "result",
  ]);
  assert.equal(actual.id, id);
  assert.equal(actual.scope, scope, "Wrong build receipt scope");
  assert.equal(actual.checkout, expectedCheckout, "Changed source checkout");
  for (const key of [
    "command",
    "targetMode",
    "target",
    "packages",
    "defaultFeatures",
    "enabledFeatures",
    "profile",
    "dependencyFeatures",
  ])
    assert.deepEqual(actual[key], b[key], `Changed Apple selection: ${key}`);
  assert.equal(actual.host, "aarch64-apple-darwin", "Changed Apple build host");
  completed(actual.result);
  assert.equal(typeof actual.compilerMessages, "string");
  const messages = actual.compilerMessages
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const finished = messages.filter((m) => m.reason === "build-finished");
  assert.equal(finished.length, 1, "Missing or mixed compiler invocation");
  assert.equal(
    finished[0].success,
    true,
    "Compiler build did not finish successfully",
  );
  assert.equal(
    messages.at(-1)?.reason,
    "build-finished",
    "Truncated/mixed compiler receipt",
  );
  const workspaceRecords = collectWorkspaceFeatures(
    actual.compilerMessages,
    context.metadata,
  );
  unique(
    messages
      .filter(
        (m) =>
          m.reason === "compiler-artifact" &&
          context.metadata.workspace_members.includes(m.package_id),
      )
      .map(
        (m) =>
          `${m.package_id}/${m.target.kind.join("+")}/${m.target.name}/${m.profile.test}`,
      ),
    "compiler contexts",
  );
  for (const r of workspaceRecords)
    assert.deepEqual(
      sorted(r.features),
      b.workspaceFeatures[r.package],
      "Changed Apple compiler features",
    );
  assert.deepEqual(
    sorted([...new Set(workspaceRecords.map((r) => r.package))]),
    sorted(Object.keys(b.workspaceFeatures)),
    "Missing Apple workspace compilation",
  );
  const packageMap = new Map(context.metadata.packages.map((p) => [p.id, p]));
  const artifacts = messages.filter((m) => m.reason === "compiler-artifact");
  // Full locked dependency metadata is mandatory for injected dependency flags.
  if (b.dependencyFeatures.length) {
    const full = context.dependencyMetadata;
    assert(
      full?.resolve?.nodes && Array.isArray(full.packages),
      "Locked full dependency metadata required",
    );
    const fullPackages = new Map(full.packages.map((p) => [p.id, p]));
    const nodes = new Map(full.resolve.nodes.map((n) => [n.id, n]));
    const reachable = new Set();
    const visit = (id) => {
      if (reachable.has(id)) return;
      reachable.add(id);
      assert(nodes.has(id), "Incomplete locked dependency graph");
      for (const dep of nodes.get(id).deps) visit(dep.pkg);
    };
    for (const name of b.packages) {
      const p = context.metadata.packages.find(
        (p) =>
          p.name === name && context.metadata.workspace_members.includes(p.id),
      );
      assert(
        full.workspace_members.includes(p.id),
        "Changed locked workspace identity",
      );
      visit(p.id);
    }
    for (const f of b.dependencyFeatures) {
      const candidates = full.packages.filter(
        (p) =>
          p.name === f.package &&
          p.version === f.version &&
          reachable.has(p.id),
      );
      assert.equal(
        candidates.length,
        1,
        "Missing/ambiguous selected locked dependency",
      );
      const p = candidates[0];
      assert(
        Object.hasOwn(p.features, f.feature),
        "Undeclared dependency feature",
      );
      assert(
        artifacts.some(
          (a) =>
            a.package_id === p.id &&
            a.target.kind.includes("lib") &&
            a.features.includes(f.feature),
        ),
        "Selected dependency feature did not compile",
      );
    }
    for (const [id, p] of fullPackages) packageMap.set(id, p);
  }
  for (const a of artifacts) {
    assert(a.profile && typeof a.profile.test === "boolean");
    if (context.metadata.workspace_members.includes(a.package_id))
      assert.equal(
        a.profile.opt_level,
        "0",
        "Changed Apple compiler optimization profile",
      );
    strings(a.features);
    // No unknown workspace target can hide in the compiler context set.
    const p = packageMap.get(a.package_id);
    if (p)
      assert(
        p.targets.some(
          (t) =>
            t.name === a.target.name &&
            JSON.stringify(t.kind) === JSON.stringify(a.target.kind),
        ),
        "Unknown actual compiler target",
      );
  }
  const outputs = b.outputs.map((o) => {
    const candidates = artifacts.filter(
      (a) =>
        packageMap.get(a.package_id)?.name === o.package &&
        a.target.name === o.name &&
        JSON.stringify(a.target.kind) === JSON.stringify(o.kind) &&
        a.profile.test === (o.context === "test"),
    );
    assert.equal(
      candidates.length,
      1,
      "Missing/duplicate selected linked artifact",
    );
    const a = candidates[0];
    strings(a.filenames, true);
    if (o.kind.includes("bin") || o.context === "test") text(a.executable);
    else assert(a.executable === null || typeof a.executable === "string");
    return { ...o, filenames: a.filenames, executable: a.executable };
  });
  return { build: id, compilation: "valid", outputs, laneQualified: false };
}

export function validateAppleLane(context, actual, expectedCheckout) {
  const policy = appleContext(context, expectedCheckout);
  keys(actual, ["checkout", "desktop", "builds", "journeys", "lifecycles"]);
  assert.equal(actual.checkout, expectedCheckout, "Changed source checkout");
  validateDesktopExecution(context, actual.desktop, expectedCheckout);
  unique(
    actual.builds.map((b) => b.id),
    "actual primary builds",
  );
  assert.deepEqual(
    sorted(actual.builds.map((b) => b.id)),
    sorted(policy.primaryBuilds),
    "Missing Apple build receipt",
  );
  const builds = new Map(
    actual.builds.map((b) => [
      b.id,
      appleBuild(context, policy, b.id, b, expectedCheckout),
    ]),
  );
  sameFeatures(
    actual.desktop.resolvedWorkspaceFeatures,
    collectWorkspaceFeatures(
      actual.builds.find((b) => b.id === "desktopTests").compilerMessages,
      context.metadata,
    ),
  );
  unique(
    actual.journeys.map((j) => j.transport),
    "actual journeys",
  );
  assert.deepEqual(
    sorted(actual.journeys.map((j) => j.transport)),
    sorted(policy.journeys.map((j) => j.transport)),
    "Missing full Apple journey",
  );
  for (const j of actual.journeys) {
    keys(j, [
      "transport",
      "checkout",
      "command",
      "phases",
      "worker",
      "simulation",
      "workerExecutable",
      "simulationExecutable",
      "result",
    ]);
    assert.equal(j.checkout, expectedCheckout, "Changed journey checkout");
    assert.deepEqual(
      j.command,
      policy.journeys.find((v) => v.transport === j.transport).command,
      "Changed full journey command",
    );
    unique(
      j.phases.map((p) => p.name),
      "journey phase outcomes",
    );
    assert.deepEqual(
      sorted(j.phases.map((p) => p.name)),
      sorted(policy.phases),
      "Incomplete full journey membership",
    );
    for (const p of j.phases) {
      keys(p, ["name", "outcome"]);
      assert.equal(p.outcome, "ok", "Journey phase failed");
    }
    const worker = appleBuild(
      context,
      policy,
      "journeyWorker",
      j.worker,
      expectedCheckout,
      `${j.transport}/worker`,
    );
    const simulation = appleBuild(
      context,
      policy,
      "journeySimulation",
      j.simulation,
      expectedCheckout,
      `${j.transport}/simulation`,
    );
    assert.equal(
      j.workerExecutable,
      worker.outputs[0].executable,
      "Journey worker differs from built output",
    );
    assert.equal(
      j.simulationExecutable,
      simulation.outputs[0].executable,
      "Journey simulation differs from built output",
    );
    completed(j.result); // PASS text before finally is insufficient.
  }
  unique(
    actual.lifecycles.map((l) => l.product),
    "actual product lifecycles",
  );
  assert.deepEqual(
    sorted(actual.lifecycles.map((l) => l.product)),
    sorted(policy.lifecycles.map((l) => l.product)),
    "Missing Apple product lifecycle",
  );
  for (const l of actual.lifecycles) {
    keys(l, [
      "product",
      "checkout",
      "build",
      "compiledExecutable",
      "packagedExecutable",
      "record",
      "result",
    ]);
    const required = policy.lifecycles.find((p) => p.product === l.product);
    assert.equal(l.checkout, expectedCheckout, "Changed lifecycle checkout");
    assert.equal(l.build, required.build, "Wrong lifecycle build");
    const output = builds
      .get(l.build)
      .outputs.find(
        (o) => o.package === required.package && o.name === required.target,
      );
    assert.equal(
      l.compiledExecutable,
      output.executable,
      "Lifecycle product differs from built output",
    );
    const r = l.record;
    assert(r && typeof r === "object");
    assert.equal(r.name, l.product);
    if (l.product === "macos-app") {
      text(l.packagedExecutable);
      assert.equal(r.executable, l.packagedExecutable);
    } else {
      assert.equal(l.packagedExecutable, null);
      assert.equal(r.executable, output.executable);
    }
    assert.equal(r.success, true, "Product lifecycle failed");
    assert.equal(
      r.authenticatedReadiness,
      true,
      "Missing authenticated readiness",
    );
    assert.equal(r.health?.status, "ok", "Product health failed");
    assert(
      Number.isFinite(r.health.uptime_seconds) && r.health.uptime_seconds >= 0,
    );
    assert.deepEqual(
      r.exit,
      { code: 0, signal: null },
      "Abnormal product exit",
    );
    assert.equal(
      r.cleanup,
      "Owned process group absent; private data retained for diagnostics",
      "Unknown or inconsistent product cleanup",
    );
    text(r.finishedAt);
    assert(
      !r.operationError && !r.cleanupError,
      "Lifecycle operation/cleanup failed",
    );
    completed(l.result);
  }
  return { lane: "apple-native", laneQualified: true };
}

export function loadCoverage(root = process.cwd()) {
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      [
        "metadata",
        "--locked",
        "--offline",
        "--no-deps",
        "--format-version",
        "1",
      ],
      { cwd: root, encoding: "utf8" },
    ),
  );
  const manifest = JSON.parse(
    readFileSync(resolve(root, "scripts/ci-lanes.json"), "utf8"),
  );
  return { metadata, manifest };
}
export const ORDINARY_RUST_PACKAGES = [
  "kiki-api",
  "kiki-dcs",
  "kiki-test-util",
  "kiki-core",
];
function ordinaryCargo(context, output) {
  const lines = stripVTControlCharacters(output).split(/\r?\n/);
  const records = lines
    .filter((l) => l.startsWith('{"reason":'))
    .map((l) => JSON.parse(l));
  const finished = records.filter((r) => r.reason === "build-finished");
  assert(
    finished.length === 1 && finished[0].success,
    "Incomplete ordinary Rust build",
  );
  const packages = context.metadata.packages.filter((p) =>
    ORDINARY_RUST_PACKAGES.includes(p.name),
  );
  assert.equal(
    packages.length,
    ORDINARY_RUST_PACKAGES.length,
    "Missing ordinary Rust package",
  );
  const names = new Map(packages.map((p) => [p.id, p.name]));
  const expected = packages.flatMap((p) =>
    p.targets
      .filter(
        (t) => t.test && t.kind.some((k) => ["lib", "test", "bin"].includes(k)),
      )
      .map((t) => ({ package: p.name, ...t })),
  );
  const harnesses = records.filter(
    (r) => r.reason === "compiler-artifact" && r.profile.test,
  );
  assert(
    harnesses.every((h) => names.has(h.package_id)),
    "Unexpected ordinary test package",
  );
  assert.deepEqual(
    sorted(
      harnesses.map((h) =>
        targetKey({ package: names.get(h.package_id), ...h.target }),
      ),
    ),
    sorted(expected.map(targetKey)),
    "Missing/duplicate ordinary compiler harness",
  );
  for (const h of harnesses) {
    text(h.executable);
    const pkg = packages.find((p) => p.id === h.package_id);
    const target = pkg.targets.find(
      (t) =>
        t.name === h.target.name &&
        JSON.stringify(t.kind) === JSON.stringify(h.target.kind),
    );
    assert.deepEqual(
      h.target.requiredFeatures ?? h.target["required-features"] ?? [],
      target["required-features"] ?? [],
    );
    strings(h.features);
    for (const f of h.features)
      assert(
        Object.hasOwn(pkg.features, f),
        "Unknown ordinary compiler feature",
      );
    if (Object.hasOwn(pkg.features, "default"))
      assert(h.features.includes("default"), "Ordinary defaults not compiled");
  }
  return { lines, records, packages, names, harnesses };
}
const executableDigest = (path) =>
  createHash("sha256").update(readFileSync(path)).digest("hex");
// Discover before Cargo execution, using each current compiler-emitted binary.
// This is a current-job diagnostic, never a checked-in membership expectation.
export function discoverOrdinaryRust(
  context,
  output,
  list = (path) =>
    execFileSync(path, LIBTEST_LIST_ARGS, { encoding: "utf8", timeout: 30000 }),
  fingerprint = executableDigest,
) {
  const { harnesses, names } = ordinaryCargo(context, output);
  return harnesses.map((h) => {
    const sha256 = fingerprint(h.executable);
    const listing = list(h.executable);
    const inventory = parseInventory(listing);
    assert(inventory.length > 0, "Empty ordinary test target");
    assert.equal(
      fingerprint(h.executable),
      sha256,
      "Ordinary binary changed during discovery",
    );
    return {
      target: targetKey({ package: names.get(h.package_id), ...h.target }),
      executable: h.executable,
      sha256,
      listing,
    };
  });
}
export async function validateOrdinaryRust(
  context,
  output,
  discovery,
  fingerprint = executableDigest,
) {
  const { lines, packages, names, harnesses } = ordinaryCargo(context, output);
  assert(Array.isArray(discovery), "Independent ordinary discovery required");
  assert.deepEqual(
    sorted(discovery.map((d) => d.target)),
    sorted(
      harnesses.map((h) =>
        targetKey({ package: names.get(h.package_id), ...h.target }),
      ),
    ),
    "Missing/duplicate ordinary discovery",
  );
  const markers = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (line.startsWith("Running ")) {
      const found = harnesses.filter((h) => line.includes(h.executable));
      assert(found.length <= 1, "Ambiguous ordinary harness");
      if (found.length) markers.push({ index: i, harness: found[0] });
    } else if (line.startsWith("Doc-tests "))
      markers.push({ index: i, doc: line.slice(10).trim() });
  }
  assert.deepEqual(
    sorted(markers.filter((m) => m.harness).map((m) => m.harness.executable)),
    sorted(harnesses.map((h) => h.executable)),
    "Missing/duplicate ordinary harness execution",
  );
  assert.deepEqual(
    sorted(markers.filter((m) => m.doc).map((m) => m.doc)),
    sorted(
      packages.flatMap((p) =>
        p.targets.filter((t) => t.doctest).map((t) => t.name),
      ),
    ),
    "Missing ordinary doctest execution",
  );
  let total = 0;
  for (let i = 0; i < markers.length; i++) {
    const m = markers[i],
      output = lines
        .slice(m.index + 1, markers[i + 1]?.index ?? lines.length)
        .join("\n");
    assert.match(
      output,
      /test result: ok\. \d+ passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;/,
      "Incomplete/filtered/ignored ordinary execution",
    );
    if (m.harness) {
      const d = discovery.find(
        (d) =>
          d.target ===
          targetKey({
            package: names.get(m.harness.package_id),
            ...m.harness.target,
          }),
      );
      keys(d, ["target", "executable", "sha256", "listing"]);
      assert.equal(
        d.executable,
        m.harness.executable,
        "Different ordinary executable",
      );
      assert(hash(d.sha256), "Invalid ordinary binary digest");
      assert.equal(
        fingerprint(d.executable),
        d.sha256,
        "Ordinary binary changed after discovery",
      );
      const inventory = parseInventory(d.listing);
      assert(inventory.length > 0, "Empty ordinary test target");
      const outcomes = parseOutcomes(output, inventory);
      assert(
        Object.values(outcomes).every((o) => o === "ok"),
        "Ordinary replacement did not pass",
      );
      total += inventory.length;
    }
  }
  return { targets: harnesses.length, tests: total };
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const context = loadCoverage();
  if (process.argv[2] === "ordinary-linux-list") {
    assert.equal(
      process.argv.length,
      5,
      "Usage: ci-coverage.mjs ordinary-linux-list <Cargo build log> <discovery output>",
    );
    writeFileSync(
      process.argv[4],
      `${JSON.stringify(
        discoverOrdinaryRust(context, readFileSync(process.argv[3], "utf8")),
        null,
        2,
      )}\n`,
    );
  } else if (process.argv[2] === "ordinary-linux") {
    assert.equal(
      process.argv.length,
      5,
      "Usage: ci-coverage.mjs ordinary-linux <Cargo log> <discovery input>",
    );
    const result = await validateOrdinaryRust(
      context,
      readFileSync(process.argv[3], "utf8"),
      JSON.parse(readFileSync(process.argv[4], "utf8")),
    );
    console.log(
      `Ordinary Rust: ${result.targets} nonempty targets, ${result.tests} passing tests; not native qualification`,
    );
  } else {
    assert.equal(process.argv.length, 3, "Usage: ci-coverage.mjs policy");
    assert.equal(process.argv[2], "policy", "Unknown coverage command");
    console.log(JSON.stringify(validateCoveragePolicy(context)));
  }
}
