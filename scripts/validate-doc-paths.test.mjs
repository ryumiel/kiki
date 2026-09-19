import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, test } from "node:test";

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
  assert.match(result.stdout, /ADVISORY.*reference/i);
  assert.match(result.stdout, /ADVISORY.*citation/i);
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
  assert.match(result.stdout, /notes\.txt.*covered advisory-only/i);
});

test("preserves legacy image and extension link failures while missing tracked inputs are incomplete", () => {
  const root = fixture({
    "docs/guide.md": "![image](missing.png)\n[text](missing.txt)\n",
    "docs/stale.md": "# Stale\n",
  });
  fs.rmSync(path.join(root, "docs/stale.md"));
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 1);
  const output = `${result.stdout}\n${result.stderr}`;
  assert.match(output, /missing\.png.*not found/i);
  assert.match(output, /missing\.txt.*not found/i);
  assert.match(output, /tracked input is missing/i);
});
