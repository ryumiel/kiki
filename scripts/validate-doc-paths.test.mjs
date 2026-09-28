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

test("does not transfer an exception between candidates in one sentence", () => {
  const content = [
    "`old.md` is absent; `required.md` must exist.",
    "`first.md` must exist, but `second.md` is illustrative.",
    "`solo.md` is absent.",
    "`external.md` must exist.",
    "`live.md` is required; [absent](https://example.com) is a link label.",
  ].join("\n\n");
  const root = fixture({ "docs/guide.md": content, "notes.txt": content });
  const result = analyzeDocPaths(root);
  for (const file of ["docs/guide.md", "notes.txt"]) {
    for (const target of [
      "old.md",
      "required.md",
      "first.md",
      "second.md",
      "external.md",
      "live.md",
    ])
      assert.ok(
        result.advisories.some(
          (item) =>
            item.startsWith(`${file}:`) &&
            item.includes(`${target} does not resolve`),
        ),
        `${file}: ${target}`,
      );
    assert.ok(
      !result.advisories.some(
        (item) =>
          item.startsWith(`${file}:`) &&
          item.includes("solo.md does not resolve"),
      ),
    );
  }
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

test("keeps sentence exceptions stable across soft wraps and scoped to one sentence", () => {
  const root = fixture({
    "docs/guide.md":
      "`wrapped.md` is\nillustrative. `required.md` is required.\n\n`paragraph.md` is required.\nIllustrative context is separate.\n\n- `list.md` is required.\n\n## Illustrative examples\n\n## Required paths\n\n`section.md` is required.\n",
    "notes.txt":
      "`tracked.md` is\nabsent. `tracked-required.md` is required.\n",
  });

  const result = analyzeDocPaths(root);

  assert.ok(
    !result.advisories.some((item) =>
      item.includes("wrapped.md does not resolve"),
    ),
  );
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("tracked.md does not resolve"),
    ),
  );
  for (const expected of [
    "required.md",
    "paragraph.md",
    "list.md",
    "section.md",
    "tracked-required.md",
  ]) {
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
  }
});

test("does not borrow list-entry context for inline path sentence exceptions", () => {
  const root = fixture({
    "docs/guide.md":
      "- This illustrative path is\n  `continuation.md`.\n\n- Description\n  illustrative path\n- Required `new-entry.md`\n",
    "notes.txt":
      "- This illustrative path is\n  `tracked-continuation.md`.\n\n- Description\n  illustrative path\n- Required `tracked-new-entry.md`\n",
  });

  const result = analyzeDocPaths(root);

  for (const expected of ["continuation.md", "tracked-continuation.md"])
    assert.ok(
      !result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
  for (const expected of ["new-entry.md", "tracked-new-entry.md"])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
});

test("keeps tracked list sentence exceptions through multiple soft wraps", () => {
  const root = fixture({
    "notes.txt":
      "10. This continuation is illustrative and includes `one-line.md`.\n\n10. This continuation is illustrative\n    and includes the path\n    `wrapped.md`.\n\n10. This continuation is illustrative\n        `code-boundary.md`.\n\n10. Required `heading-boundary.md` is\n    ## Illustrative\n\n10. Required `fence-boundary.md` is\n    ```\n    illustrative\n",
  });

  const result = analyzeDocPaths(root);

  for (const expected of ["one-line.md", "wrapped.md"])
    assert.ok(
      !result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
  for (const expected of [
    "code-boundary.md",
    "heading-boundary.md",
    "fence-boundary.md",
  ])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
});

test("treats whitespace-only blank lines as list paragraph boundaries", () => {
  const root = fixture({
    "notes.txt":
      "- Required `plain-blank.md`\n\n  Illustrative next paragraph.\n\n- Required `space-blank.md`\n  \n  Illustrative next paragraph.\n",
  });

  const result = analyzeDocPaths(root);

  for (const expected of ["plain-blank.md", "space-blank.md"])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
});

test("keeps Markdown sentence exceptions inside their containing paragraphs", () => {
  const root = fixture({
    "docs/guide.md":
      "    illustrative\nRequired `code-boundary.md`\n\nIllustrative heading\n---\nRequired `heading-boundary.md`\n\n> - illustrative context\n> - Required `quote-boundary.md`\n\n`kept.md` is illustrative.\n",
  });

  const result = analyzeDocPaths(root);

  for (const expected of [
    "code-boundary.md",
    "heading-boundary.md",
    "quote-boundary.md",
  ])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("kept.md does not resolve"),
    ),
  );
});

