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

function observeReads(run) {
  const original = fs.readFileSync;
  const reads = [];
  fs.readFileSync = (...args) => {
    const requested = path.resolve(args[0]);
    let resolved = null;
    try {
      resolved = fs.realpathSync(requested);
    } catch {
      // Preserve the requested path when a failed read has no canonical path.
    }
    reads.push({ requested, resolved });
    return original(...args);
  };
  try {
    return { result: run(), reads };
  } finally {
    fs.readFileSync = original;
  }
}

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

test("reports single-slash Markdown destinations as advisory without reading hosts", () => {
  const root = fixture({
    "docs/guide.md":
      "[inline](/private/kiki-doc-paths-canary.md)\n[reference][canary]\n[protocol](//example.invalid/kiki-doc-paths-canary.md)\n\n[canary]: /private/kiki-doc-paths-canary.md\n",
  });
  const hostTarget = "/private/kiki-doc-paths-canary.md";

  const { result, reads } = observeReads(() => analyzeDocPaths(root));

  assert.equal(result.blocking.length, 0);
  assert.equal(
    result.advisories.filter((item) =>
      item.includes(`${hostTarget} does not resolve inside the repository`),
    ).length,
    2,
  );
  assert.ok(
    !result.advisories.some((item) => item.includes("example.invalid")),
    "protocol-relative destinations retain their external exclusion",
  );
  assert.ok(
    reads.every(
      ({ requested, resolved }) =>
        requested !== hostTarget && resolved !== hostTarget,
    ),
    "single-slash destinations must not authorize host reads",
  );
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

test("omits ignored root and nested .ephemeral drafts before reading or counting inputs", () => {
  const drafts = [".ephemeral/fixture.md", "docs/.ephemeral/a draft.md"];
  const root = fixture({
    ".gitignore": ".ephemeral/\n",
    "README.md": "# Valid\n",
    [drafts[0]]: "[draft](missing.md)\n",
    [drafts[1]]: "[draft](missing.md)\n",
  });
  for (const draft of drafts)
    execFileSync("git", ["check-ignore", draft], { cwd: root });

  const { result, reads } = observeReads(() => analyzeDocPaths(root));
  assert.deepEqual(
    reads.map(({ requested }) => requested),
    [path.join(root, "README.md")],
  );
  assert.deepEqual(result, {
    blocking: [],
    advisories: [],
    files: 1,
    checked: 0,
  });
  const cli = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(cli.status, 0, cli.stdout);
  assert.match(
    cli.stdout,
    /Advisory candidates checked: 0; Markdown inputs: 1;/,
  );
  assert.doesNotMatch(cli.stdout, /ephemeral|missing\.md/);
});

for (const [kind, rel, tracked] of [
  ["tracked", "docs/guide.md", true],
  ["untracked", "docs/guide.md", false],
  ["force-tracked", ".ephemeral/guide.md", true],
  ["unignored", "docs/.ephemeral/guide.md", false],
  ["ignored outside .ephemeral", "local/guide.md", false],
]) {
  test(`keeps broken links blocking in a ${kind} guide`, () => {
    const root = fixture({ ".gitignore": "/.ephemeral/\nlocal/\n" });
    const file = path.join(root, rel);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, "[draft](missing.md)\n\n![image](missing.png)\n");
    if (tracked) execFileSync("git", ["add", "-f", rel], { cwd: root });

    const { result, reads } = observeReads(() => analyzeDocPaths(root));
    assert.ok(reads.some(({ requested }) => requested === file));
    const finding = `${rel}:1 [link] missing.md → not found`;
    assert.deepEqual(result.blocking, [finding]);
    assert.equal(
      result.advisories.some((item) => item.includes("[image]")),
      tracked,
    );
    const cli = spawnSync(process.execPath, [script, "--root", root], {
      encoding: "utf8",
    });
    assert.equal(cli.status, 1, cli.stdout);
    assert.ok(cli.stdout.includes(finding));
  });
}

test("retains .ephemeral blockers when ignore lookup fails after Git listing", () => {
  const rel = "module/.ephemeral/guide.md";
  const root = fixture({
    ".gitignore": ".ephemeral/\n",
    [rel]: "[draft](missing.md)\n",
  });
  // Git can list a gitlink but refuses check-ignore paths inside it.
  const oid = execFileSync("git", ["rev-parse", ":.gitignore"], {
    cwd: root,
    encoding: "utf8",
  }).trim();
  execFileSync(
    "git",
    ["update-index", "--add", "--cacheinfo", `160000,${oid},module`],
    { cwd: root },
  );
  assert.equal(
    spawnSync("git", ["check-ignore", rel], { cwd: root }).status,
    128,
  );
  const { result, reads } = observeReads(() => analyzeDocPaths(root));
  assert.ok(reads.some(({ requested }) => requested === path.join(root, rel)));
  const finding = `${rel}:1 [link] missing.md → not found`;
  assert.deepEqual(result.blocking, [finding]);
  const cli = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(cli.status, 1, cli.stdout);
  assert.ok(cli.stdout.includes(finding));
  assert.doesNotMatch(cli.stdout, /Git tracked input unavailable/i);
});

test("runs legacy blockers without Git while valid covered references stay clean", () => {
  const withoutGit = filesystemFixture({
    "docs/guide.md": "[broken](missing.md)\n",
    ".ephemeral/guide.md": "[draft](missing.md)\n",
  });
  const blocked = spawnSync(process.execPath, [script, "--root", withoutGit], {
    encoding: "utf8",
  });
  assert.equal(blocked.status, 1, blocked.stdout);
  assert.match(blocked.stdout, /Git tracked input unavailable/i);
  assert.match(
    blocked.stdout,
    /\.ephemeral\/guide\.md.*missing\.md.*not found/i,
  );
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

test("keeps direct nonregular fragment targets out of heading reads", () => {
  const root = fixture({
    "docs/guide.md": "[target](../notes/target.md#target-heading)\n",
  });
  const targetPath = path.join(root, "notes/target.md");
  fs.mkdirSync(path.dirname(targetPath), { recursive: true });
  fs.writeFileSync(targetPath, "# Target Heading\n", "utf8");
  const target = fs.realpathSync(targetPath);
  const { reads: regularReads } = observeReads(() => analyzeDocPaths(root));
  assert.ok(
    regularReads.some(({ resolved }) => resolved === target),
    "regular target control must be read for heading validation",
  );
  const originalStat = fs.statSync;
  fs.statSync = (...args) => {
    if (path.resolve(args[0]) === target)
      return { isDirectory: () => false, isFile: () => false };
    return originalStat(...args);
  };

  try {
    const { result, reads } = observeReads(() => analyzeDocPaths(root));

    assert.equal(result.blocking.length, 0);
    assert.ok(
      result.advisories.some((item) =>
        item.includes(
          "#target-heading target is unreadable and requires manual review",
        ),
      ),
    );
    assert.ok(
      reads.every(({ resolved }) => resolved !== target),
      "direct nonregular destination must not be read",
    );
  } finally {
    fs.statSync = originalStat;
  }
});

test("keeps fragment metadata failures out of heading reads", () => {
  const root = fixture({
    "docs/guide.md": "[target](../notes/target.md#target-heading)\n",
  });
  const targetPath = path.join(root, "notes/target.md");
  fs.mkdirSync(path.dirname(targetPath), { recursive: true });
  fs.writeFileSync(targetPath, "# Target Heading\n", "utf8");
  const target = fs.realpathSync(targetPath);
  const originalStat = fs.statSync;
  fs.statSync = (...args) => {
    if (path.resolve(args[0]) === target) throw new Error("metadata failure");
    return originalStat(...args);
  };

  try {
    const { result, reads } = observeReads(() => analyzeDocPaths(root));

    assert.equal(result.blocking.length, 0);
    assert.ok(
      result.advisories.some((item) =>
        item.includes(
          "#target-heading target is unreadable and requires manual review",
        ),
      ),
    );
    assert.ok(
      reads.every(({ resolved }) => resolved !== target),
      "metadata failure must not authorize a heading read",
    );
  } finally {
    fs.statSync = originalStat;
  }
});

test("keeps images advisory and extension links blocking while missing tracked inputs are incomplete", () => {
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
  assert.match(output, /\[image\] missing\.png.*does not resolve/i);
  assert.doesNotMatch(output, /❌.*missing\.png/);
  assert.match(output, /missing\.txt.*not found/i);
  assert.match(output, /tracked input is missing/i);
  assert.match(output, /tracked Markdown input is unreadable/i);
});

test("does not count fenced headings and reports explicit fragment anchors as manual", () => {
  const root = fixture({
    "docs/guide.md":
      "[fenced](example.md#not-a-heading)\n[anchor](target.md#old)\n",
    "docs/example.md": "```md\n# Not A Heading\n```\n",
    "docs/target.md": '<a id="old"></a>\n',
  });
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0);
  assert.match(result.stdout, /#not-a-heading does not match/i);
  assert.match(result.stdout, /raw HTML.*manual review/i);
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
  if (process.platform === "win32")
    assert.doesNotMatch(result.stdout, /docs\\target\.md.*not found/i);
  else assert.match(result.stdout, /docs\\target\.md.*not found/i);
  assert.doesNotMatch(result.stdout, /is covered advisory-only/i);
});

test("covers bare non-Markdown Markdown destinations without widening inline guesses", () => {
  const root = fixture({
    "docs/archive/guide.md":
      "[asset](existing.lua)\n[missing](missing.png)\n[external](https://example.test/missing.png)\n",
    "docs/archive/existing.lua": "return {}\n",
  });

  const result = analyzeDocPaths(root);

  assert.equal(result.blocking.length, 0);
  assert.equal(result.checked, 2);
  assert.ok(
    result.advisories.some((item) =>
      item.includes(
        "[link] missing.png does not resolve inside the repository",
      ),
    ),
  );
  assert.ok(!result.advisories.some((item) => item.includes("external")));
});

test("keeps fragment validation for Markdown destinations out of inline fragments", () => {
  const root = fixture({
    "docs/guide.md":
      "`#no-such-heading` `$ROOT/manual.md#target` [missing heading](#missing-heading) [missing reference][heading]\n\n[heading]: #missing-reference-heading\n",
  });

  const result = analyzeDocPaths(root);

  assert.ok(
    result.advisories.some((item) =>
      item.includes("#missing-heading does not match a recognizable heading"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes(
        "#missing-reference-heading does not match a recognizable heading",
      ),
    ),
  );
  assert.ok(
    !result.advisories.some((item) => item.includes("#no-such-heading")),
  );
  assert.ok(
    !result.advisories.some((item) => item.includes("$ROOT/manual.md")),
  );
});

test("checks directory fragments through their contained README without changing resolution", (t) => {
  const root = fixture({
    "docs/guide.md":
      "[directory](guide/#target-heading)\n[direct](guide/README.md#target-heading)\n[missing](guide/#missing-heading)\n[unavailable](unavailable/#target-heading)\n[escaping](escaping/#target-heading)\n",
    "docs/guide/README.md": "# Target Heading\n",
    "docs/unavailable/README.md": "directory placeholder\n",
  });
  fs.rmSync(path.join(root, "docs/unavailable/README.md"));
  fs.mkdirSync(path.join(root, "docs/unavailable/README.md"));
  const outside = fs.mkdtempSync(
    path.join(os.tmpdir(), "kiki-doc-paths-outside-"),
  );
  roots.push(outside);
  fs.writeFileSync(
    path.join(outside, "README.md"),
    "# Target Heading\n",
    "utf8",
  );
  fs.mkdirSync(path.join(root, "docs/escaping"));
  try {
    fs.symlinkSync(
      path.join(outside, "README.md"),
      path.join(root, "docs/escaping/README.md"),
    );
  } catch (error) {
    if (error.code === "EPERM") return t.skip("symlinks unavailable");
    throw error;
  }

  const result = analyzeDocPaths(root);

  assert.equal(result.blocking.length, 0);
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("#target-heading does not match"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("#missing-heading does not match"),
    ),
  );
  assert.ok(
    result.advisories.filter((item) =>
      item.includes("directory README target is unavailable"),
    ).length === 2,
  );
});

test("excludes Git index gitlinks while retaining ordinary tracked input diagnostics", () => {
  const root = fixture({
    "docs/guide.md": "[valid](target.md)\n",
    "docs/target.md": "# Target\n",
    "stale.md": "tracked text\n",
  });
  assert.equal(
    spawnSync(
      "git",
      [
        "update-index",
        "--add",
        "--cacheinfo",
        "160000,0123456789012345678901234567890123456789,submodule",
        "--add",
        "--cacheinfo",
        "160000,0123456789012345678901234567890123456789,absent-submodule",
      ],
      { cwd: root },
    ).status,
    0,
  );
  fs.mkdirSync(path.join(root, "submodule"));
  fs.rmSync(path.join(root, "stale.md"));

  const result = analyzeDocPaths(root);

  assert.ok(
    !result.advisories.some((item) => /(?:absent-)?submodule/.test(item)),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("stale.md:1 [coverage] incomplete coverage"),
    ),
  );
});

test("rejects tracked source replacements and escaping ancestors before reading", (t) => {
  const root = fixture({
    "docs/guide.md": "[broken](missing.md)\n",
    "docs/replaced.md": "# Ordinary source\n",
    "docs/replaced.txt": "`docs/guide.md`\n",
    "docs/contained.md": "# Contained source\n",
    "docs/escaping/guide.md": "# Escaping source\n",
  });
  const outside = fs.mkdtempSync(
    path.join(os.tmpdir(), "kiki-doc-paths-outside-"),
  );
  roots.push(outside);
  const canary = path.join(outside, "canary.md");
  fs.writeFileSync(canary, "TODO: OUTSIDE_SOURCE_CANARY\n", "utf8");
  fs.writeFileSync(
    path.join(outside, "guide.md"),
    "TODO: OUTSIDE_SOURCE_CANARY\n",
    "utf8",
  );
  fs.rmSync(path.join(root, "docs/replaced.md"));
  fs.rmSync(path.join(root, "docs/replaced.txt"));
  fs.rmSync(path.join(root, "docs/contained.md"));
  fs.rmSync(path.join(root, "docs/escaping"), { recursive: true });
  try {
    fs.symlinkSync(canary, path.join(root, "docs/replaced.md"));
    fs.symlinkSync(canary, path.join(root, "docs/replaced.txt"));
    fs.symlinkSync("guide.md", path.join(root, "docs/contained.md"));
    fs.symlinkSync(outside, path.join(root, "docs/escaping"));
  } catch (error) {
    if (error.code === "EPERM") return t.skip("symlinks unavailable");
    throw error;
  }
  assert.equal(
    spawnSync("git", ["add", "docs/contained.md"], { cwd: root }).status,
    0,
  );

  const { result, reads } = observeReads(() => analyzeDocPaths(root));

  assert.deepEqual(result.blocking, [
    "docs/guide.md:1 [link] missing.md → not found",
  ]);
  const unsafeSources = [
    "docs/replaced.md",
    "docs/replaced.txt",
    "docs/contained.md",
    "docs/escaping/guide.md",
  ].map((rel) => path.join(root, rel));
  assert.ok(
    reads.every(
      ({ requested, resolved }) =>
        !unsafeSources.includes(requested) &&
        resolved !== canary &&
        resolved !== path.join(outside, "guide.md"),
    ),
  );
  assert.doesNotMatch(JSON.stringify(result), /OUTSIDE_SOURCE_CANARY/);
  for (const rel of [
    "docs/replaced.md",
    "docs/contained.md",
    "docs/escaping/guide.md",
  ])
    assert.ok(
      result.advisories.some(
        (item) =>
          item.startsWith(`${rel}:1 [coverage] incomplete coverage`) &&
          !item.includes("OUTSIDE_SOURCE_CANARY"),
      ),
      rel,
    );
});

test("validates mixed-language heading slugs without hiding missing fragments", () => {
  const root = fixture({
    "a.md": "# 日本語\n\n# Simple\n\n# Привет non-latin 你好\n",
    "guide.md":
      "[unicode](a.md#日本語)\n[ascii](a.md#simple)\n[mixed](a.md#привет-non-latin-你好)\n[missing](a.md#unknown)\n[missing-unicode](a.md#不存在)\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.advisories.length, 2);
  for (const fragment of ["unknown", "不存在"])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`[fragment] #${fragment} does not match`),
      ),
    );
});

test("keeps question marks after the fragment delimiter in the fragment", () => {
  const root = fixture({
    "docs/guide.md":
      "[raw](target.md#good?detail)\n[encoded](target.md#good%3Fdetail)\n[query](target.md?plain=1#good)\n",
    "docs/target.md": "# Good\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.blocking.length, 0);
  assert.equal(
    result.advisories.filter((item) =>
      item.includes("#good?detail does not match"),
    ).length,
    2,
  );
  assert.equal(result.advisories.length, 2);
});

for (const [name, html] of [
  ["quoted", '<a id="custom"></a>'],
  ["unquoted", "<a id=custom></a>"],
  ["nonleading", '<a class="ref" name="custom"></a>'],
  ["ordinary", "<div>ordinary HTML</div>"],
]) {
  test(`leaves unmatched fragments in ${name} HTML targets to manual coverage`, () => {
    const root = fixture({
      "docs/guide.md":
        "[anchor](target.md#custom)\n[unknown](target.md#unknown)\n[heading](target.md#good)\n",
      "docs/target.md": `# Good\n\n${html}\n`,
    });
    const result = analyzeDocPaths(root);
    assert.equal(result.blocking.length, 0);
    assert.equal(result.advisories.length, 2);
    assert.ok(
      result.advisories.every(
        (item) => item.includes("[coverage]") && item.includes("manual review"),
      ),
    );
    assert.ok(!result.advisories.some((item) => item.includes("#good")));
  });
}

test("does not infer HTML anchors from fenced or inline code examples", () => {
  const root = fixture({
    "docs/guide.md": "[fenced](target.md#fenced)\n[inline](target.md#inline)\n",
    "docs/target.md":
      '# Good\n\n```html\n<a id="fenced"></a>\n```\n\n`<a id="inline"></a>`\n',
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.advisories.length, 2);
  assert.ok(
    result.advisories.every(
      (item) => item.includes("[fragment]") && item.includes("does not match"),
    ),
  );
});

test("tracks heading slug collisions in document order and resets per document", () => {
  const root = fixture({
    "a.md": "# foo\n\n# foo-1\n\n# foo\n\n# 日本語\n\n# 日本語\n",
    "b.md": "# foo\n\n# 日本語\n",
    "guide.md":
      "[collision](a.md#foo-2)\n[duplicate](a.md#日本語-1)\n[reset](b.md#foo)\n[unicode-reset](b.md#日本語)\n[missing](b.md#foo-1)\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.advisories.length, 1);
  assert.match(result.advisories[0], /#foo-1 does not match/);
});

test("checks inline and reference images as paths without checking image fragments", () => {
  const root = fixture({
    "docs/guide.md": [
      "![local](assets/logo)",
      "![reference][logo]",
      "![fallback](shared/logo.svg)",
      "![missing](assets/missing)",
      "![missing reference][missing]",
      "[![linked](assets/logo)](page.md)",
      "![Markdown asset](asset.md#not-a-heading)",
      "![Markdown reference][asset]",
      "",
      "[logo]: assets/logo",
      "[missing]: assets/missing-ref",
      "[asset]: asset.md#also-not-a-heading",
    ].join("\n"),
    "docs/assets/logo": "image fixture",
    "shared/logo.svg": "image fixture",
    "docs/page.md": "# Page\n",
    "docs/asset.md": "# Asset\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.advisories.length, 3);
  for (const value of [
    "assets/missing does not resolve",
    "assets/missing-ref does not resolve",
    "shared/logo.svg resolves only through legacy fallback",
  ])
    assert.ok(
      result.advisories.some((item) => item.includes(value)),
      value,
    );
  assert.ok(result.advisories.every((item) => item.includes("[image]")));
  assert.ok(!result.advisories.some((item) => item.includes("[fragment]")));
});

test("compares decoded fragments verbatim to generated heading IDs", () => {
  const root = fixture({
    "target.md": "# Foo\n\n# Привет\n",
    "guide.md":
      "[valid](target.md#foo)\n[encoded](target.md#%66oo)\n[wrong](target.md#Foo)\n[encoded wrong](target.md#%46oo)\n[unicode](target.md#привет)\n[wrong unicode](target.md#Привет)\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.advisories.length, 3);
  assert.ok(
    result.advisories.every(
      (item) => item.includes("[fragment]") && item.includes("does not match"),
    ),
  );
});

test("reads updated headings when validation is run again", () => {
  const root = fixture({
    "guide.md": "[old](target.md#old)\n[new](target.md#new)\n",
    "target.md": "# Old\n",
  });
  const fragments = () =>
    analyzeDocPaths(root).advisories.filter((item) =>
      item.includes("[fragment]"),
    );

  assert.deepEqual(fragments(), [
    "guide.md:2 [fragment] #new does not match a recognizable heading",
  ]);
  fs.writeFileSync(path.join(root, "target.md"), "# New\n");
  assert.deepEqual(fragments(), [
    "guide.md:1 [fragment] #old does not match a recognizable heading",
  ]);
});

test("excludes heading image alt text from GitHub IDs while retaining duplicate order", () => {
  const root = fixture({
    "target.md":
      "# Install ![Warning](image.svg)\n\n# Setup ![Reference][image]\n\n# Install ![Other](image.svg)\n\n[image]: image.svg\n",
    "image.svg": "image fixture",
    "guide.md":
      "[inline](target.md#install-)\n[reference](target.md#setup-)\n[duplicate](target.md#install--1)\n[wrong](target.md#install-warning)\n[wrong reference](target.md#setup-reference)\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.blocking.length, 0);
  assert.equal(result.advisories.length, 2);
  for (const fragment of ["install-warning", "setup-reference"])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`[fragment] #${fragment} does not match`),
      ),
    );
});

test("decodes target and fragment independently when the other URL component is malformed", () => {
  const root = fixture({
    "guide.md":
      "[path][path]\n[fragment][fragment]\n\n[path]: target%20file.md#bad%ZZ\n[fragment]: bad%ZZ.md#%66oo\n",
    "target file.md": "# Good\n",
    "bad%ZZ.md": "# Foo\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.blocking.length, 0);
  assert.equal(result.advisories.length, 1);
  assert.match(result.advisories[0], /\[fragment\] #bad%ZZ does not match/);
});

test("reports legacy gate success separately from advisory scan coverage", () => {
  const root = fixture({ "guide.md": "[missing][ref]\n\n[ref]: missing.md\n" });
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0);
  assert.match(result.stdout, /Legacy unresolved-link gate passed/);
  assert.match(result.stdout, /Advisory candidates checked: 1/);
  assert.doesNotMatch(result.stdout, /All .*verified|tracked Markdown files/);
});

test("excludes untracked local kiki data without weakening repository blockers", () => {
  const root = fixture({
    ".gitignore": ".kiki-dev/\n",
    ".kiki-dev/dcs-backups/MAP.md": "[local](missing-local.md)\n",
    "docs/guide.md": "[repository](missing-repository.md)\n",
  });
  const { result, reads } = observeReads(() => analyzeDocPaths(root));
  assert.deepEqual(result.blocking, [
    "docs/guide.md:1 [link] missing-repository.md → not found",
  ]);
  assert.ok(
    !reads.some(({ requested }) =>
      requested.includes(`${path.sep}.kiki-dev${path.sep}`),
    ),
  );
  fs.writeFileSync(path.join(root, "docs/guide.md"), "# Valid\n");
  assert.equal(analyzeDocPaths(root).blocking.length, 0);
  execFileSync("git", ["add", "-f", ".kiki-dev/dcs-backups/MAP.md"], {
    cwd: root,
  });
  const tracked = analyzeDocPaths(root);
  assert.equal(tracked.blocking.length, 0);
  assert.ok(
    tracked.advisories.some((item) =>
      item.includes(".kiki-dev/dcs-backups/MAP.md:1 [link]"),
    ),
  );
});

test("leaves prose and inline code paths to manual review without reading non-Markdown sources", () => {
  const root = fixture({
    "README.md":
      "`missing.md` and docs/adr/missing.md\n\n`docs/adr/inline.md:12`\n",
    "source.txt": "docs/adr/missing.md and `missing.md`\n",
  });
  const { result, reads } = observeReads(() => analyzeDocPaths(root));
  assert.deepEqual(result.advisories, []);
  assert.equal(result.checked, 0);
  assert.ok(
    !reads.some(({ requested }) => requested === path.join(root, "source.txt")),
  );
});

test("uses AST link nodes for blocking and keeps image and reference nodes advisory", () => {
  const root = fixture({
    "README.md": [
      "~~~md",
      "[example](fenced.md)",
      "~~~",
      "",
      "`[example](inline.md)`",
      "",
      "<!-- [example](comment.md) -->",
      "",
      '[actual](missing.md "title")',
      "",
      "[nested](missing(paren).md)",
      "",
      "![image](image.png)",
      "[reference][ref]",
      "",
      "[ref]: reference.md",
    ].join("\n"),
  });
  const result = analyzeDocPaths(root);
  assert.deepEqual(result.blocking, [
    "README.md:9 [link] missing.md → not found",
    "README.md:11 [link] missing(paren).md → not found",
  ]);
  assert.equal(result.advisories.length, 4);
});

test("requires regular image files while retaining ordinary directory links", () => {
  const root = fixture({
    "README.md":
      "![directory](assets)\n[directory](assets)\n![valid](assets/logo.svg)\n",
    "assets/logo.svg": "<svg/>\n",
  });
  assert.deepEqual(analyzeDocPaths(root).advisories, [
    "README.md:1 [image] assets does not resolve to a regular file",
  ]);
});

test("discloses capped explicit advisories and prints every finding in verbose mode", () => {
  const root = fixture({
    "README.md": Array.from(
      { length: 105 },
      (_, i) => `[missing][ref${i}]\n\n[ref${i}]: missing-${i}.md`,
    ).join("\n\n"),
  });
  for (const verbose of [false, true]) {
    const result = spawnSync(
      process.execPath,
      [script, "--root", root, ...(verbose ? ["--verbose"] : [])],
      { encoding: "utf8" },
    );
    assert.equal(result.status, 0);
    assert.match(
      result.stdout,
      new RegExp(
        `Advisory reference: 105 total, ${verbose ? 105 : 100} shown, ${verbose ? 0 : 5} omitted`,
      ),
    );
    assert.equal(
      result.stdout
        .split("\n")
        .filter((line) => /ADVISORY .*\[reference\]/.test(line)).length,
      verbose ? 105 : 100,
    );
  }
});
