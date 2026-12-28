import assert from "node:assert/strict";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";

const root = fileURLToPath(new URL("../", import.meta.url));
const require = createRequire(import.meta.url);

test("routine fixture and peer Cargo processes inherit caching without masking compilation failure", (t) => {
  const directory = fs.mkdtempSync(path.join(tmpdir(), "kiki-cache-child-"));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  for (const file of [
    "rust-toolchain.toml",
    "crates/kiki-runtime/Cargo.toml",
    "contracts/unified-state.schema.json",
    "contracts/schemas/telemetry-payload.schema.json",
  ]) {
    const target = path.join(directory, file);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.copyFileSync(path.join(root, file), target);
  }
  fs.mkdirSync(path.join(directory, "contracts/fixtures"));
  const head = "a".repeat(40);
  const version = fs
    .readFileSync(path.join(root, "rust-toolchain.toml"), "utf8")
    .match(/^channel = "([^"]+)"/m)[1];
  const env = {
    RUSTC_WRAPPER: "sccache",
    SCCACHE_GHA_ENABLED: "true",
    SCCACHE_GHA_RW_MODE: "READ_ONLY",
    CARGO_INCREMENTAL: "0",
    GITHUB_REPOSITORY: "ryumiel/kiki",
    GITHUB_RUN_ID: "1",
    GITHUB_RUN_ATTEMPT: "1",
    KIKI_FIXTURE_EXPECTED_CHECKOUT: head,
  };
  const facts = (command) =>
    command === "git"
      ? head
      : `rustc ${version} (test)\nhost: x86_64-unknown-linux-gnu\n`;
  let calls = 0;
  const build = (command, args, options) => {
    calls++;
    assert.equal(command, "cargo");
    assert(args.includes("--locked"));
    for (const name of [
      "RUSTC_WRAPPER",
      "SCCACHE_GHA_ENABLED",
      "SCCACHE_GHA_RW_MODE",
      "CARGO_INCREMENTAL",
    ])
      assert.equal(options.env[name], env[name]);
    return {
      status: 27,
      stderr: "declared compiler failure",
      stdout: "",
      signal: null,
    };
  };
  const { produceFixtureArtifact } = require("./unified-state-artifact.cjs");
  assert.throws(
    () =>
      produceFixtureArtifact({ root: directory, env, git: facts, run: build }),
    /Fixture generator failed.*declared compiler failure/,
  );
  const { prepareCorePeer } = require("./prepare-core-peer.cjs");
  assert.throws(
    () => prepareCorePeer({ root: directory, env, run: facts, build }),
    /Prebuilding Rio peer failed.*declared compiler failure/,
  );
  assert.equal(calls, 2);
  assert(
    !fs.existsSync(
      path.join(directory, "contracts/fixtures/unified-state-provenance.json"),
    ),
  );
  assert(!fs.existsSync(path.join(directory, "target/ci/rio-peer.json")));
});

