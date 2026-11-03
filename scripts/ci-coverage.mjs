import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { stripVTControlCharacters } from "node:util";

const LANE_TARGETS = {
  "windows-native": ["x86_64-pc-windows-msvc"],
  "linux-portable": ["x86_64-unknown-linux-gnu"],
  "apple-native": ["aarch64-apple-darwin", "aarch64-apple-ios-sim"],
};
const platform = (target) =>
  target.includes("windows")
    ? "windows"
    : target.endsWith("darwin")
      ? "macos"
      : target.endsWith("ios-sim")
        ? "ios"
        : "linux";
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
const digest = (v) =>
  createHash("sha256").update(JSON.stringify(v)).digest("hex");

function standaloneSourceConfiguration(manifest, configuration) {
  const obligations = manifest.obligations.filter(
    (o) => o.configuration === configuration.id,
  );
  return (
    configuration.cargoTargets.length === 0 &&
    obligations.length > 0 &&
    obligations.every(
      (o) => o.kind === "source-tests" && o.cargoTarget === null,
    )
  );
}

// The approved portable boundary covers only this frozen Linux GUI region.
// Binding the complete source also rejects a new Linux branch elsewhere in it.
const LINUX_GUI_SOURCE = Object.freeze({
  source: "crates/kiki-desktop/src/main.rs",
  platform: "linux",
  sourceSha256:
    "549ebbff976680bea92e259df5ad454495a71dc4779595868e21510d48b7de98",
  startLine: 707,
  endLine: 732,
});

// One reviewed test-only addition from 26fbb25d. The imported 223-test receipt
// remains immutable historical evidence; this exact source supplement defines
// current membership without relabeling that receipt as a newer native run.
const APPLE_MEDIA_TEST_ADDITION = Object.freeze({
  name: "native_media::tests::raw_packet_queue_reports_loss_when_worker_is_held",
  source: "crates/kiki-desktop/src/native_media.rs",
  sha256: "814df11a4024a47c138481068cb8d6a408519f3058dc4d0a219d33f5122d764e",
});

// Consume Cargo's actual compiler records, preserving test vs dependency/build
// contexts. `--no-default-features` is not transitive-feature evidence.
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

// This one file has two closed enclosing entrypoints: desktop/macOS and
// library/iOS. Unknown declarations, aliases or includes retain conservative
// discovery; this is not a general Rust cfg/module resolver or an exclusion.
function desktopTransportHasOnlyAppleEntrypoints(sources) {
  const expected = new Map([
    [
      "crates/kiki-desktop/src/main.rs",
      '#[cfg(target_os="macos")]modclient_transport;',
    ],
    [
      "crates/kiki-desktop/src/lib.rs",
      '#[cfg(target_os="ios")]modclient_transport;',
    ],
  ]);
  // Existing explicit paths resolve other tracked .rs units. A new path may
  // alias this source through an arbitrary filename, so require owner review.
  const knownPaths = new Map([
    ["crates/kiki-speech/src/orchestrator.rs", ["orchestrator_tests.rs"]],
    ["crates/kiki-speech/tests/vosk_build_support.rs", ["../build_support.rs"]],
    [
      "crates/kiki-desktop/src/client_transport.rs",
      [
        "client_transport_offline_peer_driver.rs",
        "client_transport_live_training_driver.rs",
        "client_endpoint.rs",
      ],
    ],
    ["crates/kiki-desktop/src/lib.rs", ["ios_media.rs"]],
  ]);
  const declarations = [];
  for (const [path, rawSource] of sources) {
    // Inspect raw and comment-normalized forms. Raw checks retain references
    // after URL-like strings; normalization also detects comments between
    // Rust tokens. Unrecognized references keep conservative ownership.
    const variants = [
      rawSource,
      rawSource.replace(/\/\*[\s\S]*?\*\//g, " "),
      rawSource.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, " "),
    ];
    for (const [index, source] of variants.entries()) {
      for (const match of source.matchAll(
        /#\s*\[\s*(?:r#)?path\b([^\]]*)\]/g,
      )) {
        const value = match[1].match(/^\s*=\s*"([^"]+)"\s*$/)?.[1];
        if (!value || !knownPaths.get(path)?.includes(value)) return false;
      }
      for (const match of source.matchAll(
        /#\s*\[\s*(?:r#)?cfg_attr\b([^\]]*)\]/g,
      ))
        if (/\bpath\b/.test(match[1])) return false;
      if (
        /\binclude\s*!|\bmod\s+\$/.test(source) ||
        source.includes("client_transport.rs")
      )
        return false;
      for (const match of source.matchAll(
        /(?:#\s*\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(?:r#)?client_transport\s*[;{]/g,
      )) {
        if (match[0].replace(/\s+/g, "") !== expected.get(path)) return false;
        if (index === variants.length - 1) declarations.push(path);
      }
    }
  }
  return declarations.length === 2 && new Set(declarations).size === 2;
}

