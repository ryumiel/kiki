import assert from "node:assert/strict";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import evidence from "./apple-build-evidence.cjs";

const {
  captureCargoOutput,
  captureJourneyPhases,
  retainBuildOutput,
  saveBuildCapture,
  validateBuildCapture,
} = evidence;
const artifact = {
  reason: "compiler-artifact",
  package_id:
    "registry+https://github.com/rust-lang/crates.io-index#tauri@2.12.0",
  target: { name: "tauri", kind: ["lib"] },
  profile: { test: false },
  features: ["custom-protocol"],
  filenames: ["/synthetic/libtauri.rlib"],
  executable: null,
};
const message = JSON.stringify(artifact);
const finished = JSON.stringify({ reason: "build-finished", success: true });
const invocation = {
  checkout: "a".repeat(40),
  host: "aarch64-apple-darwin",
  cwd: process.cwd(),
  command: ["synthetic-cargo", "build", "--message-format=json"],
};

test("mixed tool output retains dependency compiler identity without inventing configuration credit", () => {
  const result = captureCargoOutput(
    `frontend build\n{"progress":1}\n${message}\n${finished}\narchive success\n`,
  );
  assert.equal(result.compilerArtifactCount, 1);
  assert.deepEqual(
    JSON.parse(result.compilerMessages.split("\n")[0]),
    artifact,
  );
  assert(!Object.hasOwn(result, "laneQualified"));
  assert(!Object.hasOwn(result, "configuration"));
});
for (const [name, text] of [
  ["empty", ""],
  ["missing artifact", finished],
  ["partial", message],
  ["trailing compiler record", `${message}\n${finished}\n${message}`],
  ["failed", `${message}\n{"reason":"build-finished","success":false}`],
  ["multiple invocations", `${message}\n${finished}\n${message}\n${finished}`],
  ["unknown reason", `${message}\n{"reason":"unreviewed"}\n${finished}`],
  ["malformed JSON", `${message}\n{"reason":\n${finished}`],
  ["prefixed Xcode output", `prefix: ${message}\nprefix: ${finished}`],
])
  test(`capture rejects ${name}`, () =>
    assert.throws(() => captureCargoOutput(text)));

test("capture preserves original streams and exclusive invocation association", () => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-build-capture-"));
  try {
    retainBuildOutput(
      directory,
      "app",
      `frontend\n${message}\n`,
      `${finished}\n`,
    );
    const { file, receipt } = saveBuildCapture(directory, "app", invocation, {
      code: 0,
      signal: null,
    });
    assert.deepEqual(receipt.invocation, invocation);
    assert.equal(receipt.buildFinished.success, true);
    assert.deepEqual(JSON.parse(readFileSync(file, "utf8")), receipt);
    assert.equal(
      readFileSync(join(directory, "app.stdout.log"), "utf8"),
      `frontend\n${message}\n`,
    );
    assert.throws(
      () =>
        saveBuildCapture(directory, "app", invocation, {
          code: 0,
          signal: null,
        }),
      /EEXIST/,
    );
    assert.throws(
      () => retainBuildOutput(directory, "app", "new", "new"),
      /EEXIST/,
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
test("invalid context or output paths and symlink streams cannot produce a receipt", () => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-build-invalid-"));
  try {
    assert.throws(() => validateBuildCapture("relative", "app", invocation));
    assert.throws(() => validateBuildCapture(directory, "../app", invocation));
    for (const patch of [
      { checkout: "0".repeat(40) },
      { checkout: "" },
      { host: "" },
      { cwd: "relative" },
      { command: [] },
    ])
      assert.throws(() =>
        validateBuildCapture(directory, "app", { ...invocation, ...patch }),
      );
    writeFileSync(join(directory, "real"), `${message}\n${finished}\n`);
    symlinkSync(join(directory, "real"), join(directory, "app.stdout.log"));
    writeFileSync(join(directory, "app.stderr.log"), "");
    assert.throws(
      () =>
        saveBuildCapture(directory, "app", invocation, {
          code: 0,
          signal: null,
        }),
      /regular file/,
    );
    assert(!existsSync(join(directory, "app.build.json")));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});
test("actual journey witnesses retain names and reject duplicates without owning the expected phase set", () => {
  assert.deepEqual(
    captureJourneyPhases("banner\nPASS actual first\nPASS actual second\n"),
    [
      { name: "PASS actual first", outcome: "ok" },
      { name: "PASS actual second", outcome: "ok" },
    ],
  );
  assert.throws(
    () => captureJourneyPhases("PASS repeated\nPASS repeated\n"),
    /Duplicate/,
  );
  assert.throws(() => captureJourneyPhases("no outcomes"), /Missing/);
  assert.throws(() => captureJourneyPhases("PASS "), /Empty/);
});