test("keeps tracked-text sentence exceptions within their current sections", () => {
  const root = fixture({
    "notes.txt":
      "Illustrative heading\n---\nRequired `setext-missing.md`\n\nIllustrative prose.\n# Required paths\nRequired `atx-missing.md`\n\n`same-sentence.md` is illustrative.\n",
  });

  const result = analyzeDocPaths(root);

  for (const expected of ["setext-missing.md", "atx-missing.md"])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("same-sentence.md does not resolve"),
    ),
  );
});

test("does not let prose exceptions suppress tracked paths inside headings", () => {
  const root = fixture({
    "notes.txt":
      "# Required `heading-missing.md`\nThis following prose is illustrative.\n\n# Required `blank-separated.md`\n\nThis prose is illustrative.\n\n# `same-line.md` is illustrative.\n",
  });

  const result = analyzeDocPaths(root);

  for (const expected of ["heading-missing.md", "blank-separated.md"])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("same-line.md does not resolve"),
    ),
  );
});

test("isolates indented code candidates from following illustrative prose", () => {
  const root = fixture({
    "notes.txt":
      "Illustrative context\n    Required `preceding-code.md`\n\n    Required `indented-missing.md`\nIllustrative prose.\n\n`same-context.md` is illustrative.\n",
  });

  const result = analyzeDocPaths(root);

  assert.ok(
    result.advisories.some((item) =>
      item.includes("preceding-code.md does not resolve"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("indented-missing.md does not resolve"),
    ),
  );
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("same-context.md does not resolve"),
    ),
  );
});

test("keeps multi-digit numbered-list sentence exceptions through continuations", () => {
  const root = fixture({
    "notes.txt":
      "10. Required `one-line-numbered.md` is illustrative.\n\n10. Required `wrapped-numbered.md` is\n    illustrative.\n\n10. This continuation is illustrative\n    Required `continued-numbered.md`.\n\n10. Required `separate-numbered.md` is\n\n    illustrative.\n\n10. This continuation is illustrative\n\n    Required `separate-continuation.md`.\n\n10. Required `heading-boundary.md` is\n    ## Illustrative\n\n10. Required `fence-boundary.md` is\n    ```\n    illustrative\n",
  });

  const result = analyzeDocPaths(root);

  assert.ok(
    !result.advisories.some((item) =>
      item.includes("one-line-numbered.md does not resolve"),
    ),
  );
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("wrapped-numbered.md does not resolve"),
    ),
  );
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("continued-numbered.md does not resolve"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("separate-numbered.md does not resolve"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("separate-continuation.md does not resolve"),
    ),
  );
  for (const expected of ["heading-boundary.md", "fence-boundary.md"])
    assert.ok(
      result.advisories.some((item) =>
        item.includes(`${expected} does not resolve`),
      ),
      expected,
    );
});

