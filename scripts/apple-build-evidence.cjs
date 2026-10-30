const assert = require("node:assert/strict");
const { lstatSync, readFileSync, writeFileSync } = require("node:fs");
const { isAbsolute, join } = require("node:path");

// Acquisition only: the shared coverage owner decides configuration/role
// membership and qualification. Preserve dependency records as well as workspace
// records; wrapper intent does not establish actual compiler features.
function captureCargoOutput(text) {
  const messages = [];
  const reasons = new Set([
    "compiler-artifact",
    "compiler-message",
    "build-script-executed",
    "build-finished",
  ]);
  for (const line of text.split(/\r?\n/)) {
    if (!line.trimStart().startsWith("{")) continue;
    const value = JSON.parse(line);
    assert(value && typeof value === "object", "Invalid compiler JSON");
    if (!Object.hasOwn(value, "reason")) continue;
    assert(reasons.has(value.reason), "Unknown Cargo message reason");
    messages.push(value);
  }
  const finished = messages.filter((m) => m.reason === "build-finished");
  assert.equal(finished.length, 1, "Expected one complete Cargo invocation");
  assert.equal(finished[0].success, true, "Cargo compilation failed");
  assert.equal(
    messages.at(-1)?.reason,
    "build-finished",
    "Trailing or mixed compiler records",
  );
  const artifacts = messages.filter((m) => m.reason === "compiler-artifact");
  assert(artifacts.length > 0, "Missing compiler artifacts");
  for (const artifact of artifacts) {
    assert.equal(typeof artifact.package_id, "string");
    assert(Array.isArray(artifact.features));
    assert.equal(typeof artifact.profile?.test, "boolean");
    assert(Array.isArray(artifact.target?.kind));
    assert.equal(typeof artifact.target.name, "string");
    assert(Array.isArray(artifact.filenames));
  }
  return {
    compilerMessages: messages
      .map((message) => JSON.stringify(message))
      .join("\n"),
    compilerArtifactCount: artifacts.length,
    buildFinished: finished[0],
  };
}

function capturePath(directory, name, suffix) {
  assert(isAbsolute(directory), "Capture directory must be absolute");
  const stat = lstatSync(directory);
  assert(
    stat.isDirectory() && !stat.isSymbolicLink(),
    "Capture directory must be real",
  );
  assert(/^[a-z0-9-]+$/.test(name), "Invalid capture name");
  return join(directory, `${name}.${suffix}`);
}

function validateBuildCapture(directory, name, invocation) {
  capturePath(directory, name, "build.json");
  assert(
    /^[a-f0-9]{40}$/.test(invocation.checkout) &&
      !/^0+$/.test(invocation.checkout),
    "Current checkout required",
  );
  assert(isAbsolute(invocation.cwd), "Actual working directory required");
  assert(
    typeof invocation.host === "string" &&
      /^[a-z0-9_-]+$/.test(invocation.host),
    "Actual Rust host required",
  );
  assert(
    Array.isArray(invocation.command) &&
      invocation.command.length > 1 &&
      invocation.command.every((arg) => typeof arg === "string"),
    "Actual command required",
  );
}

function retainBuildOutput(directory, name, stdout, stderr) {
  for (const [stream, text] of [
    ["stdout", stdout],
    ["stderr", stderr],
  ])
    writeFileSync(capturePath(directory, name, `${stream}.log`), text, {
      flag: "wx",
    });
}

function saveBuildCapture(
  directory,
  name,
  invocation,
  processResult,
  selectedExecutable,
) {
  validateBuildCapture(directory, name, invocation);
  const read = (stream) => {
    const file = capturePath(directory, name, `${stream}.log`);
    const stat = lstatSync(file);
    assert(
      stat.isFile() && !stat.isSymbolicLink(),
      "Capture stream must be a regular file",
    );
    return readFileSync(file, "utf8");
  };
  // Xcode may place child output in either outer stream. Keep the originals;
  // reject multiple build-finished messages rather than merge build contexts.
  const captured = captureCargoOutput(`${read("stdout")}\n${read("stderr")}`);
  const receipt = {
    version: 1,
    invocation,
    processResult,
    ...captured,
    ...(selectedExecutable === undefined ? {} : { selectedExecutable }),
  };
  const file = capturePath(directory, name, "build.json");
  writeFileSync(file, `${JSON.stringify(receipt, null, 2)}\n`, { flag: "wx" });
  return { file, receipt };
}

function captureJourneyPhases(text) {
  const phases = text
    .split(/\r?\n/)
    .filter((line) => line.startsWith("PASS "))
    .map((line) => ({ name: line, outcome: "ok" }));
  assert(phases.length > 0, "Missing journey outcomes");
  assert(
    phases.every((phase) => phase.name.slice(5).trim().length > 0),
    "Empty journey outcome",
  );
  assert.equal(
    new Set(phases.map((phase) => phase.name)).size,
    phases.length,
    "Duplicate journey outcome",
  );
  // The shared manifest owns the expected phase set. This is actual output only;
  // the parent must call it only after the full command and cleanup succeed.
  return phases;
}

module.exports = {
  captureCargoOutput,
  validateBuildCapture,
  retainBuildOutput,
  saveBuildCapture,
  captureJourneyPhases,
};
