const assert = require("node:assert/strict");
const { lstatSync, readFileSync, writeFileSync } = require("node:fs");
const { isAbsolute, join } = require("node:path");

// These are the unquoted destination forms emitted by the enclosing Xcode
// archive command. Do not treat arbitrary brace-leading prose as ignorable.
function isXcodeDestination(line) {
  const uuid = "[A-F0-9]{8}(?:-[A-F0-9]{4}){3}-[A-F0-9]{12}";
  const version = "[0-9]+(?:\\.[0-9]+){1,2}";
  const forms = [
    `platform:iOS Simulator, arch:arm64, id:${uuid}, OS:${version}, name:[^{}\\"\\r\\n,:]+`,
    "platform:iOS Simulator, id:dvtdevice-DVTiOSDeviceSimulatorPlaceholder-iphonesimulator:placeholder, name:Any iOS Simulator Device",
    "platform:iOS, id:dvtdevice-DVTiPhonePlaceholder-iphoneos:placeholder, name:Any iOS Device",
    'platform:iOS, arch:arm64, id:[A-F0-9]{8}-[A-F0-9]{16}, name:[^{}"\\r\\n,:]+',
    `platform:visionOS Simulator, arch:arm64, variant:Designed for \\[iPad,iPhone\\], id:${uuid}, OS:${version}, name:Apple Vision Pro`,
    "platform:macOS, arch:arm64, variant:Designed for \\[iPad,iPhone\\], id:[A-F0-9]{8}-[A-F0-9]{16}, name:My Mac",
    `platform:macOS, arch:undefined_arch, variant:Designed for \\[iPad,iPhone\\], id:[a-f0-9]{40}, name:My Mac, error:[^{}\\"\\r\\n,:]+`,
  ];
  return forms.some((form) => new RegExp(`^\\{ ${form} +\\}$`).test(line));
}

// Diagnostics earn no compiler credit. Track only lexical framing, including
// strings split by the outer stream, without joining or repairing required JSON.
function scanDiagnostic(line, frame) {
  for (let i = 0; i < line.length; i++) {
    const char = line[i];
    if (frame.string) {
      if (frame.escape) frame.escape = false;
      else if (char === "\\") frame.escape = true;
      else if (char === '"') frame.string = false;
    } else if (char === '"') frame.string = true;
    else if (char === "{" || char === "[") frame.stack.push(char);
    else if (char === "}" || char === "]") {
      assert.equal(
        frame.stack.pop(),
        char === "}" ? "{" : "[",
        "Mismatched diagnostic framing",
      );
      if (frame.stack.length === 0) {
        assert(!line.slice(i + 1).trim(), "Trailing diagnostic content");
        return undefined;
      }
    }
  }
  return frame;
}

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
  let diagnostic;
  let closed = false;
  for (const physicalLine of text.split(/\r?\n/)) {
    const line = physicalLine.trimStart();
    if (diagnostic) {
      assert(!line.startsWith("{"), "New record inside diagnostic frame");
      diagnostic = scanDiagnostic(physicalLine, diagnostic);
      continue;
    }
    if (!line.startsWith("{")) continue;
    if (isXcodeDestination(line)) continue;
    if (/^\{\s*"reason"\s*:\s*"compiler-message"\s*[,}]/.test(line)) {
      assert(!closed, "Trailing or mixed compiler records");
      diagnostic = scanDiagnostic(line, {
        stack: [],
        string: false,
        escape: false,
      });
      continue;
    }
    const value = JSON.parse(line);
    assert(value && typeof value === "object", "Invalid compiler JSON");
    if (!Object.hasOwn(value, "reason")) continue;
    assert(reasons.has(value.reason), "Unknown Cargo message reason");
    assert(!closed, "Trailing or mixed compiler records");
    closed = value.reason === "build-finished";
    // Complete diagnostic JSON with a different property order is still
    // excluded, but cannot bypass the post-closure check above.
    if (value.reason !== "compiler-message") messages.push(value);
  }
  assert(!diagnostic, "Incomplete diagnostic framing");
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
