const fs = require("node:fs");
const { createHash } = require("node:crypto");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const cargoTimings = require("../../scripts/cargo-timings.cjs");
const { verifyFixtureArtifact } = require("./unified-state-artifact.cjs");

const repositoryRoot = path.resolve(__dirname, "../..");
const unifiedStateFixturePath = path.join(
  repositoryRoot,
  "contracts",
  "fixtures",
  "unified-state-full.json",
);
const generatorArgs = [
  "test",
  "--locked",
  "-p",
  "kiki-api",
  "--lib",
  "server::tests::test_write_unified_state_fixture",
  "--",
  "--exact",
];

const requireReadableFixture = (fileSystem, message) => {
  try {
    if (!fileSystem.statSync(unifiedStateFixturePath).isFile()) {
      throw new Error("fixture is not a regular file");
    }
    fileSystem.accessSync(unifiedStateFixturePath, fileSystem.constants.R_OK);
  } catch (error) {
    throw new Error(`${message}: ${unifiedStateFixturePath}. ${error.message}`);
  }
};

const resolveMode = (env) => {
  const mode = env.KIKI_UNIFIED_STATE_FIXTURE_MODE;
  if (mode === undefined || mode === "generate") return "generate";
  if (mode === "artifact" || mode === "local-validation") return mode;

  throw new Error(
    "KIKI_UNIFIED_STATE_FIXTURE_MODE must be unset, 'generate', 'artifact', or 'local-validation'.",
  );
};

const generatorFailure = (reason) =>
  new Error(
    `Failed to generate unified-state fixture at ${unifiedStateFixturePath}: ` +
      `${reason}. Run the Rio state-client integration test from ${repositoryRoot}.`,
  );

const prepareUnifiedStateFixture = ({
  env = process.env,
  fileSystem = fs,
  runCommand = spawnSync,
  verifyArtifact = verifyFixtureArtifact,
} = {}) => {
  const mode = resolveMode(env);

  if (mode === "artifact") {
    requireReadableFixture(
      fileSystem,
      "Artifact mode requires a readable unified-state fixture",
    );
    verifyArtifact({ root: repositoryRoot, env });
    return unifiedStateFixturePath;
  }

  if (mode === "local-validation") {
    const fixture = env.KIKI_LOCAL_UNIFIED_STATE_FIXTURE;
    const expected = env.KIKI_LOCAL_UNIFIED_STATE_FIXTURE_SHA256;
    if (
      !fixture ||
      !path.isAbsolute(fixture) ||
      !/^[0-9a-f]{64}$/.test(expected ?? "") ||
      !fileSystem.lstatSync(fixture).isFile()
    ) {
      throw new Error(
        "Local validation requires a run-scoped Unified State fixture and digest",
      );
    }
    const digest = createHash("sha256")
      .update(fileSystem.readFileSync(fixture))
      .digest("hex");
    if (digest !== expected)
      throw new Error("Local Unified State fixture digest mismatch");
    return fixture;
  }

  try {
    fileSystem.rmSync(unifiedStateFixturePath, { force: true });
  } catch (error) {
    throw generatorFailure(`could not remove stale output (${error.message})`);
  }

  let result;
  try {
    result = runCommand("cargo", cargoTimings(generatorArgs, env), {
      cwd: repositoryRoot,
      env: {
        ...env,
        KIKI_UNIFIED_STATE_FIXTURE_OUTPUT: unifiedStateFixturePath,
      },
      stdio: "inherit",
    });
  } catch (error) {
    throw generatorFailure(`could not launch generator (${error.message})`);
  }

  if (result.error) {
    throw generatorFailure(
      `could not launch generator (${result.error.message})`,
    );
  }
  if (result.status !== 0) {
    throw generatorFailure(
      result.signal
        ? `generator ended with signal ${result.signal}`
        : `generator exited with status ${result.status}`,
    );
  }

  try {
    requireReadableFixture(
      fileSystem,
      "Generator completed without creating a readable unified-state fixture",
    );
  } catch (error) {
    throw generatorFailure(error.message);
  }
  return unifiedStateFixturePath;
};

module.exports = {
  prepareUnifiedStateFixture,
  unifiedStateFixturePath,
};
