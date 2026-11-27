const assert = require("node:assert/strict");
const fs = require("node:fs");
const cargoTimings = require("../../scripts/cargo-timings.cjs");
const path = require("node:path");
const { createHash } = require("node:crypto");
const { execFileSync, spawnSync } = require("node:child_process");

const repositoryRoot = path.resolve(__dirname, "../..");
const configuration = Object.freeze({
  configuration: "linux-unified-state-fixture-v1",
  producer: "unified-state-fixture",
  target: "x86_64-unknown-linux-gnu",
  packages: Object.freeze(["kiki-api"]),
  defaultFeatures: false,
  enabledFeatures: Object.freeze([]),
  profile: "test",
});
const generatorArgs = [
  "test",
  "--locked",
  "--target",
  configuration.target,
  "-p",
  "kiki-api",
  "--lib",
  "--no-default-features",
  "server::tests::test_write_unified_state_fixture",
  "--",
  "--exact",
];
const schemaPaths = [
  "contracts/unified-state.schema.json",
  "contracts/schemas/telemetry-payload.schema.json",
];
const payloadPath = "contracts/fixtures/unified-state-full.json";
const provenancePath = "contracts/fixtures/unified-state-provenance.json";
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
function keys(value, expected) {
  assert(
    value && typeof value === "object" && !Array.isArray(value),
    "Expected fixture provenance object",
  );
  assert.deepEqual(
    Object.keys(value).sort(),
    [...expected].sort(),
    "Unknown or missing fixture provenance fields",
  );
}
function expectedRun(root, env, git = execFileSync) {
  assert.equal(
    env.GITHUB_REPOSITORY,
    "ryumiel/kiki",
    "Expected Kiki repository",
  );
  for (const name of ["GITHUB_RUN_ID", "GITHUB_RUN_ATTEMPT"])
    assert(
      typeof env[name] === "string" && /^[1-9][0-9]*$/.test(env[name]),
      `Missing current ${name}`,
    );
  assert(
    typeof env.KIKI_FIXTURE_EXPECTED_CHECKOUT === "string" &&
      /^[a-f0-9]{40}$/.test(env.KIKI_FIXTURE_EXPECTED_CHECKOUT) &&
      !/^0+$/.test(env.KIKI_FIXTURE_EXPECTED_CHECKOUT),
    "Missing independently selected fixture checkout",
  );
  const checkout = git("git", ["rev-parse", "HEAD"], {
    cwd: root,
    encoding: "utf8",
  }).trim();
  assert(
    /^[a-f0-9]{40}$/.test(checkout) && !/^0+$/.test(checkout),
    "Invalid actual fixture checkout",
  );
  assert.equal(
    checkout,
    env.KIKI_FIXTURE_EXPECTED_CHECKOUT,
    "Actual fixture checkout differs from selector",
  );
  return {
    repository: env.GITHUB_REPOSITORY,
    runId: env.GITHUB_RUN_ID,
    runAttempt: env.GITHUB_RUN_ATTEMPT,
    checkout,
  };
}
function regular(root, relative) {
  const file = path.join(root, relative);
  assert(
    fs.lstatSync(file).isFile(),
    `Fixture input must be a regular file: ${relative}`,
  );
  return fs.readFileSync(file);
}
function schemaHashes(root) {
  return Object.fromEntries(
    schemaPaths.map((p) => [p, sha256(regular(root, p))]),
  );
}
function declaredRust(root) {
  const source = regular(root, "rust-toolchain.toml").toString();
  const version = source.match(
    /^channel\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"/m,
  )?.[1];
  assert(version, "Missing declared Rust release");
  return version;
}
function validateProvenance(record, expected, bytes, schemas, rustRelease) {
  keys(record, [
    "version",
    "repository",
    "runId",
    "runAttempt",
    "checkout",
    ...Object.keys(configuration),
    "command",
    "fixtureSha256",
    "schemasSha256",
    "rustcVersion",
  ]);
  assert.equal(record.version, 1, "Unknown fixture provenance version");
  for (const [key, value] of Object.entries(expected))
    assert.equal(record[key], value, `Changed fixture ${key}`);
  for (const [key, value] of Object.entries(configuration))
    assert.deepEqual(
      record[key],
      value,
      `Changed fixture configuration: ${key}`,
    );
  assert.deepEqual(
    record.command,
    ["cargo", ...generatorArgs],
    "Changed fixture generator command",
  );
  assert.equal(
    record.fixtureSha256,
    sha256(bytes),
    "Fixture payload digest mismatch",
  );
  assert.deepEqual(
    record.schemasSha256,
    schemas,
    "Fixture schema digest mismatch",
  );
  assert(
    typeof record.rustcVersion === "string" &&
      record.rustcVersion.startsWith(`rustc ${rustRelease} (`),
    "Fixture Rust release differs from declared toolchain",
  );
  const payload = JSON.parse(bytes.toString());
  assert(
    payload && typeof payload === "object" && !Array.isArray(payload),
    "Expected serialized state object",
  );
  return record;
}
function verifyFixtureArtifact({
  root = repositoryRoot,
  env = process.env,
  git = execFileSync,
} = {}) {
  const expected = expectedRun(root, env, git);
  const payload = regular(root, payloadPath);
  const provenance = JSON.parse(regular(root, provenancePath).toString());
  return validateProvenance(
    provenance,
    expected,
    payload,
    schemaHashes(root),
    declaredRust(root),
  );
}
function produceFixtureArtifact({
  root = repositoryRoot,
  env = process.env,
  git = execFileSync,
  run = spawnSync,
  onGeneratorOutput = () => {},
} = {}) {
  const expected = expectedRun(root, env, git);
  const schemas = schemaHashes(root),
    release = declaredRust(root);
  fs.rmSync(path.join(root, payloadPath), { force: true });
  fs.rmSync(path.join(root, provenancePath), { force: true });
  const result = run("cargo", cargoTimings(generatorArgs, env), {
    cwd: root,
    env: {
      ...env,
      KIKI_UNIFIED_STATE_FIXTURE_OUTPUT: path.join(root, payloadPath),
    },
    encoding: "utf8",
    maxBuffer: 16 * 1024 * 1024,
    timeout: 600_000,
  });
  onGeneratorOutput(result);
  assert(
    !result.error && result.status === 0 && !result.signal,
    `Fixture generator failed: ${result.error?.message ?? String(result.stderr).slice(-4096)}`,
  );
  assert(
    /^test server::tests::test_write_unified_state_fixture \.\.\. ok$/m.test(
      result.stdout,
    ) && /test result: ok\. 1 passed; 0 failed; 0 ignored;/.test(result.stdout),
    "Fixture generator did not execute exactly the required test",
  );
  const rustcVersion = git("rustc", ["--version"], {
    cwd: root,
    encoding: "utf8",
  }).trim();
  assert.deepEqual(
    expectedRun(root, env, git),
    expected,
    "Fixture source changed during generation",
  );
  assert.deepEqual(
    schemaHashes(root),
    schemas,
    "Fixture schemas changed during generation",
  );
  const bytes = regular(root, payloadPath);
  const record = {
    version: 1,
    ...expected,
    ...configuration,
    command: ["cargo", ...generatorArgs],
    fixtureSha256: sha256(bytes),
    schemasSha256: schemas,
    rustcVersion,
  };
  validateProvenance(record, expected, bytes, schemas, release);
  fs.writeFileSync(
    path.join(root, provenancePath),
    JSON.stringify(record, null, 2) + "\n",
    { flag: "wx" },
  );
  return record;
}
module.exports = {
  configuration,
  generatorArgs,
  payloadPath,
  provenancePath,
  expectedRun,
  validateProvenance,
  verifyFixtureArtifact,
  produceFixtureArtifact,
  sha256,
};
if (require.main === module) {
  assert.equal(
    process.argv.length,
    3,
    "Usage: node rio/scripts/unified-state-artifact.cjs produce|verify",
  );
  if (process.argv[2] === "produce") {
    assert.equal(
      process.platform,
      "linux",
      "Fixture producer requires actual Linux",
    );
    assert.equal(process.arch, "x64", "Fixture producer requires x86_64");
    assert.equal(
      process.env.GITHUB_JOB,
      configuration.producer,
      "Unexpected fixture producer job",
    );
    produceFixtureArtifact({
      onGeneratorOutput: (result) => {
        process.stdout.write(result.stdout || "");
        process.stderr.write(result.stderr || "");
      },
    });
  } else {
    assert.equal(process.argv[2], "verify");
    verifyFixtureArtifact();
  }
}
