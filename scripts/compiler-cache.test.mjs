import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { tmpdir } from "node:os";
import * as path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));

test("Linux CI disables proc-macro caching without an image identity", {
  skip: process.platform !== "linux",
}, (t) => {
  const dir = fs.mkdtempSync(path.join(tmpdir(), "kiki-cc-fallback-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const envFile = path.join(dir, "env");
  execFileSync(
    process.execPath,
    [path.join(root, "scripts/observe-linker.mjs"), dir],
    {
      env: {
        ...process.env,
        ImageVersion: "",
        GITHUB_ENV: envFile,
        GITHUB_PATH: path.join(dir, "path"),
        SCCACHE_CACHE_PROC_MACROS: "1",
      },
      stdio: "pipe",
    },
  );
  assert.equal(
    fs.readFileSync(envFile, "utf8"),
    "SCCACHE_CACHE_PROC_MACROS=0\n",
  );
  const record = path.join(dir, "linker-observation.json");
  assert.match(
    JSON.parse(fs.readFileSync(record, "utf8")).reason,
    /image version/,
  );
});

test("routine compiler cache permits writes only for an exact main push", (t) => {
  const tempRoot = fs.realpathSync(tmpdir());
  const relative = path.relative(fs.realpathSync(root), tempRoot);
  assert(
    path.isAbsolute(relative) ||
      relative === ".." ||
      relative.startsWith(`..${path.sep}`),
    "The cache-policy fixture requires a temporary directory outside the worktree",
  );
  const directory = fs.mkdtempSync(
    path.join(tempRoot, "kiki-routine-cache space 한글-"),
  );
  t.after(() => fs.rmSync(directory, { recursive: true, force: true }));
  const action = fs.readFileSync(
    path.join(root, ".github/actions/setup-rust-cache/action.yml"),
    "utf8",
  );
  assert.match(action, /version: v0\.23\.0/);
  const configure = action
    .split("      run: |\n")[1]
    .split("    - uses:")[0]
    .split("\n")
    .map((line) => line.slice(8))
    .join("\n");
  // Git hooks can export checkout, index and object paths that override cwd.
  const env = Object.fromEntries(
    Object.entries(process.env).filter(([name]) => !/^GIT_/i.test(name)),
  );
  const git = (...args) =>
    execFileSync("git", args, { cwd: directory, encoding: "utf8", env }).trim();
  git("init", "--quiet", "--template=");
  assert.equal(
    fs.realpathSync(git("rev-parse", "--show-toplevel")),
    fs.realpathSync(directory),
  );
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
          ...env,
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