test("only existing routine compiler jobs install caching before their compiler commands", () => {
  const ci = fs.readFileSync(
    path.join(root, ".github/workflows/ci.yml"),
    "utf8",
  );
  const jobs = [
    ...ci.matchAll(/^  ([\w-]+):\n([\s\S]*?)(?=^  [\w-]+:\n|$(?![\s\S]))/gm),
  ];
  const cached = jobs.filter(([, , body]) =>
    body.includes("uses: ./.github/actions/setup-rust-cache"),
  );
  assert.deepEqual(
    cached.map(([, id]) => id),
    ["linux-rust", "unified-state-fixture", "typescript-tests"],
  );
  for (const [, id, body] of cached) {
    const compiler =
      id === "linux-rust"
        ? "cargo test --timings --locked -p kiki-api -p kiki-dcs -p kiki-test-util"
        : id === "unified-state-fixture"
          ? "node scripts/unified-state-artifact.cjs produce"
          : "node scripts/prepare-core-peer.cjs";
    assert(
      body.indexOf("uses: ./.github/actions/setup-rust-cache") <
        body.indexOf(compiler),
    );
    assert.match(
      body,
      /name: Observe compiler cache activity\n        if: (?:\$\{\{ )?always\(\)(?: \}\})?\n        continue-on-error: true\n        run: sccache --show-stats/,
    );
  }
  const audits = fs.readFileSync(
    path.join(root, ".github/workflows/audits.yml"),
    "utf8",
  );
  const cargoAudit = audits
    .split("  audit-cargo:\n")[1]
    .split("  audit-root:\n")[0];
  assert.doesNotMatch(audits, /setup-rust-cache|sccache|cargo install /);
  assert.match(cargoAudit, /cargo-bins\/cargo-binstall@[a-f0-9]{40}/);
  assert.match(cargoAudit, /verify-attestation: 'true'/);
  assert.match(cargoAudit, /cargo binstall cargo-audit --version '=0\.22\.1'/);
  assert.match(
    cargoAudit,
    /--strategies crate-meta-data --target x86_64-unknown-linux-gnu/,
  );
  assert.match(
    cargoAudit,
    /--pkg-url 'https:\/\/github\.com\/RustSec\/rustsec\/releases\/download\//,
  );
  assert.match(
    cargoAudit,
    /[a-f0-9]{64}  \$bin\/cargo-audit" \| sha256sum --check[\s\S]*audit="\$RUNNER_TEMP\/audit-bin\/cargo-audit"[\s\S]*"\$audit" audit --json/,
  );
  const windows = jobs.find(([, id]) => id === "rust")[2];
  assert(
    windows.indexOf("uses: ./.github/actions/setup-windows-native") <
      windows.indexOf("cargo clippy"),
  );
  for (const workflow of [
    "apple-qualification",
    "linux-portable-collection",
    "release-qualification",
  ]) {
    const source = fs.readFileSync(
      path.join(root, `.github/workflows/${workflow}.yml`),
      "utf8",
    );
    assert(!source.includes("uses: ./.github/actions/setup-rust-cache"));
    assert.match(source, /RUSTC_WRAPPER: ['"]{2}/);
  }
});

test("binary fixture LFS pointers are rejected by the actual validator", (t) => {
  const fixturesDir = fs.mkdtempSync(path.join(tmpdir(), "kiki-binary-lfs-"));
  t.after(() => fs.rmSync(fixturesDir, { recursive: true, force: true }));
  const file = "owned-begin.bin";
  const fixture = path.join(fixturesDir, file);
  fs.writeFileSync(
    path.join(fixturesDir, "manifest.json"),
    JSON.stringify({
      owned_output: [{ file, valid: true }],
    }),
  );

  // Use the production profile and validator with an isolated fixture directory.
  const source = fs.readFileSync(
    path.join(root, "scripts/contracts/validate-contracts.js"),
    "utf8",
  );
  const binaryValidator = source.slice(
    source.indexOf("const validateOwnedBinaryFixtures ="),
    source.indexOf("const run ="),
  );
  assert(binaryValidator.includes("const validateOwnedBinaryFixtures ="));
  const validate = () =>
    runInNewContext(`${binaryValidator}\nvalidateOwnedBinaryFixtures();`, {
      fs,
      path,
      fixturesDir,
      loadJson: (file) => require(path.join(root, "contracts", file)),
      console: { log() {} },
    });

  fs.writeFileSync(
    fixture,
    [
      "version https://git-lfs.github.com/spec/v1",
      `oid sha256:${"a".repeat(64)}`,
      "size 23",
      "",
    ].join("\n"),
  );
  assert.throws(validate, /owned-begin\.bin: message type mismatch/);

  const bytes = Buffer.alloc(23);
  bytes.set([3, 1, 1]);
  bytes.writeBigUInt64LE(1n, 3);
  bytes.writeUInt32LE(24000, 19);
  fs.writeFileSync(fixture, bytes);
  assert.doesNotThrow(validate);
});
