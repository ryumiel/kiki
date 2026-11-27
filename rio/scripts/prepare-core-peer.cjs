const assert = require("node:assert/strict");
const fs = require("node:fs");
const path = require("node:path");
const { pathToFileURL } = require("node:url");
const { createHash } = require("node:crypto");
const { execFileSync, spawnSync } = require("node:child_process");
const cargoTimings = require("../../scripts/cargo-timings.cjs");

const repositoryRoot = path.resolve(__dirname, "../..");
const configuration = "rio-runtime-peer-v1";
const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
function keys(value, names) {
  assert(
    value && typeof value === "object" && !Array.isArray(value),
    "Expected prebuilt peer record",
  );
  assert.deepEqual(
    Object.keys(value).sort(),
    [...names].sort(),
    "Unknown or missing prebuilt peer fields",
  );
}
function buildArgs(target) {
  return [
    "test",
    "--locked",
    "--target",
    target,
    "-p",
    "kiki-runtime",
    "--no-default-features",
    "--lib",
    "--no-run",
    "--message-format=json",
  ];
}
function facts(root, run = execFileSync, env = process.env) {
  const checkout = run("git", ["rev-parse", "HEAD"], {
    cwd: root,
    encoding: "utf8",
  }).trim();
  assert(
    /^[a-f0-9]{40}$/.test(checkout) && !/^0+$/.test(checkout),
    "Invalid current peer checkout",
  );
  const verbose = run("rustc", ["--version", "--verbose"], {
    cwd: root,
    encoding: "utf8",
  });
  const host = verbose.match(/^host: (\S+)\r?$/m)?.[1];
  assert(host, "Missing actual Rust host");
  const rustcVersion = verbose.split(/\r?\n/)[0];
  const release = fs
    .readFileSync(path.join(root, "rust-toolchain.toml"), "utf8")
    .match(/^channel\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"/m)?.[1];
  assert(
    release && rustcVersion.startsWith(`rustc ${release} (`),
    "Peer Rust release differs from declared toolchain",
  );
  const crate = path.join(fs.realpathSync(root), "crates/kiki-runtime");
  const version = fs
    .readFileSync(path.join(crate, "Cargo.toml"), "utf8")
    .match(/^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"/m)?.[1];
  assert(version, "Missing declared runtime crate version");
  return {
    checkout,
    host,
    rustcVersion,
    targetDirectory: path.resolve(root, env.CARGO_TARGET_DIR || "target"),
    packageId: `path+${pathToFileURL(crate).href}#${version}`,
  };
}
function manifestFile(root, env) {
  return path.resolve(
    root,
    env.KIKI_RIO_E2E_PEER_MANIFEST || "target/ci/rio-peer.json",
  );
}
function selectPeer(messages, packageId) {
  const records = messages
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
  const finished = records.filter((r) => r.reason === "build-finished");
  assert(
    finished.length === 1 &&
      finished[0].success === true &&
      records.at(-1) === finished[0],
    "Incomplete/failed/mixed peer build",
  );
  const crates = packageId.slice(
    0,
    packageId.lastIndexOf("/crates/") + "/crates/".length,
  );
  assert(
    packageId.includes("/crates/"),
    "Expected workspace peer package identity",
  );
  for (const record of records) {
    if (
      record.reason !== "compiler-artifact" ||
      !record.package_id.startsWith(crates)
    )
      continue;
    assert(
      Array.isArray(record.features),
      "Missing workspace compiler features",
    );
    assert(
      !record.features.some((f) =>
        ["audio-hardware", "gamepad", "vosk-recognition"].includes(f),
      ),
      "Peer dependency enabled hardware features",
    );
  }
  const selected = records.filter(
    (r) =>
      r.reason === "compiler-artifact" &&
      r.package_id === packageId &&
      r.target.name === "kiki_runtime" &&
      JSON.stringify(r.target.kind) === '["lib"]' &&
      r.profile.test === true,
  );
  assert.equal(
    selected.length,
    1,
    "Expected one actual runtime libtest executable",
  );
  const record = selected[0];
  assert.deepEqual(
    record.features,
    [],
    "Peer build unexpectedly enabled runtime hardware features",
  );
  assert.equal(record.profile.opt_level, "0", "Unexpected peer build profile");
  assert(
    typeof record.executable === "string" && path.isAbsolute(record.executable),
    "Missing absolute peer executable",
  );
  return record;
}
function validateRecord(record, expected) {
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
    "executable",
    "executableSha256",
    "compilerRecord",
  ]);
  assert.equal(record.version, 1);
  assert.equal(record.configuration, configuration);
  assert.equal(
    record.checkout,
    expected.checkout,
    "Prebuilt peer checkout mismatch",
  );
  assert.equal(
    record.target,
    expected.host,
    "Prebuilt peer target/host mismatch",
  );
  assert.equal(record.profile, "test");
  assert.equal(record.defaultFeatures, false);
  assert.deepEqual(record.enabledFeatures, []);
  assert.deepEqual(
    record.command,
    ["cargo", ...buildArgs(expected.host)],
    "Changed peer build selection",
  );
  assert.equal(
    record.rustcVersion,
    expected.rustcVersion,
    "Peer toolchain mismatch",
  );
  assert.equal(
    record.targetDirectory,
    expected.targetDirectory,
    "Peer target directory mismatch",
  );
  const compiler = record.compilerRecord;
  keys(compiler, ["packageId", "name", "kind", "test", "features", "optLevel"]);
  assert.deepEqual(
    compiler,
    {
      packageId: expected.packageId,
      name: "kiki_runtime",
      kind: ["lib"],
      test: true,
      features: [],
      optLevel: "0",
    },
    "Changed peer compiler identity",
  );
  assert(
    typeof record.executable === "string" && path.isAbsolute(record.executable),
  );
  assert(
    fs.lstatSync(record.executable).isFile(),
    "Peer executable must be a regular file",
  );
  const relative = path.relative(
    fs.realpathSync(record.targetDirectory),
    fs.realpathSync(record.executable),
  );
  assert(
    relative.startsWith(path.join(expected.host, "debug", "deps") + path.sep),
    "Peer executable outside selected target/profile directory",
  );
  assert.equal(
    record.executableSha256,
    digest(fs.readFileSync(record.executable)),
    "Prebuilt peer executable digest mismatch",
  );
  return record.executable;
}
function verifyCorePeer({
  root = repositoryRoot,
  env = process.env,
  run = execFileSync,
} = {}) {
  const file = manifestFile(root, env);
  assert(
    fs.existsSync(file),
    `Prebuild the Rio peer before Vitest: node rio/scripts/prepare-core-peer.cjs (missing ${file})`,
  );
  assert(fs.lstatSync(file).isFile(), "Peer manifest must be a regular file");
  return validateRecord(
    JSON.parse(fs.readFileSync(file, "utf8")),
    facts(root, run, env),
  );
}
function prepareCorePeer({
  root = repositoryRoot,
  env = process.env,
  run = execFileSync,
  build = spawnSync,
  onBuildOutput = () => {},
} = {}) {
  const expected = facts(root, run, env);
  if (env.KIKI_RIO_E2E_TARGET)
    assert.equal(
      env.KIKI_RIO_E2E_TARGET,
      expected.host,
      "Peer target must run on the actual host",
    );
  const file = manifestFile(root, env);
  if (fs.existsSync(file))
    assert(fs.lstatSync(file).isFile(), "Peer output must be a regular file");
  fs.rmSync(file, { force: true });
  const args = buildArgs(expected.host);
  const result = build("cargo", cargoTimings(args, env), {
    cwd: root,
    env: { ...env, CARGO_TARGET_DIR: expected.targetDirectory },
    encoding: "utf8",
    timeout: 600_000,
    maxBuffer: 32 * 1024 * 1024,
  });
  onBuildOutput(result);
  assert(
    !result.error && result.status === 0 && !result.signal,
    `Prebuilding Rio peer failed: ${result.error?.message ?? String(result.stderr).slice(-4096)}`,
  );
  const selected = selectPeer(result.stdout, expected.packageId);
  assert.deepEqual(
    facts(root, run, env),
    expected,
    "Peer source/host changed during build",
  );
  const executable = fs.realpathSync(selected.executable);
  const record = {
    version: 1,
    configuration,
    checkout: expected.checkout,
    target: expected.host,
    profile: "test",
    defaultFeatures: false,
    enabledFeatures: [],
    command: ["cargo", ...args],
    rustcVersion: expected.rustcVersion,
    targetDirectory: expected.targetDirectory,
    executable,
    executableSha256: digest(fs.readFileSync(executable)),
    compilerRecord: {
      packageId: selected.package_id,
      name: selected.target.name,
      kind: selected.target.kind,
      test: selected.profile.test,
      features: selected.features,
      optLevel: selected.profile.opt_level,
    },
  };
  validateRecord(record, expected);
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, JSON.stringify(record, null, 2) + "\n", {
    flag: "wx",
  });
  return executable;
}
function preparePeerForTests(selected, options = {}) {
  const env = options.env || process.env;
  if (
    !selected.some((file) => file.replaceAll("\\", "/").includes("/tests/e2e/"))
  )
    return;
  if (env.KIKI_E2E_LIVE_CORE === "1") return;
  return env.KIKI_RIO_E2E_PEER_MANIFEST
    ? verifyCorePeer(options)
    : prepareCorePeer(options);
}
module.exports = {
  preparePeerForTests,
  buildArgs,
  selectPeer,
  validateRecord,
  prepareCorePeer,
  verifyCorePeer,
  manifestFile,
  facts,
};
if (require.main === module) {
  const diagnosticsParent = path.join(repositoryRoot, "target/ci");
  fs.mkdirSync(diagnosticsParent, { recursive: true });
  const diagnostics = fs.mkdtempSync(
    path.join(diagnosticsParent, "rio-peer-build-"),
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

  assert.equal(
    process.argv.length,
    2,
    "Usage: node rio/scripts/prepare-core-peer.cjs",
  );
  console.log(prepareCorePeer({ onBuildOutput }));
}
