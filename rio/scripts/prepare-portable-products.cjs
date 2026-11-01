const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { createHash } = require("node:crypto");
const { execFileSync, spawnSync } = require("node:child_process");
const { facts } = require("./prepare-core-peer.cjs");
const repositoryRoot = path.resolve(__dirname, "../..");
const products = [
  ["kiki-tools", "kiki-cli"],
  ["kiki-headless", "kiki-headless"],
];
const configuration = "portable-cli-headless-v1";
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
function keys(value, names) {
  assert(value && typeof value === "object" && !Array.isArray(value));
  assert.deepEqual(
    Object.keys(value).sort(),
    [...names].sort(),
    "Unknown/missing portable product fields",
  );
}
function buildArgs(target, profile) {
  assert(
    ["dev", "release"].includes(profile),
    "Unsupported portable product profile",
  );
  return [
    "build",
    "--locked",
    "--target",
    target,
    "-p",
    "kiki-tools",
    "--bin",
    "kiki-cli",
    "-p",
    "kiki-headless",
    "--bin",
    "kiki-headless",
    "--no-default-features",
    ...(profile === "release" ? ["--release"] : []),
    "--message-format=json",
  ];
}
function packageId(root, name) {
  const dir = path.join(fs.realpathSync(root), "crates", name);
  const version = fs
    .readFileSync(path.join(dir, "Cargo.toml"), "utf8")
    .match(/^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"/m)?.[1];
  assert(version, "Missing declared portable package version");
  return `path+${pathToFileURL(dir).href}#${version}`;
}
function manifestFile(root, env) {
  return path.resolve(
    root,
    env.KIKI_PORTABLE_PRODUCTS_MANIFEST || "target/ci/portable-products.json",
  );
}
function selectProducts(messages, ids, profile) {
  const records = messages
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const finished = records.filter((r) => r.reason === "build-finished");
  assert(
    finished.length === 1 &&
      finished[0].success === true &&
      records.at(-1) === finished[0],
    "Incomplete/failed/mixed portable build",
  );
  const prefix = ids[0].slice(
    0,
    ids[0].lastIndexOf("/crates/") + "/crates/".length,
  );
  for (const r of records) {
    if (r.reason !== "compiler-artifact" || !r.package_id.startsWith(prefix))
      continue;
    assert(Array.isArray(r.features));
    assert(
      !r.features.some((f) =>
        ["audio-hardware", "gamepad", "vosk-recognition"].includes(f),
      ),
      "Portable dependency enabled hardware features",
    );
  }
  return products.map(([, name], index) => {
    const matches = records.filter(
      (r) =>
        r.reason === "compiler-artifact" &&
        r.package_id === ids[index] &&
        r.target.name === name &&
        JSON.stringify(r.target.kind) === '["bin"]' &&
        r.profile.test === false,
    );
    assert.equal(
      matches.length,
      1,
      "Missing/duplicate selected portable product",
    );
    const selected = matches[0];
    assert.deepEqual(selected.features, []);
    assert.equal(selected.profile.opt_level, profile === "release" ? "3" : "0");
    assert(
      typeof selected.executable === "string" &&
        path.isAbsolute(selected.executable),
    );
    return selected;
  });
}
function validateProducts(record, expected, ids, profile) {
  keys(record, [
    "version",
    "configuration",
    "checkout",
    "target",
    "profile",
    "defaultFeatures",
    "enabledFeatures",
    "command",
    "rustcVersion",
    "targetDirectory",
    "products",
  ]);
  assert.equal(record.version, 1);
  assert.equal(record.configuration, configuration);
  assert.equal(
    record.checkout,
    expected.checkout,
    "Portable product checkout mismatch",
  );
  assert.equal(
    record.target,
    expected.host,
    "Portable product target/host mismatch",
  );
  assert.equal(record.profile, profile, "Portable product profile mismatch");
  assert.equal(record.defaultFeatures, false);
  assert.deepEqual(record.enabledFeatures, []);
  assert.deepEqual(record.command, [
    "cargo",
    ...buildArgs(expected.host, profile),
  ]);
  assert.equal(
    record.rustcVersion,
    expected.rustcVersion,
    "Portable product toolchain mismatch",
  );
  assert.equal(record.targetDirectory, expected.targetDirectory);
  assert(
    Array.isArray(record.products) &&
      record.products.length === products.length,
  );
  for (let index = 0; index < products.length; index++) {
    const p = record.products[index];
    keys(p, [
      "packageId",
      "name",
      "kind",
      "test",
      "features",
      "optLevel",
      "executable",
      "sha256",
    ]);
    assert.equal(p.packageId, ids[index]);
    assert.equal(p.name, products[index][1]);
    assert.deepEqual(p.kind, ["bin"]);
    assert.equal(p.test, false);
    assert.deepEqual(p.features, []);
    assert.equal(p.optLevel, profile === "release" ? "3" : "0");
    assert(typeof p.executable === "string" && path.isAbsolute(p.executable));
    assert(fs.lstatSync(p.executable).isFile());
    assert.equal(
      path.basename(p.executable),
      p.name + (expected.host.includes("windows") ? ".exe" : ""),
      "Portable executable name differs from selected target",
    );
    const relative = path.relative(
      fs.realpathSync(record.targetDirectory),
      fs.realpathSync(p.executable),
    );
    assert.equal(
      path.dirname(relative),
      path.join(expected.host, profile === "release" ? "release" : "debug"),
      "Product outside selected target/profile directory",
    );
    assert.equal(
      p.sha256,
      digest(fs.readFileSync(p.executable)),
      "Portable product digest mismatch",
    );
  }
  return record.products;
}
function verifyPortableProducts({
  root = repositoryRoot,
  env = process.env,
  profile = "dev",
  run = execFileSync,
} = {}) {
  const file = manifestFile(root, env);
  assert(
    fs.existsSync(file),
    `Build CLI/headless before simulation: node rio/scripts/prepare-portable-products.cjs (missing ${file})`,
  );
  assert(fs.lstatSync(file).isFile());
  const record = JSON.parse(fs.readFileSync(file, "utf8"));
  return validateProducts(
    record,
    facts(root, run, env),
    products.map(([name]) => packageId(root, name)),
    profile,
  );
}
function preparePortableProducts({
  root = repositoryRoot,
  env = process.env,
  profile = "dev",
  run = execFileSync,
  build = spawnSync,
  onBuildOutput = () => {},
} = {}) {
  const expected = facts(root, run, env),
    ids = products.map(([name]) => packageId(root, name));
  const args = buildArgs(expected.host, profile),
    file = manifestFile(root, env);
  if (fs.existsSync(file)) assert(fs.lstatSync(file).isFile());
  fs.rmSync(file, { force: true });
  const result = build("cargo", args, {
    cwd: root,
    env: { ...env, CARGO_TARGET_DIR: expected.targetDirectory },
    encoding: "utf8",
    timeout: 600_000,
    maxBuffer: 32 * 1024 * 1024,
  });
  onBuildOutput(result);
  assert(
    !result.error && result.status === 0 && !result.signal,
    `Portable build failed: ${result.error?.message ?? String(result.stderr).slice(-4096)}`,
  );
  const selected = selectProducts(result.stdout, ids, profile);
  assert.deepEqual(
    facts(root, run, env),
    expected,
    "Portable product source/host changed during build",
  );
  const record = {
    version: 1,
    configuration,
    checkout: expected.checkout,
    target: expected.host,
    profile,
    defaultFeatures: false,
    enabledFeatures: [],
    command: ["cargo", ...args],
    rustcVersion: expected.rustcVersion,
    targetDirectory: expected.targetDirectory,
    products: selected.map((a) => {
      const executable = fs.realpathSync(a.executable);
      return {
        packageId: a.package_id,
        name: a.target.name,
        kind: a.target.kind,
        test: a.profile.test,
        features: a.features,
        optLevel: a.profile.opt_level,
        executable,
        sha256: digest(fs.readFileSync(executable)),
      };
    }),
  };
  validateProducts(record, expected, ids, profile);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, JSON.stringify(record, null, 2) + "\n", {
    flag: "wx",
  });
  return record;
}
module.exports = {
  buildArgs,
  selectProducts,
  validateProducts,
  preparePortableProducts,
  verifyPortableProducts,
};
if (require.main === module) {
  const diagnosticsParent = path.join(repositoryRoot, "target/ci");
  fs.mkdirSync(diagnosticsParent, { recursive: true });
  const diagnostics = fs.mkdtempSync(
    path.join(diagnosticsParent, "portable-products-build-"),
  );
  const onBuildOutput = (result) => {
    fs.writeFileSync(
      path.join(diagnostics, "cargo.stdout.jsonl"),
      result.stdout || "",
      { flag: "wx" },
    );
    fs.writeFileSync(
      path.join(diagnostics, "cargo.stderr.log"),
      result.stderr || "",
      { flag: "wx" },
    );
    fs.writeFileSync(
      path.join(diagnostics, "outcome.json"),
      JSON.stringify({
        status: result.status,
        signal: result.signal,
        error: result.error?.message || null,
      }),
      { flag: "wx" },
    );
  };
  console.error(`Retained Cargo build diagnostics: ${diagnostics}`);

  assert(
    process.argv.length === 2 ||
      (process.argv.length === 3 && process.argv[2] === "--release"),
    "Usage: node rio/scripts/prepare-portable-products.cjs [--release]",
  );
  console.log(
    JSON.stringify(
      preparePortableProducts({
        onBuildOutput,
        profile: process.argv[2] === "--release" ? "release" : "dev",
      }),
    ),
  );
}
