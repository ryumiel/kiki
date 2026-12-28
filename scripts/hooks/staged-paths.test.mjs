import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const hook = readFileSync(new URL("./pre-commit", import.meta.url), "utf8");
const commands = `
  cargo() { echo "cargo $*"; }
  npx() { echo "npx $*"; }
  npm() { echo "npm $*"; }
  node() {
    if [[ "$1" == scripts/hooks/staged-paths.mjs ]]; then command node "$@"
    else echo "node $*"; fi
  }
`;

test("pre-commit dispatch follows staged paths without modifying the index", (t) => {
  const cwd = mkdtempSync(join(tmpdir(), "kiki-hook-"));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const env = { ...process.env };
  for (const key of Object.keys(env)) {
    if (key.startsWith("GIT_")) delete env[key];
  }
  const git = (...args) =>
    execFileSync("git", args, { cwd, env, encoding: "utf8" }).trim();
  const run = (status = 0) => {
    const result = spawnSync("git", ["hook", "run", "pre-commit"], {
      cwd,
      env,
      encoding: "utf8",
    });
    assert.equal(result.status, status, result.error?.message ?? result.stderr);
    return result.stderr;
  };
  git("init", "-q");
  git("config", "core.hooksPath", "scripts/hooks");
  mkdirSync(join(cwd, "scripts/hooks"), { recursive: true });
  writeFileSync(
    join(cwd, "scripts/hooks/pre-commit"),
    hook.replaceAll("\r", "").replace("\n", `\n${commands}`),
    { mode: 0o755 },
  );
  copyFileSync(
    new URL("./staged-paths.mjs", import.meta.url),
    join(cwd, "scripts/hooks/staged-paths.mjs"),
  );
  assert.equal(run(), "");
  writeFileSync(join(cwd, "before.rs"), "rust");
  git("add", "before.rs");
  const tree = git("write-tree");
  git(
    "update-ref",
    "HEAD",
    git(
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.org",
      "commit-tree",
      tree,
      "-m",
      "fixture",
    ),
  );
  git("rm", "before.rs");
  const deletion = run();
  assert.match(deletion, /cargo fmt/);
  assert.match(deletion, /cargo clippy/);
  writeFileSync(join(cwd, "after.txt"), "rust");
  git("add", "after.txt");
  assert.equal(run(), deletion);

  const src = join(cwd, "desktop/src");
  mkdirSync(src, { recursive: true });
  const file = join(src, "한 글[1].tsx");
  writeFileSync(file, "staged");
  writeFileSync(join(cwd, "it's a doc.md"), "docs");
  git("add", "desktop", "it's a doc.md");
  const staged = git("write-tree");
  writeFileSync(file, "unstaged");
  const output = run();
  assert.match(output, /npx lint-staged/);
  assert.match(output, /check-desktop-ipc-boundary/);
  assert.match(output, /validate-mermaid/);
  assert.match(output, /npm run lint:markdown/);
  assert.equal(git("write-tree"), staged);

  if (existsSync(join(cwd, "DESKTOP"))) {
    for (const [name, target] of [
      [src, join(cwd, "desktop/SRC")],
      [join(cwd, "after.txt"), join(cwd, "AFTER.TXT")],
    ]) {
      renameSync(name, `${name}.tmp`);
      renameSync(`${name}.tmp`, target);
    }
    const result = run(1);
    assert.match(result, /SRC/);
    assert.match(result, /AFTER\.TXT/);
    assert.match(result, /cargo clippy/);
  } else {
    const sibling = file.replace(".tsx", ".TSX");
    writeFileSync(sibling, "distinct tracked sibling");
    git("add", "desktop");
    rmSync(file);
    assert.equal(run(), output);
    renameSync(src, join(cwd, "elsewhere"));
    symlinkSync("../elsewhere", src);
    assert.equal(run(), output);
  }
  env.GIT_INDEX_FILE = join(cwd, "after.txt");
  assert.doesNotMatch(run(1), /cargo fmt|lint-staged|validate-doc-paths/);
});
