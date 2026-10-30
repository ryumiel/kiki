import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { pathToFileURL } from "node:url";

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

// Conservative source discovery is an ownership check, never semantic test proof.
// Native branch/test mapping still needs independent review. Scan tracked Rust
// cfg attributes only; do not infer platform execution from a crate's name.
export function discoverNativeSources(files, read) {
  const result = [];
  for (const path of files.filter(
    (p) => p.startsWith("crates/") && p.endsWith(".rs"),
  )) {
    const source = read(path).replace(/\/\*[\s\S]*?\*\/|\/\/[^\n]*/g, "");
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
    for (const os of platforms) result.push({ path, platform: os });
  }
  return result;
}

export function validateOwnership(manifest, metadata, nativeSources) {
  keys(manifest, ["version", "configurations", "obligations", "exclusions"]);
  assert.equal(manifest.version, 1, "Unknown manifest version");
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
          c.resolvedWorkspaceFeatures.length > 0,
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
      assert.equal(
        o.evidence.selectionSha256,
        digest({
          expectedTests: o.expectedTests,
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

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  assert.equal(
    process.argv.length,
    3,
    "Usage: node scripts/ci-coverage.mjs ownership",
  );
  assert.equal(
    process.argv[2],
    "ownership",
    "This slice exposes static ownership only; use validated execution API in producers",
  );
  const { manifest, metadata, sources } = loadOwnership();
  console.log(JSON.stringify(validateOwnership(manifest, metadata, sources)));
}
