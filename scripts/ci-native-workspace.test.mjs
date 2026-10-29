import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import {
  assertNativeWorkspaceAvailable,
  cleanNativeWorkspace,
  prepareNativeWorkspace,
} from "./ci-native-workspace.mjs";

function workspace(t) {
  const parent = mkdtempSync(join(tmpdir(), "kiki-ci-guard-"));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const root = join(parent, "workspace with spaces [literal] 한글");
  mkdirSync(root);
  execFileSync("git", ["init", "--quiet"], { cwd: root });
  return root;
}

const digest = (path) =>
  createHash("sha256").update(readFileSync(path)).digest("hex");

test("actual Git cleanup preserves native data hash and target in a literal path", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, ".kiki-dev", "nested"), { recursive: true });
  const sentinel = join(root, ".kiki-dev", "nested", "sentinel [1].bin");
  writeFileSync(sentinel, Buffer.from([0, 1, 255, 10, 13]));
  const before = digest(sentinel);
  mkdirSync(join(root, "target"));
  writeFileSync(join(root, "target", "sentinel"), "retained build output");
  writeFileSync(join(root, "stale.txt"), "disposable test-owned file");
  cleanNativeWorkspace(root);
  assert.equal(digest(sentinel), before);
  assert.equal(existsSync(join(root, "target", "sentinel")), true);
  assert.equal(existsSync(join(root, "stale.txt")), false);
});

test("existing data refuses preparation before cleanup or a child process can spawn", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, ".kiki-dev"));
  const sentinel = join(root, ".kiki-dev", "sentinel");
  writeFileSync(sentinel, "unknown data must stay byte-identical");
  const before = digest(sentinel);
  const stale = join(root, "not-cleaned.txt");
  writeFileSync(stale, "preflight precedes all cleanup");
  const launched = join(root, "child-launched.txt");
  const result = spawnSync(
    process.execPath,
    [
      "--input-type=module",
      "-e",
      `import { prepareNativeWorkspace } from ${JSON.stringify(new URL("./ci-native-workspace.mjs", import.meta.url).href)};
       import { execFileSync } from 'node:child_process';
       prepareNativeWorkspace(process.argv[1]);
       execFileSync(process.execPath, ['-e', 'require("node:fs").writeFileSync(process.argv[1], "launched")', process.argv[2]]);`,
      root,
      launched,
    ],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Native execution unavailable/);
  assert.equal(existsSync(launched), false);
  assert.equal(existsSync(stale), true);
  assert.equal(digest(sentinel), before);
});

test("files and dangling links also refuse without following or changing them", (t) => {
  const root = workspace(t);
  const data = join(root, ".kiki-dev");
  writeFileSync(data, "not a directory");
  assert.throws(() => assertNativeWorkspaceAvailable(root), /unavailable/);
  assert.equal(readFileSync(data, "utf8"), "not a directory");
  rmSync(data);
  symlinkSync(join(root, "absent target"), data, "junction");
  assert.throws(() => assertNativeWorkspaceAvailable(root), /unavailable/);
  assert.equal(lstatSync(data).isSymbolicLink(), true);
});

test("clean workspace proceeds; non-root cleanup and implicit CLI cleanup refuse", (t) => {
  const root = workspace(t);
  writeFileSync(join(root, "stale.txt"), "owned test scratch");
  prepareNativeWorkspace(root);
  assert.equal(existsSync(join(root, "stale.txt")), false);
  const child = join(root, "nested");
  mkdirSync(child);
  assert.throws(() => cleanNativeWorkspace(child), /exact Git workspace root/);
  const result = spawnSync(
    process.execPath,
    [fileURLToPath(new URL("./ci-native-workspace.mjs", import.meta.url))],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Expected --prepare or --check-only/);
});

test("CLI refusal also runs through a linked workspace path", (t) => {
  const root = workspace(t);
  mkdirSync(join(root, "scripts"));
  copyFileSync(
    fileURLToPath(new URL("./ci-native-workspace.mjs", import.meta.url)),
    join(root, "scripts", "ci-native-workspace.mjs"),
  );
  mkdirSync(join(root, ".kiki-dev"));
  const sentinel = join(root, ".kiki-dev", "sentinel");
  writeFileSync(sentinel, "linked workspace must refuse too");
  const before = digest(sentinel);
  const alias = `${root} linked alias`;
  t.after(() => rmSync(alias, { recursive: true, force: true }));
  symlinkSync(root, alias, "junction");
  const result = spawnSync(
    process.execPath,
    [join(alias, "scripts", "ci-native-workspace.mjs"), "--prepare"],
    { encoding: "utf8" },
  );
  assert.equal(result.status, 1);
  assert.match(result.stderr, /Native execution unavailable/);
  assert.equal(digest(sentinel), before);
});

test("both Windows jobs prepare before native work and E2E checks again before launch", () => {
  const ci = readFileSync(
    new URL("../.github/workflows/ci.yml", import.meta.url),
    "utf8",
  );
  for (const job of ["rust", "e2e"]) {
    const section = ci.split(`\n  ${job}:`)[1].split(/\n  [a-z][a-z-]*:/)[0];
    const prepare = section.indexOf(
      "node scripts/ci-native-workspace.mjs --prepare",
    );
    assert.ok(prepare > section.indexOf("uses: ./.github/actions/setup-node"));
    assert.ok(prepare < section.indexOf("uses: ./.github/actions/setup-rust"));
    assert.doesNotMatch(section, /git clean/);
    assert.match(section, /clean: false/);
  }
  const e2e = ci.split("\n  e2e:")[1];
  assert.ok(e2e.indexOf("--check-only") < e2e.indexOf("run: npm run test:e2e"));
});
