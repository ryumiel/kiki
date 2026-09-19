import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, test } from "node:test";
import { analyzeDocPaths } from "./validate-doc-paths.mjs";

const script = path.join(import.meta.dirname, "validate-doc-paths.mjs");
const roots = [];

function fixture(files) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-doc-paths-"));
  roots.push(root);
  execFileSync("git", ["init", "-q"], { cwd: root });
  for (const [rel, contents] of Object.entries(files)) {
    const full = path.join(root, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, contents, "utf8");
  }
  execFileSync("git", ["add", "."], { cwd: root });
  return root;
}

function filesystemFixture(files) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-doc-paths-"));
  roots.push(root);
  for (const [rel, contents] of Object.entries(files)) {
    const full = path.join(root, rel);
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, contents, "utf8");
  }
  return root;
}

afterEach(() => {
  for (const root of roots.splice(0))
    fs.rmSync(root, { recursive: true, force: true });
});

test("keeps legacy broken Markdown links blocking while reporting new coverage as advisory", () => {
  const root = fixture({
    "docs/guide.md":
      "[broken](missing.md)\n\n[reference][target]\n\n[target]: target.md\n`docs/adr/source.md:42`\n",
    "docs/target.md": "# Target\n",
    "docs/adr/source.md": "# Source\n",
  });

  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });

  assert.equal(result.status, 1);
  assert.match(result.stdout, /missing\.md.*not found/i);
});

test("keeps legacy outside-root references skipped while reporting containment advisory", () => {
  const root = fixture({
    "README.md": "[outside](../missing-external.md)\n",
  });
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stdout);
  assert.doesNotMatch(result.stdout, /\[link\].*not found/i);
  assert.match(result.stdout, /does not resolve inside the repository/i);
});

test("keeps tracked legacy-excluded Markdown advisory while ordinary links block", () => {
  const excluded = fixture({
    "docs/archive/old.md": "[broken archive](missing.md)\n",
    "third_party/vendor/README.md": "[broken vendor](missing.md)\n",
  });
  const advisory = spawnSync(process.execPath, [script, "--root", excluded], {
    encoding: "utf8",
  });
  assert.equal(advisory.status, 0, advisory.stdout);
  assert.doesNotMatch(advisory.stdout, /❌/);
  assert.match(advisory.stdout, /docs\/archive\/old\.md.*does not resolve/i);
  assert.match(
    advisory.stdout,
    /third_party\/vendor\/README\.md.*does not resolve/i,
  );

  const ordinary = fixture({
    "docs/guide.md": "[broken ordinary](missing.md)\n",
  });
  const blocked = spawnSync(process.execPath, [script, "--root", ordinary], {
    encoding: "utf8",
  });
  assert.equal(blocked.status, 1, blocked.stdout);
  assert.match(blocked.stdout, /docs\/guide\.md.*missing\.md.*not found/i);
});

test("preserves the archive exclusion when relative paths use Windows separators", () => {
  const root = fixture({
    "docs/archive/old.md": "[broken archive](missing.md)\n",
    "docs/guide.md": "[broken ordinary](missing.md)\n",
  });
  const originalRelative = path.relative;
  path.relative = (...args) => {
    const relative = originalRelative(...args);
    return relative.startsWith("docs/archive")
      ? relative.replaceAll("/", "\\")
      : relative;
  };
  try {
    const result = analyzeDocPaths(root);
    assert.deepEqual(result.blocking, [
      "docs/guide.md:1 [link] missing.md → not found",
    ]);
    assert.ok(
      result.advisories.some((item) =>
        item.startsWith("docs/archive/old.md:1 [link]"),
      ),
    );
  } finally {
    path.relative = originalRelative;
  }
});

test("runs legacy blockers without Git while valid covered references stay clean", () => {
  const withoutGit = filesystemFixture({
    "docs/guide.md": "[broken](missing.md)\n",
  });
  const blocked = spawnSync(process.execPath, [script, "--root", withoutGit], {
    encoding: "utf8",
  });
  assert.equal(blocked.status, 1, blocked.stdout);
  assert.match(blocked.stdout, /Git tracked input unavailable/i);
  assert.match(blocked.stdout, /missing\.md.*not found/i);

  const clean = fixture({
    "docs/guide.md":
      "[relative](target.md)\n[reference][target]\n`adr/source.md:1`\n",
    "docs/target.md": "# Target\n",
    "docs/adr/source.md": "# Source\n",
  });
  const passed = spawnSync(process.execPath, [script, "--root", clean], {
    encoding: "utf8",
  });
  assert.equal(passed.status, 0, passed.stdout);
  assert.doesNotMatch(passed.stdout, /ADVISORY/);
});