test("keeps Markdown heading sentence exceptions on the heading line", () => {
  const root = fixture({
    "docs/guide.md":
      "# `same-heading.md` is illustrative.\n\n# Required `separate-heading.md`\nIllustrative prose.\n",
  });

  const result = analyzeDocPaths(root);

  assert.ok(
    !result.advisories.some((item) =>
      item.includes("same-heading.md does not resolve"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("separate-heading.md does not resolve"),
    ),
  );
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
    "stale.txt": "tracked text\n",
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
  fs.rmSync(path.join(root, "stale.txt"));

  const result = analyzeDocPaths(root);

  assert.ok(
    !result.advisories.some((item) => /(?:absent-)?submodule/.test(item)),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("stale.txt:1 [coverage] incomplete coverage"),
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
    "docs/replaced.txt",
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

test("leaves dynamic inline paths to manual review without suppressing static paths", () => {
  const dynamicPath = `prefix/\${value}/file.md`;
  const root = fixture({
    "example.mjs": `const dynamic = \`${dynamicPath}\`; const staticPath = \`missing.md\`;\n`,
    "guide.md": `\`${dynamicPath}\`\n\n\`missing.md\`\n`,
  });
  const result = analyzeDocPaths(root);
  assert.ok(!result.advisories.some((item) => item.includes(dynamicPath)));
  for (const file of ["example.mjs", "guide.md"])
    assert.ok(
      result.advisories.some(
        (item) =>
          item.startsWith(`${file}:`) &&
          item.includes("missing.md does not resolve"),
      ),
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

test("checks literal ADR citations in tracked text from the repository root", () => {
  const root = fixture({
    "docs/adr/decision.md": "# Decision\n",
    "src/nested/example.rs": [
      "// See docs/adr/decision.md.",
      "// See `docs/adr/decision.md:12`.",
      "// See docs/adr/missing.md:12:3.",
      "// See `docs/adr/quoted-missing.md`.",
      "// docs/adr/solo.md is absent.",
      "// docs/adr/old.md is absent; docs/adr/required.md must exist.",
      "// `docs/adr/quoted-old.md` is absent; docs/adr/mixed-required.md must exist.",
      "// See docs/adr/absent.md.",
    ].join("\n"),
  });
  const result = analyzeDocPaths(root);
  const citations = result.advisories.filter((item) =>
    item.includes("[citation]"),
  );
  assert.equal(citations.length, 7, citations.join("\n"));
  for (const name of [
    "missing",
    "quoted-missing",
    "old",
    "required",
    "quoted-old",
    "mixed-required",
    "absent",
  ])
    assert.equal(
      citations.filter((item) => item.includes(`docs/adr/${name}.md `)).length,
      1,
    );
  assert.ok(
    !result.advisories.some((item) => item.includes("docs/adr/decision.md")),
  );
  assert.ok(
    !result.advisories.some((item) => item.includes("docs/adr/solo.md")),
  );
});

test("keeps bare ADR citation recognition bounded to complete literal tokens", () => {
  const root = fixture({
    "source.txt": [
      "https://example.com/docs/adr/url.md",
      "prefixdocs/adr/prefix.md",
      "édocs/adr/unicode-prefix.md",
      "other/docs/adr/nested.md",
      "/docs/adr/absolute.md",
      "docs/adr/backup.md.bak",
      "docs/adr/child.md/more",
      `docs/adr/\${dynamic}.md`,
      "docs/adr/<slug>.md",
      "docs/adr/unicode-é.md",
    ].join("\n"),
  });
  fs.writeFileSync(path.join(root, "untracked.txt"), "docs/adr/untracked.md");
  assert.deepEqual(analyzeDocPaths(root).advisories, []);
});

test("limits inline path guesses to standalone static filename tokens", () => {
  const skipped = [
    "inputVolume / 100",
    "ilammy/msvc-dev-cmd@v1",
    'dofile("Scripts/DCS-BIOS/BIOS.lua")',
    "open('docs/missing.md')",
    "value=docs/missing.md",
  ];
  const required = [
    "src/missing.rs:12:3",
    "../missing-dir/",
    "src\\missing.ts",
    "자료/없는.md",
  ];
  const content = [...skipped, ...required, "src/present.rs", "자료/", "./src/"]
    .map((value) => `\`${value}\``)
    .join("\n\n");
  const root = fixture({
    "guide.md": content,
    "source.txt": content,
    "src/present.rs": "// Present\n",
    "자료/present.txt": "Present\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.blocking.length, 0);
  for (const file of ["guide.md", "source.txt"]) {
    const findings = result.advisories.filter((item) =>
      item.startsWith(`${file}:`),
    );
    assert.equal(findings.length, required.length, findings.join("\n"));
    for (const value of required)
      assert.ok(
        findings.some((item) =>
          item.includes(value.replace(/:\d+(?::\d+)?$/, "")),
        ),
      );
  }
});

test("validates complete Markdown inline tokens before destination normalization", () => {
  const root = fixture({
    "README.md": [
      "# Root",
      "",
      "`docs/present%20file.md`",
      "",
      "`docs/missing%20file.md`",
      "",
      "`inputVolume/100?1:0`",
      "",
      "`inputVolume/100#call()`",
      "",
      "`docs/page.md#section`",
      "",
      "[page](docs/page.md)",
      "",
    ].join("\n"),
    "docs/present file.md": "# Present\n",
    "docs/page.md": "# Section\n",
  });
  const result = analyzeDocPaths(root);
  assert.deepEqual(result.blocking, []);
  assert.equal(result.advisories.length, 1, result.advisories.join("\n"));
  assert.match(
    result.advisories[0],
    /\[inline\] docs\/missing%20file\.md does not resolve/,
  );
});

test("keeps filename-only inline fragment references in path coverage", () => {
  const root = fixture({
    "README.md": [
      "# Root",
      "",
      "`missing.md#section`",
      "",
      "`page.md#missing-heading`",
      "",
      "`page.md#section`",
      "",
    ].join("\n"),
    "page.md": "# Section\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.advisories.length, 2, result.advisories.join("\n"));
  assert.ok(
    result.advisories.some((item) =>
      item.includes("[inline] missing.md#section does not resolve"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("[fragment] #missing-heading does not match"),
    ),
  );
});

test("normalizes supported non-Markdown inline destinations before resolving files", () => {
  const root = fixture({
    "src/source.txt": [
      "`page.md#section`",
      "`page.md#uninspected-heading`",
      "`missing.md#section`",
      "`present%20file.md`",
      "`missing%20file.md`",
      "`docs/adr/decision.md`",
    ].join("\n\n"),
    "src/page.md": "# Section\n",
    "src/present file.md": "# Present\n",
    "docs/adr/decision.md": "# Decision\n",
  });
  const result = analyzeDocPaths(root);
  assert.equal(result.advisories.length, 2, result.advisories.join("\n"));
  assert.ok(
    result.advisories.some((item) =>
      item.includes("[inline] missing.md#section does not resolve"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("[inline] missing%20file.md does not resolve"),
    ),
  );
});

test("preserves CommonMark sentence exceptions in table-looking text", () => {
  const root = fixture({
    "docs/guide.md":
      "| Example |\n| --- |\n| absent `missing/file.md` |\n\nRequired `missing/required.md`.\n",
  });
  const result = analyzeDocPaths(root);
  assert.ok(
    !result.advisories.some((item) =>
      item.includes("missing/file.md does not resolve"),
    ),
  );
  assert.ok(
    result.advisories.some((item) =>
      item.includes("missing/required.md does not resolve"),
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
  const root = fixture({ "guide.md": "`missing.md`\n" });
  const result = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0);
  assert.match(result.stdout, /Legacy unresolved-link gate passed/);
  assert.match(result.stdout, /Advisory candidates checked: 1/);
  assert.doesNotMatch(result.stdout, /All .*verified|tracked Markdown files/);
});

test("prioritizes explicit advisories and discloses per-kind truncation", () => {
  const root = fixture({
    "a-noise.md": Array.from(
      { length: 105 },
      (_, index) => `\`missing-${index}.md\``,
    ).join("\n\n"),
    "docs/z-explicit.md":
      "[broken](missing.md)\n[reference][ref]\n![image][img]\n[fragment](../target.md#missing)\n[fallback](root.md)\n\n[ref]: missing-reference\n[img]: missing-image\n",
    "target.md": "# Target\n",
    "root.md": "# Root\n",
    "zz-notes.txt": "docs/adr/missing.md\n",
    "zzz-coverage.md": "[manual](html.md#unknown)\n",
    "html.md": "<div>HTML</div>\n",
  });
  const normal = spawnSync(process.execPath, [script, "--root", root], {
    encoding: "utf8",
  });
  const verbose = spawnSync(
    process.execPath,
    [script, "--root", root, "--verbose"],
    { encoding: "utf8" },
  );
  assert.equal(normal.status, 1);
  assert.equal(verbose.status, 1);
  const advisoryLines = (output) =>
    output.split("\n").filter((line) => /^⚠️ {2}ADVISORY .*:\d+ \[/.test(line));
  const shown = advisoryLines(normal.stdout);
  const all = advisoryLines(verbose.stdout);
  assert.equal(shown.length, 100);
  assert.equal(all.length, 112);
  assert.deepEqual(shown, all.slice(0, 100));
  assert.deepEqual(
    shown.slice(0, 5).map((line) => line.match(/:\d+ \[([^\]]+)\]/)[1]),
    ["link", "reference", "image", "fragment", "fallback"],
  );
  for (const kind of [
    "link",
    "reference",
    "image",
    "fragment",
    "fallback",
    "coverage",
    "citation",
  ])
    assert.match(
      normal.stdout,
      new RegExp(`Advisory ${kind}: 1 total, 1 shown, 0 omitted`),
    );
  assert.match(
    normal.stdout,
    /Advisory inline: 105 total, 93 shown, 12 omitted/,
  );
  assert.match(
    verbose.stdout,
    /Advisory inline: 105 total, 105 shown, 0 omitted/,
  );
  assert.match(normal.stdout, /12 additional advisory finding\(s\) suppressed/);
  assert.doesNotMatch(verbose.stdout, /suppressed/);
  assert.deepEqual(
    normal.stdout.split("\n").filter((line) => line.startsWith("❌")),
    verbose.stdout.split("\n").filter((line) => line.startsWith("❌")),
  );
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

test("resolves only exact Markdown ADR inline citations from the repository root", () => {
  const root = fixture({
    "docs/adr/valid.md": "# Valid\n",
    "nested/docs/adr/shadow.md": "# Shadow\n",
    "nested/other/docs/adr/relative.md": "# Relative\n",
    "nested/guide.md": [
      "`docs/adr/valid.md:12:3`",
      "`docs/adr/shadow.md`",
      "`other/docs/adr/relative.md`",
      "`./docs/adr/shadow.md`",
      "[relative](docs/adr/shadow.md)",
      "`docs/adr/optional.md` is absent.",
      "Bare docs/adr/bare-missing.md stays outside Markdown coverage.",
      "`other/docs/adr/missing.md`",
    ].join("\n\n"),
  });
  const result = analyzeDocPaths(root);
  assert.deepEqual(result.blocking, []);
  assert.deepEqual(result.advisories, [
    "nested/guide.md:3 [citation] docs/adr/shadow.md does not resolve inside the repository",
    "nested/guide.md:15 [inline] other/docs/adr/missing.md does not resolve inside the repository",
  ]);
});