// Conservative source discovery is an ownership check, never semantic test proof.
// Native branch/test mapping still needs independent review. Except for the
// closed entrypoints above, scan tracked cfg attributes only; never infer
// platform execution from a crate's name.
export function discoverNativeSources(files, read) {
  const result = [];
  const sources = files
    .filter((p) => p.startsWith("crates/") && p.endsWith(".rs"))
    .map((path) => [path, read(path)]);
  const appleOnlyTransport = desktopTransportHasOnlyAppleEntrypoints(sources);
  for (const [path, rawSource] of sources) {
    const source = rawSource.replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, "");
    const platforms = new Set();
    for (const [, cfg] of source.matchAll(
      /#\s*\[\s*cfg(?:_attr)?\s*\(([\s\S]*?)\)\s*\]/g,
    )) {
      if (/\bwindows\b|target_os\s*=\s*"windows"/.test(cfg))
        platforms.add("windows");
      if (/\bunix\b/.test(cfg)) {
        platforms.add("linux");
        platforms.add("macos");
      }
      for (const [, os] of cfg.matchAll(/target_os\s*=\s*"(linux|macos|ios)"/g))
        platforms.add(os);
    }
    if (
      path === "crates/kiki-desktop/src/client_transport.rs" &&
      appleOnlyTransport
    )
      platforms.delete("linux");
    for (const os of platforms) result.push({ path, platform: os });
  }
  return result;
}

