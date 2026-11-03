import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";

const root = fileURLToPath(new URL("../", import.meta.url));
const require = createRequire(import.meta.url);

test("routine compiler cache permits writes only for an exact main push", (t) => {
  const directory = fs.mkdtempSync(
    path.join(tmpdir(), "kiki-routine-cache space 한글-"),
  );
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const action = fs.readFileSync(
    path.join(root, ".github/actions/setup-rust-cache/action.yml"),
    "utf8",
  );
  const configure = action
    .split("      run: |\n")[1]
    .split("    - uses:")[0]
    .split("\n")
    .map((line) => line.slice(8))
    .join("\n");
  const git = (...args) =>
    execFileSync("git", args, { cwd: directory, encoding: "utf8" }).trim();
  git("init", "--quiet");
  const head = git(
    "-c",
    "user.name=Fixture",
    "-c",
    "user.email=fixture@example.invalid",
    "commit-tree",
    git("write-tree"),
    "-m",
    "fixture",
  );
  git("update-ref", "HEAD", head);
  for (const [event, ref, actual, mode] of [
    ["push", "refs/heads/main", head, "READ_WRITE"],
    ["pull_request", "refs/pull/392/merge", head, "READ_ONLY"],
    ["pull_request", "refs/heads/main", head, "READ_ONLY"],
    ["push", "refs/heads/master", head, "READ_ONLY"],
    ["workflow_dispatch", "refs/heads/main", head, "READ_ONLY"],
    ["push", "refs/heads/main", "b".repeat(40), null],
  ]) {
    const output = path.join(directory, "env");
    fs.rmSync(output, { force: true });
    const result = spawnSync(
      "bash",
      ["-e", "-o", "pipefail", "-c", configure],
      {
        cwd: directory,
        encoding: "utf8",
        env: {
          ...process.env,
          GITHUB_EVENT_NAME: event,
          GITHUB_REF: ref,
          GITHUB_SHA: actual,
          GITHUB_ENV: output.replaceAll("\\", "/"),
        },
      },
    );
    if (mode === null) {
      assert.notEqual(
        result.status,
        0,
        "Mismatched main source must fail before exporting cache writes",
      );
      assert(!fs.existsSync(output));
    } else {
      assert.equal(result.status, 0, result.stderr);
      const env = Object.fromEntries(
        fs
          .readFileSync(output, "utf8")
          .trim()
          .split("\n")
          .map((line) => line.split("=")),
      );
      assert.deepEqual(env, {
        RUSTC_WRAPPER: "sccache",
        SCCACHE_GHA_ENABLED: "true",
        SCCACHE_GHA_RW_MODE: mode,
        SCCACHE_GHA_VERSION: "kiki-routine-v1",
        CARGO_INCREMENTAL: "0",
      });
    }
  }
});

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
  const {
    produceFixtureArtifact,
  } = require("../rio/scripts/unified-state-artifact.cjs");
  assert.throws(
    () =>
      produceFixtureArtifact({ root: directory, env, git: facts, run: build }),
    /Fixture generator failed.*declared compiler failure/,
  );
  const { prepareCorePeer } = require("../rio/scripts/prepare-core-peer.cjs");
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
        ? "cargo test --locked -p kiki-api -p kiki-dcs -p kiki-test-util"
        : id === "unified-state-fixture"
          ? "node rio/scripts/unified-state-artifact.cjs produce"
          : "node rio/scripts/prepare-core-peer.cjs";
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
  assert.equal(
    audits.match(/uses: \.\/\.github\/actions\/setup-rust-cache/g).length,
    1,
  );
  assert(
    cargoAudit.indexOf("uses: ./.github/actions/setup-rust-cache") <
      cargoAudit.indexOf("cargo install cargo-audit"),
  );
  assert.match(cargoAudit, /if ! sccache --show-stats; then/);
  assert.match(cargoAudit, /::warning::Compiler cache statistics unavailable/);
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

