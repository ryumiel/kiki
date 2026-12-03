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

// Reduced from the retained syn diagnostic: an outer-stream LF splits text
// inside a nested span, while Xcode writes destination rows to stderr.
const splitDiagnostic =
  '{"reason":"compiler-message","package_id":"syn@2.0.114","message":{"spans":[{"text":[{"text":"    \\"-=\\"        \n  pub struct MinusEq/2"}]}]}}';
const arm64MacDestination =
  "{ platform:macOS, arch:arm64, variant:Designed for [iPad,iPhone], id:00008132-000919910EC1801C, name:My Mac }";
// Field order and UDID shape from Xcode's connected iPhone destination.
const physicalIosDestination =
  "{ platform:iOS, arch:arm64, id:00000000-0123456789ABCDEF, name:Operator’s iPhone Mini }";
const destinations = [
  physicalIosDestination,
  "{ platform:iOS Simulator, arch:arm64, id:001889B9-3951-4933-87D0-B89FF8D561D9, OS:26.1, name:iPhone 17 Pro Max }",
  "{ platform:iOS Simulator, id:dvtdevice-DVTiOSDeviceSimulatorPlaceholder-iphonesimulator:placeholder, name:Any iOS Simulator Device }",
  "{ platform:iOS, id:dvtdevice-DVTiPhonePlaceholder-iphoneos:placeholder, name:Any iOS Device }",
  "{ platform:macOS, arch:undefined_arch, variant:Designed for [iPad,iPhone], id:0b2445f6b48a7c0670366b9929cb53561bd744b1, name:My Mac, error:Xcode doesn’t support My Mac’s macOS 15.8.2 (24H232).  }",
  arm64MacDestination,
  "{ platform:visionOS Simulator, arch:arm64, variant:Designed for [iPad,iPhone], id:36223E31-67C6-43D8-9A57-9A4093A7EBE4, OS:2.5, name:Apple Vision Pro }",
];

test("capture excludes physically split diagnostics and actual Xcode destination forms", () => {
  const result = captureCargoOutput(
    `${splitDiagnostic}\n${message}\n${finished}\n${destinations.join("\n")}`,
  );
  assert.equal(result.compilerMessages, `${message}\n${finished}`);
  assert.equal(result.compilerArtifactCount, 1);
});

test("diagnostic framing tracks escaped quotes, backslashes and nested arrays", () => {
  const diagnostic = JSON.stringify({
    reason: "compiler-message",
    message: { spans: [{ text: 'braces { [ ] } quote " slash \\ tail' }] },
  });
  for (const index of [
    diagnostic.indexOf("tail"),
    diagnostic.indexOf("\\") + 1,
    diagnostic.indexOf('"spans":') + '"spans":'.length,
  ]) {
    const split = `${diagnostic.slice(0, index)}\n${diagnostic.slice(index)}`;
    assert.equal(
      captureCargoOutput(`${split}\n${message}\n${finished}`).compilerMessages,
      `${message}\n${finished}`,
    );
  }
  assert.equal(
    captureCargoOutput(`${diagnostic}\n${message}\n${finished}`)
      .compilerMessages,
    `${message}\n${finished}`,
  );
});

for (const [name, diagnostic] of [
  ["unfinished string", '{"reason":"compiler-message","message":"unfinished'],
  ["unfinished nesting", '{"reason":"compiler-message","message":{"spans":[]'],
  ["mismatched nesting", '{"reason":"compiler-message","message":[}]}'],
  ["suffix", `${splitDiagnostic} unexpected`],
  ["same-line required record", `${splitDiagnostic}${message}`],
  [
    "new required header in string",
    `{"reason":"compiler-message","message":"text\n${message}\ntail"}`,
  ],
  [
    "new malformed header in string",
    '{"reason":"compiler-message","message":"text\n  {"reason":\ntail"}',
  ],
  [
    "new object in nesting",
    '{"reason":"compiler-message","message":[\n  {"text":"nested"}]}',
  ],
])
  test(`capture rejects diagnostic ${name}`, () =>
    assert.throws(() =>
      captureCargoOutput(`${diagnostic}\n${message}\n${finished}`),
    ));

test("omitted diagnostics still reject records after build closure", () => {
  for (const diagnostic of [splitDiagnostic, '{"reason":"compiler-message"}'])
    assert.throws(
      () => captureCargoOutput(`${message}\n${finished}\n${diagnostic}`),
      /Trailing or mixed compiler records/,
    );
});

for (const [name, row] of [
  ["arbitrary brace prose", "{ unrelated build prose }"],
  [
    "quoted destination key",
    destinations[0].replace("platform:", '"platform":'),
  ],
  ["inner curly", destinations[0].replace("iPhone", "{iPhone}")],
  ["unknown field", destinations[0].replace("name:", "unknown:")],
  ["destination suffix", `${destinations[0]} trailing`],
  [
    "invalid Mac destination ID",
    arm64MacDestination.replace("000919910EC1801C", "invalid"),
  ],
  [
    "unknown Mac destination field",
    arm64MacDestination.replace("name:My Mac", "name:My Mac, extra:unexpected"),
  ],
  [
    "invalid physical iOS destination ID",
    physicalIosDestination.replace("0123456789ABCDEF", "0123456789ABCDE"),
  ],
  [
    "unknown physical iOS destination field",
    physicalIosDestination.replace("Mini", "Mini, extra:unexpected"),
  ],
  ["truncated artifact", message.slice(0, -1)],
  ["split artifact", message.replace('"features":', '"features":\n')],
  ["malformed script", '{"reason":"build-script-executed",}'],
  ["truncated closure", finished.slice(0, -1)],
])
  test(`capture rejects ${name} without required-record repair`, () =>
    assert.throws(() => captureCargoOutput(`${row}\n${message}\n${finished}`)));

test("unrelated JSON and diagnostic nested records cannot supply compiler credit", () => {
  const unrelated = JSON.stringify({
    nested: [artifact, JSON.parse(finished)],
  });
  const diagnostic = JSON.stringify({
    reason: "compiler-message",
    nested: [artifact, JSON.parse(finished)],
  });
  for (const row of [unrelated, diagnostic]) {
    assert.throws(
      () => captureCargoOutput(`${row}\n${finished}`),
      /Missing compiler artifacts/,
    );
    assert.equal(
      captureCargoOutput(`${row}\n${message}\n${finished}`).compilerMessages,
      `${message}\n${finished}`,
    );
  }
});

test("invalid framing retains raw bytes without producing a receipt", () => {
  const directory = mkdtempSync(join(tmpdir(), "kiki-build-framing-"));
  try {
    const stdout = `${message}\n${finished}\n${splitDiagnostic}`;
    const stderr = destinations.join("\n");
    retainBuildOutput(directory, "app", stdout, stderr);
    assert.throws(() =>
      saveBuildCapture(directory, "app", invocation, { code: 0, signal: null }),
    );
    assert(!existsSync(join(directory, "app.build.json")));
    assert.equal(
      readFileSync(join(directory, "app.stdout.log"), "utf8"),
      stdout,
    );
    assert.equal(
      readFileSync(join(directory, "app.stderr.log"), "utf8"),
      stderr,
    );
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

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