export function validateOwnership(manifest, metadata, nativeSources) {
  assert([1, 2].includes(manifest.version), "Unknown manifest version");
  keys(manifest, [
    "version",
    "configurations",
    "obligations",
    "exclusions",
    ...(manifest.version === 2 ? ["appleLane"] : []),
  ]);
  for (const name of ["configurations", "obligations", "exclusions"])
    assert(Array.isArray(manifest[name]));
  const packages = new Map(
    metadata.packages
      .filter((p) => metadata.workspace_members.includes(p.id))
      .map((p) => [p.name, p]),
  );
  assert(packages.size > 0, "Empty locked workspace metadata");
  const declarations = new Set();
  const targetPolicies = new Map();
  const declaredFeatures = new Set();
  for (const p of packages.values()) {
    for (const t of p.targets) {
      declarations.add(targetKey({ package: p.name, ...t }));
      targetPolicies.set(targetKey({ package: p.name, ...t }), {
        test: t.test,
        doctest: t.doctest,
        requiredFeatures: t["required-features"] ?? [],
      });
    }
    for (const name of Object.keys(p.features))
      declaredFeatures.add(`${p.name}/${name}`);
  }
  const configs = new Map();
  const assigned = new Set();
  for (const c of manifest.configurations) {
    keys(c, [
      "id",
      "lane",
      "target",
      "packages",
      "defaultFeatures",
      "enabledFeatures",
      "profile",
      "cargoTargets",
      "resolvedWorkspaceFeatures",
    ]);
    text(c.id);
    assert(!configs.has(c.id), "Duplicate configuration");
    configs.set(c.id, c);
    assert(
      LANE_TARGETS[c.lane]?.includes(c.target),
      "Missing native lane/target owner",
    );
    strings(c.packages, true);
    for (const p of c.packages) assert(packages.has(p), `Unknown package ${p}`);
    assert.equal(typeof c.defaultFeatures, "boolean");
    strings(c.enabledFeatures);
    for (const f of c.enabledFeatures)
      assert(declaredFeatures.has(f), `Unknown feature ${f}`);
    assert(["dev", "test"].includes(c.profile), "Unknown profile");
    assert(Array.isArray(c.cargoTargets));
    unique(c.cargoTargets.map(targetKey), "Cargo targets");
    for (const t of c.cargoTargets) {
      keys(t, [
        "package",
        "kind",
        "name",
        "test",
        "doctest",
        "requiredFeatures",
      ]);
      strings(t.kind, true);
      assert(
        c.packages.includes(t.package) && declarations.has(targetKey(t)),
        "Unknown target or target outside package selection",
      );
      assigned.add(targetKey(t));
      assert.deepEqual(
        {
          test: t.test,
          doctest: t.doctest,
          requiredFeatures: t.requiredFeatures,
        },
        targetPolicies.get(targetKey(t)),
        "Changed Cargo test/doctest/required-feature selection",
      );
    }
    if (c.resolvedWorkspaceFeatures !== null) {
      assert(
        Array.isArray(c.resolvedWorkspaceFeatures) &&
          (c.resolvedWorkspaceFeatures.length > 0 ||
            standaloneSourceConfiguration(manifest, c)),
        "Empty resolved feature evidence",
      );
      unique(c.resolvedWorkspaceFeatures.map(featureKey), "feature contexts");
      for (const f of c.resolvedWorkspaceFeatures) {
        keys(f, ["package", "kind", "name", "context", "features"]);
        assert(declarations.has(targetKey(f)), "Unknown resolved target");
        assert(["test", "build"].includes(f.context), "Unknown build context");
        strings(f.features);
        for (const n of f.features)
          assert(
            declaredFeatures.has(`${f.package}/${n}`),
            "Unknown resolved feature",
          );
      }
    }
  }
  assert.deepEqual(
    sorted(assigned),
    sorted(declarations),
    "Unassigned workspace member or Cargo target",
  );
  const obligations = new Map();
  const coveredSources = new Set();
  const coveredFeatures = new Set();
  const configFeatures = new Map();
  const configObligations = new Set();
  const pending = [];
  for (const o of manifest.obligations) {
    keys(o, [
      "id",
      "configuration",
      "kind",
      "cargoTarget",
      "sourceAnchors",
      "featureOwners",
      "expectedTests",
      "requiredFamilies",
      "evidence",
    ]);
    text(o.id);
    assert(!obligations.has(o.id), "Duplicate obligation");
    obligations.set(o.id, o);
    const c = configs.get(o.configuration);
    assert(c, "Unknown configuration owner");
    configObligations.add(c.id);
    assert(
      [
        "rust-tests",
        "source-tests",
        "rust-build",
        "external-suite",
        "lifecycle",
        "compile-link",
      ].includes(o.kind),
      "Unknown obligation kind",
    );
    if (o.cargoTarget !== null) {
      keys(o.cargoTarget, [
        "package",
        "kind",
        "name",
        "test",
        "doctest",
        "requiredFeatures",
      ]);
      assert.deepEqual(
        o.cargoTarget,
        c.cargoTargets.find((t) => targetKey(t) === targetKey(o.cargoTarget)),
        "Obligation target policy differs from validated configuration",
      );
    }
    assert(Array.isArray(o.sourceAnchors));
    unique(
      o.sourceAnchors.map((s) => `${s.path}/${s.platform}`),
      "source anchors",
    );
    for (const s of o.sourceAnchors) {
      keys(s, ["path", "platform"]);
      assert.equal(
        s.platform,
        platform(c.target),
        "Wrong platform source owner",
      );
      assert(
        nativeSources.some(
          (n) => n.path === s.path && n.platform === s.platform,
        ),
        "Unknown native source anchor",
      );
      const key = `${s.path}/${s.platform}`;
      assert(!coveredSources.has(key), "Conflicting native source ownership");
      coveredSources.add(key);
    }
    strings(o.featureOwners);
    const owned = configFeatures.get(c.id) ?? new Set();
    configFeatures.set(c.id, owned);
    for (const f of o.featureOwners) {
      assert(declaredFeatures.has(f), "Unknown feature owner");
      assert(!owned.has(f), "Conflicting feature ownership");
      owned.add(f);
      coveredFeatures.add(f);
    }
    strings(o.requiredFamilies);
    if (o.evidence?.state === "pending") {
      keys(o.evidence, ["state", "reason"]);
      text(o.evidence.reason);
      pending.push(o.id);
      assert(
        o.expectedTests === null || Array.isArray(o.expectedTests),
        "Invalid pending inventory",
      );
    } else {
      keys(o.evidence, [
        "state",
        "url",
        "sourceHead",
        "checkout",
        "reportSha256",
        "selectionSha256",
      ]);
      assert.equal(o.evidence.state, "inventory");
      assert(
        /^https:\/\/github.com\/ryumiel\/kiki\/actions\/runs\/\d+$/.test(
          o.evidence.url,
        ),
        "Invalid inventory source",
      );
      assert(
        sha(o.evidence.sourceHead) &&
          sha(o.evidence.checkout) &&
          hash(o.evidence.reportSha256),
        "Invalid inventory provenance",
      );
      assert(
        o.kind === "rust-tests" || o.kind === "source-tests",
        "Only imported test inventory is qualified by this slice",
      );
      strings(o.expectedTests, true);
      assert(o.cargoTarget || o.kind === "source-tests", "Missing test target");
      assert(
        c.resolvedWorkspaceFeatures !== null,
        "Missing resolved feature expectations",
      );
      if (o.kind === "rust-tests") {
        assert(
          o.cargoTarget.test === true,
          "Cargo target no longer selects tests",
        );
        const f = c.resolvedWorkspaceFeatures.find(
          (v) =>
            targetKey(v) === targetKey(o.cargoTarget) && v.context === "test",
        );
        assert(
          f &&
            o.cargoTarget.requiredFeatures.every((n) => f.features.includes(n)),
          "Test target required features not resolved",
        );
      }
      strings(o.requiredFamilies, true);
      let historicalTests = o.expectedTests;
      if (o.id === "apple-macos-desktop-tests") {
        assert(
          o.expectedTests.includes(APPLE_MEDIA_TEST_ADDITION.name),
          "Missing reviewed Apple desktop test addition",
        );
        assert.equal(
          createHash("sha256")
            .update(
              readFileSync(
                resolve(
                  metadata.workspace_root,
                  APPLE_MEDIA_TEST_ADDITION.source,
                ),
              ),
            )
            .digest("hex"),
          APPLE_MEDIA_TEST_ADDITION.sha256,
          "Changed reviewed Apple desktop source",
        );
        historicalTests = o.expectedTests.filter(
          (name) => name !== APPLE_MEDIA_TEST_ADDITION.name,
        );
      }
      assert.equal(
        o.evidence.selectionSha256,
        digest({
          expectedTests: historicalTests,
          requiredFamilies: o.requiredFamilies,
        }),
        "Changed expected test selection without reviewed inventory identity",
      );
    }
    if (o.expectedTests !== null) strings(o.expectedTests);
    for (const family of o.requiredFamilies)
      assert(
        o.expectedTests?.some((n) => n.startsWith(family)),
        "Empty native witness family",
      );
  }
  assert.deepEqual(
    sorted(configObligations),
    sorted(configs.keys()),
    "Configuration without obligation",
  );
  for (const exclusion of manifest.exclusions.filter((e) => "source" in e)) {
    keys(exclusion, [
      ...Object.keys(LINUX_GUI_SOURCE),
      "regionSha256",
      "owner",
      "reason",
      "alternativeEvidence",
      "revisit",
    ]);
    for (const [key, value] of Object.entries(LINUX_GUI_SOURCE))
      assert.equal(exclusion[key], value, "Changed approved Linux GUI scope");
    for (const key of ["owner", "reason", "alternativeEvidence", "revisit"])
      text(exclusion[key]);
    assert(hash(exclusion.regionSha256), "Missing excluded source identity");
    const bytes = readFileSync(
      resolve(metadata.workspace_root, exclusion.source),
    );
    assert.equal(
      createHash("sha256").update(bytes).digest("hex"),
      exclusion.sourceSha256,
      "Changed excluded Linux GUI source; owner review required",
    );
    const region = bytes
      .toString()
      .split("\n")
      .slice(exclusion.startLine - 1, exclusion.endLine)
      .join("\n");
    assert.equal(
      createHash("sha256").update(region).digest("hex"),
      exclusion.regionSha256,
      "Changed excluded Linux GUI region",
    );
    const key = `${exclusion.source}/${exclusion.platform}`;
    assert(
      nativeSources.some(
        (s) => s.path === exclusion.source && s.platform === exclusion.platform,
      ),
      "Unknown excluded native source",
    );
    assert(!coveredSources.has(key), "Conflicting native source exclusion");
    coveredSources.add(key);
  }
  assert.deepEqual(
    sorted(coveredSources),
    sorted(nativeSources.map((s) => `${s.path}/${s.platform}`)),
    "Missing native source owner",
  );
  assert.deepEqual(
    sorted(coveredFeatures),
    sorted(declaredFeatures),
    "Missing declared/native feature owner",
  );
  for (const c of configs.values())
    for (const f of c.resolvedWorkspaceFeatures ?? [])
      for (const name of f.features)
        assert(
          configFeatures.get(c.id)?.has(`${f.package}/${name}`),
          "Missing resolved native feature owner in configuration",
        );
  const excluded = new Set();
  for (const e of manifest.exclusions) {
    if ("source" in e) continue;
    keys(e, [
      "obligation",
      "test",
      "owner",
      "reason",
      "alternativeEvidence",
      "revisit",
    ]);
    Object.values(e).forEach(text);
    const o = obligations.get(e.obligation);
    assert(o?.expectedTests?.includes(e.test), "Unknown excluded test");
    const id = `${e.obligation}/${e.test}`;
    assert(!excluded.has(id), "Duplicate exclusion");
    excluded.add(id);
  }
  for (const o of obligations.values()) {
    const names = o.expectedTests?.filter((n) => !excluded.has(`${o.id}/${n}`));
    if (names)
      for (const family of o.requiredFamilies)
        assert(
          names.some((n) => n.startsWith(family)),
          "Ignored-only native witness",
        );
  }
  // Static ownership is not lane qualification. Pending entries cannot receive
  // execution credit; callers must validate every configuration of a lane.
  if (manifest.version === 2) validateApplePolicy(manifest.appleLane, metadata);
  return { ownership: "valid", pending };
}

