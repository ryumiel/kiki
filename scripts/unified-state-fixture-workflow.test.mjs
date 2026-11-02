import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { runInNewContext } from "node:vm";

const root = fileURLToPath(new URL("../", import.meta.url));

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