test("binary fixture LFS pointers fail the actual validator before cache checkout", (t) => {
  const directory = fs.mkdtempSync(path.join(tmpdir(), "kiki-binary-lfs-"));
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const fixturesDir = path.join(directory, "contracts/fixtures");
  fs.mkdirSync(fixturesDir, { recursive: true });
  const git = (...args) =>
    execFileSync(
      "git",
      [
        "-c",
        "user.name=Fixture",
        "-c",
        "user.email=fixture@example.invalid",
        "-c",
        "commit.gpgsign=false",
        ...args,
      ],
      { cwd: directory, encoding: "utf8" },
    );
  git("init", "--quiet");
  git("lfs", "install", "--local");
  fs.copyFileSync(
    path.join(root, ".gitattributes"),
    path.join(directory, ".gitattributes"),
  );
  const manifest = fs.readFileSync(
    path.join(root, "contracts/fixtures/manifest.json"),
  );
  fs.writeFileSync(path.join(fixturesDir, "manifest.json"), manifest);
  const media = /^LocalMediaDir=(.+)$/m.exec(git("lfs", "env"))[1].trim();
  for (const fixture of JSON.parse(manifest).fixtures) {
    assert.match(fixture.file, /^[a-z0-9-]+\.bin$/);
    const name = `contracts/fixtures/${fixture.file}`;
    const pointer = execFileSync("git", ["show", `HEAD:${name}`], {
      cwd: root,
      encoding: "utf8",
    });
    const oid = /^oid sha256:([a-f0-9]{64})$/m.exec(pointer)?.[1];
    assert(oid, "The regression must start from the committed LFS pointer");
    const bytes = fs.readFileSync(path.join(root, name));
    assert.equal(
      createHash("sha256").update(bytes).digest("hex"),
      oid,
      "Required canonical binary fixture must be materialized before this check",
    );
    const object = path.join(media, oid.slice(0, 2), oid.slice(2, 4), oid);
    fs.mkdirSync(path.dirname(object), { recursive: true });
    fs.writeFileSync(object, bytes);
    fs.writeFileSync(path.join(fixturesDir, fixture.file), pointer);
  }
  git("add", ".");
  git("commit", "--quiet", "-m", "Canonical binary fixture pointers");

  // Execute the production binary validator unchanged. Generated unified-state
  // JSON/provenance and their independent custody checks are not replaced here.
  const source = fs.readFileSync(
    path.join(root, "rio/scripts/validate-contracts.js"),
    "utf8",
  );
  const binaryValidator = source.slice(
    source.indexOf("const decodeBinaryHeader ="),
    source.indexOf("const run = () =>"),
  );
  assert(binaryValidator.includes("const validateBinaryFixtures ="));
  const validate = () =>
    runInNewContext(`${binaryValidator}\nvalidateBinaryFixtures();`, {
      fs,
      path,
      fixturesDir,
      console: { log() {} },
    });
  assert.throws(
    validate,
    /data-frame-4samples\.bin: msgType mismatch.*expected 2, got 118/,
  );

  const action = fs.readFileSync(
    path.join(root, ".github/actions/restore-lfs-cache/action.yml"),
    "utf8",
  );
  const command = action
    .split("    - name: Materialize committed LFS assets")[1]
    .split("      run: |\n")[1]
    .split("\n")
    .map((line) => line.slice(8))
    .join("\n");
  assert(command, "Exercise the actual shared materialization command");
  execFileSync("bash", ["-c", command], {
    cwd: directory,
    env: {
      ...process.env,
      LFS_CACHE_HIT: "true",
      GIT_LFS_SKIP_SMUDGE: "0",
      GITHUB_ACTIONS: "true",
      GITHUB_WORKSPACE: directory,
      GITHUB_ACTION_PATH: path.join(root, ".github/actions/restore-lfs-cache"),
    },
    encoding: "utf8",
  });
  assert.doesNotThrow(validate);
});