export function validateExecution(
  context,
  configurationId,
  actual,
  expectedCheckout,
) {
  const { manifest, metadata, sources } = context;
  validateOwnership(manifest, metadata, sources);
  assert(sha(expectedCheckout), "Independent expected checkout required");
  const c = manifest.configurations.find((v) => v.id === configurationId);
  assert(c, "Unknown configuration");
  const obligations = manifest.obligations.filter(
    (o) => o.configuration === c.id,
  );
  assert(
    obligations.length > 0 &&
      obligations.every((o) => o.evidence.state === "inventory"),
    "Unqualified configuration; no execution credit",
  );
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
  for (const key of ["target", "defaultFeatures", "profile"])
    assert.deepEqual(actual[key], c[key], `Changed configuration: ${key}`);
  for (const key of ["packages", "enabledFeatures"]) {
    strings(actual[key]);
    assert.deepEqual(
      sorted(actual[key]),
      sorted(c[key]),
      `Changed configuration: ${key}`,
    );
  }
  assert.deepEqual(
    actual.cargoTargets,
    c.cargoTargets,
    "Changed configuration: cargoTargets",
  );
  const featureOrder = (records) =>
    records
      .map((v) => ({ ...v, features: sorted(v.features) }))
      .sort((a, b) => featureKey(a).localeCompare(featureKey(b)));
  assert.deepEqual(
    featureOrder(actual.resolvedWorkspaceFeatures),
    featureOrder(c.resolvedWorkspaceFeatures),
    "Changed resolved workspace features/build contexts",
  );
  assert(Array.isArray(actual.suites));
  unique(
    actual.suites.map((s) => s.obligation),
    "suite outcomes",
  );
  assert.deepEqual(
    sorted(actual.suites.map((s) => s.obligation)),
    sorted(obligations.map((o) => o.id)),
    "Missing or unexpected suite selection",
  );
  for (const o of obligations) {
    const s = actual.suites.find((v) => v.obligation === o.id);
    keys(s, ["obligation", "kind", "inventory", "outcomes"]);
    assert.equal(s.kind, o.kind, "Compile-link is not execution");
    strings(s.inventory, true);
    assert.deepEqual(
      sorted(s.inventory),
      sorted(o.expectedTests),
      "Missing or unexpected expected test member",
    );
    assert(
      s.outcomes &&
        typeof s.outcomes === "object" &&
        !Array.isArray(s.outcomes),
      "Invalid outcomes",
    );
    assert.deepEqual(
      sorted(Object.keys(s.outcomes)),
      sorted(s.inventory),
      "Incomplete test outcomes",
    );
    for (const name of s.inventory) {
      const exclusion = manifest.exclusions.find(
        (e) => e.obligation === o.id && e.test === name,
      );
      assert.equal(
        s.outcomes[name],
        exclusion ? "ignored" : "ok",
        `Test did not execute as expected: ${name}`,
      );
    }
    for (const family of o.requiredFamilies)
      assert(
        s.inventory.some((n) => n.startsWith(family) && s.outcomes[n] === "ok"),
        "No successful native witness",
      );
  }
  return { configuration: c.id, execution: "valid", laneQualified: false };
}