test("reports fallback-only links and bad fragments without changing a successful exit", () => {
  const root = fixture({
    "docs/guide.md":
      "[fallback](docs/target.md)\n[fragment](target.md#missing)\n",
    "docs/target.md": "# Target\n",
  });

  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });

  assert.equal(result.status, 0);
  assert.match(result.stdout, /ADVISORY.*fallback/i);
  assert.match(result.stdout, /ADVISORY.*fragment/i);
});

test("limits sentence exceptions and advisory inline paths to tracked text", () => {
  const root = fixture({
    "docs/guide.md":
      "`missing.md` is illustrative. `also-missing.md` is required.\n",
    "notes.txt": "See `docs/guide.md`.\n",
  });
  fs.writeFileSync(
    path.join(root, "untracked.md"),
    "[broken](missing.md)\n",
    "utf8",
  );

  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });

  assert.equal(result.status, 1);
  assert.match(result.stdout, /also-missing\.md does not resolve/i);
  assert.doesNotMatch(
    result.stdout,
    /\[inline\] missing\.md does not resolve/i,
  );
  assert.match(
    result.stdout,
    /untracked\.md:1 \[link\] missing\.md → not found/,
  );
  assert.doesNotMatch(result.stdout, /notes\.txt.*covered advisory-only/i);
});

test("preserves legacy image and extension link failures while missing tracked inputs are incomplete", () => {
  const root = fixture({
    "docs/guide.md": "![image](missing.png)\n[text](missing.txt)\n",
    "docs/stale.md": "# Stale\n",
    "docs/unreadable.md": "# Unreadable\n",
  });
  fs.rmSync(path.join(root, "docs/stale.md"));
  fs.rmSync(path.join(root, "docs/unreadable.md"));
  fs.mkdirSync(path.join(root, "docs/unreadable.md"));
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 1);
  const output = `${result.stdout}\n${result.stderr}`;
  assert.match(output, /missing\.png.*not found/i);
  assert.match(output, /missing\.txt.*not found/i);
  assert.match(output, /tracked input is missing/i);
  assert.match(output, /tracked Markdown input is unreadable/i);
});

test("does not count fenced headings and reports explicit fragment anchors as manual", () => {
  const root = fixture({
    "docs/guide.md":
      "[fenced](target.md#not-a-heading)\n[anchor](target.md#old)\n",
    "docs/target.md": '```md\n# Not A Heading\n```\n\n<a id="old"></a>\n',
  });
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0);
  assert.match(result.stdout, /#not-a-heading does not match/i);
  assert.match(result.stdout, /explicit anchor form.*manual review/i);
});

test("covers percent-encoded and Windows path forms without weakening legacy blockers", () => {
  const root = fixture({
    "docs/guide.md":
      "[encoded](target%20file.md)\n[windows](docs\\target.md)\n",
    "docs/target file.md": "# Target File\n",
    "docs/docs/target.md": "# Windows Target\n",
  });
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 1, result.stdout);
  assert.match(result.stdout, /target%20file\.md.*not found/i);
  assert.match(result.stdout, /docs\\target\.md.*not found/i);
  assert.doesNotMatch(result.stdout, /is covered advisory-only/i);
});

test("does not resolve recognizable inline commands as whole path candidates", () => {
  const root = fixture({
    "docs/guide.md":
      "Run `curl https://example.test/docs/missing.md` and `node scripts/missing.mjs`.\n`missing.md` is required.\n",
  });

  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });

  assert.equal(result.status, 0, result.stdout);
  assert.doesNotMatch(
    result.stdout,
    /curl https:\/\/example\.test\/docs\/missing\.md/i,
  );
  assert.doesNotMatch(result.stdout, /node scripts\/missing\.mjs/i);
  assert.match(result.stdout, /\[inline\] missing\.md does not resolve/i);
});