// Selection expectations below come from locked source/metadata, not the run
// being judged. Compiler receipts prove a matching build; they do not prove
// execution. Full lane qualification additionally requires every runtime role.
function validateApplePolicy(policy, metadata) {
  keys(policy, [
    "builds",
    "primaryBuilds",
    "desktopConfiguration",
    "journeys",
    "phases",
    "lifecycles",
  ]);
  assert.equal(policy.desktopConfiguration, "apple-macos-desktop-tests");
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
      "resolvedWorkspaceFeatures",
      "outputs",
      "expectationBasis",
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
    text(b.expectationBasis);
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
    for (const records of [
      b.outputs,
      ...(b.resolvedWorkspaceFeatures === null
        ? []
        : [b.resolvedWorkspaceFeatures]),
    ]) {
      assert(
        Array.isArray(records) && records.length,
        "Empty Apple compiler expectations",
      );
      unique(records.map(featureKey));
      for (const r of records) {
        keys(r, [
          "package",
          "kind",
          "name",
          "context",
          ...(records === b.outputs ? [] : ["features"]),
        ]);
        assert(declarations.has(targetKey(r)), "Unknown Apple compiler target");
        assert(["test", "build"].includes(r.context));
        if (records !== b.outputs) {
          strings(r.features);
          for (const f of r.features)
            assert(
              Object.hasOwn(packages.get(r.package).features, f),
              "Undeclared Apple compiler feature",
            );
        } else
          assert(
            b.packages.includes(r.package),
            "Output outside selected package",
          );
      }
    }
  }
  unique(policy.journeys.map((j) => j.transport));
  assert.deepEqual(sorted(policy.journeys.map((j) => j.transport)), [
    "tcp",
    "unix",
  ]);
  for (const j of policy.journeys) {
    keys(j, ["transport", "command"]);
    argv(j.command);
  }
  strings(policy.phases, true);
  assert.equal(policy.phases.length, 6, "Full journey requires all six phases");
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
  validateOwnership(context.manifest, context.metadata, context.sources);
  assert.equal(context.manifest.version, 2, "Full Apple policy required");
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
  assert(
    b.resolvedWorkspaceFeatures !== null,
    "Pending Apple compiler expectations",
  );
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
  sameFeatures(
    collectWorkspaceFeatures(actual.compilerMessages, context.metadata),
    b.resolvedWorkspaceFeatures,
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
  validateExecution(
    context,
    policy.desktopConfiguration,
    actual.desktop,
    expectedCheckout,
  );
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

export function loadOwnership(root = process.cwd()) {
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
  const files = execFileSync("git", ["ls-files", "-z", "--", "crates"], {
    cwd: root,
    encoding: "utf8",
  }).split("\0");
  const manifest = JSON.parse(
    readFileSync(resolve(root, "scripts/ci-lanes.json"), "utf8"),
  );
  const sources = discoverNativeSources(files, (p) =>
    readFileSync(resolve(root, p), "utf8"),
  );
  return { manifest, metadata, sources };
}

// Ordinary CI reuses the existing inventory and Cargo/libtest output, without
// requesting collection-only or native qualification evidence.
export const ORDINARY_RUST_PACKAGES = [
  "kiki-api",
  "kiki-dcs",
  "kiki-test-util",
  "kiki-core",
];

function ordinaryCargo(output) {
  const lines = stripVTControlCharacters(output).split(/\r?\n/);
  const records = lines
    .filter((l) => l.startsWith('{"reason":'))
    .map((l) => JSON.parse(l));
  const finished = records.filter((r) => r.reason === "build-finished");
  assert(
    finished.length === 1 && finished[0].success,
    "Incomplete ordinary Rust build",
  );
  return { lines, records };
}

export async function validateOrdinaryRust({ manifest, metadata }, output) {
  const { parseOutcomes } = await import("./collect-linux-portable.mjs");
  const { lines, records } = ordinaryCargo(output);
  const packages = metadata.packages.filter((p) =>
    ORDINARY_RUST_PACKAGES.includes(p.name),
  );
  assert.equal(
    packages.length,
    ORDINARY_RUST_PACKAGES.length,
    "Missing ordinary Rust package",
  );
  const names = new Map(packages.map((p) => [p.id, p.name]));
  const config = manifest.configurations.find(
    (c) => c.id === "linux-portable-coverage",
  );
  const obligations = manifest.obligations.filter(
    (o) =>
      o.configuration === config.id &&
      ORDINARY_RUST_PACKAGES.includes(o.cargoTarget?.package),
  );
  const expected = packages.flatMap((p) =>
    p.targets
      .filter(
        (t) => t.test && t.kind.some((k) => ["lib", "test", "bin"].includes(k)),
      )
      .map((t) => targetKey({ package: p.name, ...t })),
  );
  assert.deepEqual(
    sorted(obligations.map((o) => targetKey(o.cargoTarget))),
    sorted(expected),
    "Ordinary target inventory drift",
  );
  const features = collectWorkspaceFeatures(
    records.map((r) => JSON.stringify(r)).join("\n"),
    metadata,
  ).filter((r) => ORDINARY_RUST_PACKAGES.includes(r.package));
  assert.deepEqual(
    features,
    config.resolvedWorkspaceFeatures.filter((r) =>
      ORDINARY_RUST_PACKAGES.includes(r.package),
    ),
    "Ordinary default features/targets differ",
  );
  const harnesses = records.filter(
    (r) => r.reason === "compiler-artifact" && r.profile.test,
  );
  assert(
    harnesses.every((r) => names.has(r.package_id)),
    "Unexpected ordinary test package",
  );
  assert.deepEqual(
    sorted(
      harnesses.map((r) =>
        targetKey({ package: names.get(r.package_id), ...r.target }),
      ),
    ),
    sorted(expected),
    "Missing/duplicate ordinary compiler harness",
  );
  const markers = [];
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i].trim();
    if (line.startsWith("Running ")) {
      const found = harnesses.filter(
        (h) => h.executable && line.includes(h.executable),
      );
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
  const docs = packages.flatMap((p) =>
    p.targets.filter((t) => t.doctest).map((t) => t.name),
  );
  assert.deepEqual(
    sorted(markers.filter((m) => m.doc).map((m) => m.doc)),
    sorted(docs),
    "Missing ordinary doctest execution",
  );
  let total = 0;
  for (let i = 0; i < markers.length; i++) {
    const m = markers[i];
    const text = lines
      .slice(m.index + 1, markers[i + 1]?.index ?? lines.length)
      .join("\n");
    assert.match(
      text,
      /test result: ok\. \d+ passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;/,
      "Incomplete/filtered/ignored ordinary execution",
    );
    if (m.harness) {
      const key = targetKey({
        package: names.get(m.harness.package_id),
        ...m.harness.target,
      });
      const inventory = obligations.find(
        (o) => targetKey(o.cargoTarget) === key,
      ).expectedTests;
      assert(inventory.length > 0, "Empty ordinary test target");
      const outcomes = parseOutcomes(text, inventory);
      assert(
        Object.values(outcomes).every((v) => v === "ok"),
        "Ordinary replacement did not pass",
      );
      total += inventory.length;
    }
  }
  return { targets: harnesses.length, tests: total };
}

// Retain whole OS-sensitive core namespaces on Windows. Derive membership and
// the intentionally filtered remainder from the same inventory as Linux.
export async function validateRetainedCore(
  { manifest, metadata },
  output,
  namespace,
) {
  assert(
    ["paths", "ipc_token"].includes(namespace),
    "Unknown retained core namespace",
  );
  const { parseOutcomes } = await import("./collect-linux-portable.mjs");
  const { lines, records } = ordinaryCargo(output);
  const core = metadata.packages.find((p) => p.name === "kiki-core");
  assert(core, "Missing core package");
  const obligation = manifest.obligations.find(
    (o) => o.id === "linux-core-lib-kiki-core",
  );
  const config = manifest.configurations.find(
    (c) => c.id === obligation.configuration,
  );
  const expected = obligation.expectedTests.filter((name) =>
    name.startsWith(`${namespace}::`),
  );
  assert(expected.length > 0, "Empty retained core namespace");
  const harnesses = records.filter(
    (r) => r.reason === "compiler-artifact" && r.profile.test,
  );
  assert.equal(harnesses.length, 1, "Missing/duplicate retained core harness");
  const harness = harnesses[0];
  assert.equal(harness.package_id, core.id, "Wrong retained core package");
  assert.deepEqual(
    targetKey({ package: core.name, ...harness.target }),
    targetKey(obligation.cargoTarget),
    "Wrong retained core target",
  );
  const features = collectWorkspaceFeatures(
    records.map((r) => JSON.stringify(r)).join("\n"),
    metadata,
  ).filter((r) => r.package === core.name && r.context === "test");
  assert.deepEqual(
    features,
    config.resolvedWorkspaceFeatures.filter(
      (r) => r.package === core.name && r.context === "test",
    ),
    "Retained core features differ",
  );
  assert.equal(typeof harness.executable, "string");
  assert(harness.executable.length > 0, "Missing retained core executable");
  const running = lines.filter(
    (line) =>
      line.trim().startsWith("Running ") && line.includes(harness.executable),
  );
  assert(
    running.length === 1 && running[0].includes(harness.executable),
    "Missing/wrong retained core execution",
  );
  assert(
    !lines.some((line) => line.trim().startsWith("Doc-tests ")),
    "Unexpected retained core doctests",
  );
  const summary = lines.filter((line) => line.startsWith("test result:"));
  assert.equal(summary.length, 1, "Missing/duplicate retained core result");
  const counts = summary[0].match(
    /^test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; (\d+) filtered out;/,
  );
  assert(counts, "Failed/ignored retained core execution");
  assert.equal(
    Number(counts[1]),
    expected.length,
    "Incomplete retained core namespace",
  );
  assert.equal(
    Number(counts[2]),
    obligation.expectedTests.length - expected.length,
    "Unjustified retained core filtering",
  );
  assert(
    Object.values(parseOutcomes(lines.join("\n"), expected)).every(
      (v) => v === "ok",
    ),
    "Retained core tests did not pass",
  );
  return { namespace, tests: expected.length };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const context = loadOwnership();
  if (process.argv[2] === "ordinary-linux") {
    assert.equal(
      process.argv.length,
      4,
      "Usage: ci-coverage.mjs ordinary-linux <Cargo log>",
    );
    validateOrdinaryRust(context, readFileSync(process.argv[3], "utf8"))
      .then((r) =>
        console.log(
          `Ordinary Rust: ${r.targets} nonempty targets, ${r.tests} passing tests; not native qualification`,
        ),
      )
      .catch((error) => {
        console.error(error);
        process.exitCode = 1;
      });
  } else if (process.argv[2] === "ordinary-windows-core") {
    assert.equal(
      process.argv.length,
      5,
      "Usage: ci-coverage.mjs ordinary-windows-core <paths log> <token log>",
    );
    Promise.all(
      ["paths", "ipc_token"].map((name, i) =>
        validateRetainedCore(
          context,
          readFileSync(process.argv[i + 3], "utf8"),
          name,
        ),
      ),
    )
      .then((results) =>
        console.log(
          `Retained core: ${results.map((r) => `${r.namespace}: ${r.tests} passing`).join(", ")}; not full native qualification`,
        ),
      )
      .catch((error) => {
        console.error(error);
        process.exitCode = 1;
      });
  } else {
    assert.equal(process.argv.length, 3, "Usage: ci-coverage.mjs ownership");
    assert.equal(process.argv[2], "ownership", "Unknown coverage command");
    console.log(
      JSON.stringify(
        validateOwnership(context.manifest, context.metadata, context.sources),
      ),
    );
  }
}
