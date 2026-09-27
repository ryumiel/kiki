import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import {
  analyze,
  initializeGit,
  tempRoot,
  trackAll,
  useRepositoryFixture,
  write,
} from "./test-fixture.mjs";

useRepositoryFixture();

test("reports harness negations while accepting a declared ignored directory", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    [
      "# Harness",
      "",
      "## Declared Harness Working Directories",
      "",
      "| Glob | What it holds |",
      "|------|---------------|",
      "| `.scratch/` | fixture state |",
      "",
    ].join("\n"),
  );
  write(".gitignore", ".scratch/\n");
  const initial = analyze({ includeMechanicalCoverage: true });
  assert.equal(
    initial.filter((item) => item.rule.startsWith("harness_")).length,
    1,
  );
  assert.equal(
    initial.find((item) => item.rule.startsWith("harness_")).rule,
    "harness_incomplete",
  );

  initializeGit();
  const passing = analyze({ includeMechanicalCoverage: true });
  assert.equal(
    passing.filter((item) => item.rule.startsWith("harness_")).length,
    0,
  );

  write(".gitignore", ".scratch/\n!.scratch/keep.md\n");
  const negated = analyze({ includeMechanicalCoverage: true });
  assert.ok(negated.some((item) => item.rule === "harness_negation"));
});

test("requires the root ignore policy and rejects nested harness exceptions", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    [
      "# Harness",
      "",
      "## Declared Harness Working Directories",
      "",
      "| Glob | What it holds |",
      "|------|---------------|",
      "| `.scratch/` | fixture state |",
      "",
    ].join("\n"),
  );
  write(".gitignore", "\n");
  initializeGit();
  const globalExclude = path.join(tempRoot, "global-excludes.gitignore");
  fs.writeFileSync(globalExclude, ".scratch/\n", "utf8");
  assert.equal(
    spawnSync("git", ["config", "core.excludesFile", globalExclude], {
      cwd: tempRoot,
    }).status,
    0,
  );
  let findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(findings.some((item) => item.rule === "harness_ignore"));

  write(".gitignore", ".scratch/\n");
  write(".scratch/.gitignore", "!keep.md\n");
  findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(findings.some((item) => item.rule === "harness_negation"));
});

test("does not accept a relative global excludes file as repository policy", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    [
      "# Harness",
      "",
      "## Declared Harness Working Directories",
      "",
      "| Glob | What it holds |",
      "|------|---------------|",
      "| `logs/` | fixture state |",
      "",
    ].join("\n"),
  );
  write(".gitignore", "\n");
  write("desktop/owned.md", "tracked scope\n");
  write("desktop/.gitignore", "logs\n");
  initializeGit();
  trackAll();
  assert.equal(
    spawnSync("git", ["config", "core.excludesFile", "desktop/.gitignore"], {
      cwd: tempRoot,
    }).status,
    0,
  );

  const findings = analyze({ includeMechanicalCoverage: true });

  assert.ok(findings.some((item) => item.rule === "harness_ignore"));
});

test("rejects a broad root negation even when verbose ignore reports a match", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    [
      "# Harness",
      "",
      "## Declared Harness Working Directories",
      "",
      "| Glob | What it holds |",
      "|------|---------------|",
      "| `.scratch/` | fixture state |",
      "",
    ].join("\n"),
  );
  write(".gitignore", ".scratch/\n!*\n");
  initializeGit();

  const findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(findings.some((item) => item.rule === "harness_ignore"));
  assert.ok(findings.some((item) => item.rule === "harness_negation"));
});

test("finds unanchored nested harness leakage and unsupported glob declarations", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    [
      "# Harness",
      "",
      "## Declared Harness Working Directories",
      "",
      "| Glob | What it holds |",
      "|------|---------------|",
      "| `.scratch` | fixture state |",
      "| `*.unsupported` | manual only |",
      "",
    ].join("\n"),
  );
  write(".gitignore", ".scratch\n");
  write("nested/.scratch/leak.md", "tracked by mistake\n");
  initializeGit();
  assert.equal(
    spawnSync("git", ["add", "-f", "nested/.scratch/leak.md"], {
      cwd: tempRoot,
    }).status,
    0,
  );
  trackAll();

  const findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(findings.some((item) => item.rule === "harness_tracked"));
  assert.ok(findings.some((item) => item.rule === "harness_incomplete"));
});

test("detects nested parent ignore re-inclusions without creating a harness path", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    [
      "# Harness",
      "",
      "## Declared Harness Working Directories",
      "",
      "| Glob | What it holds |",
      "|------|---------------|",
      "| `.ephemeral/` | planning state |",
      "",
    ].join("\n"),
  );
  write(".gitignore", ".ephemeral/\n");
  write("nested/owned.md", "tracked parent\n");
  write("nested/.gitignore", "!.ephemeral/\n");
  initializeGit();
  trackAll();

  const findings = analyze({ includeMechanicalCoverage: true });

  assert.ok(findings.some((item) => item.rule === "harness_ignore"));
  assert.ok(findings.some((item) => item.rule === "harness_negation"));
  assert.ok(!fs.existsSync(path.join(tempRoot, "nested/.ephemeral")));
});

test("accepts repository ancestor ignore rules for multi-component declarations", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    "# Harness\n\n## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| `foo/bar/` | fixture |\n",
  );
  write(".gitignore", "# repository\n");
  write("foo/.gitignore", "bar/\n");
  initializeGit();
  trackAll();
  const findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(!findings.some((item) => item.rule === "harness_ignore"));
  assert.ok(!fs.existsSync(path.join(tempRoot, "foo/bar")));
});

test("reports relevant negations in admitted ancestor ignore files", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    "# Harness\n\n## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| `foo/bar/` | fixture |\n",
  );
  write(".gitignore", "# repository\n");
  write("foo/.gitignore", "bar/*\n!bar/keep.md\n");
  initializeGit();
  trackAll();
  let findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(findings.some((item) => item.rule === "harness_negation"));
  write("foo/.gitignore", "bar/*\n!unrelated/keep.md\n");
  findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(
    !findings.some(
      (item) =>
        item.rule === "harness_negation" || item.rule === "harness_ignore",
    ),
  );
  assert.ok(!fs.existsSync(path.join(tempRoot, "foo/bar")));
});

test("does not silently drop unsupported harness declaration rows", () => {
  initializeGit();
  write(".gitignore", ".scratch/\n");
  for (const row of [
    "| .other/ | unformatted declaration |",
    "| `.other/` extra | ambiguous declaration |",
    ".other/ | no leading pipe |",
  ]) {
    write(
      "docs/harness/external-harness-boundary.md",
      [
        "# Harness",
        "",
        "## Declared Harness Working Directories",
        "",
        "| Glob | What it holds |",
        "|------|---------------|",
        "| `.scratch/` | ignored |",
        row,
        "",
      ].join("\n"),
    );
    const findings = analyze({ includeMechanicalCoverage: true });
    assert.ok(
      findings.some((item) => item.rule === "harness_incomplete"),
      row,
    );
  }
});

test("finds nested canonical directory leakage with non-ASCII tracked paths", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    [
      "# Harness",
      "",
      "## Declared Harness Working Directories",
      "",
      "| Glob | What it holds |",
      "|------|---------------|",
      "| `.ephemeral/` | planning state |",
      "",
    ].join("\n"),
  );
  write(".gitignore", ".ephemeral/\n");
  write("nested/.ephemeral/안.txt", "tracked by mistake\n");
  initializeGit();
  assert.equal(
    spawnSync("git", ["add", "-f", "nested/.ephemeral/안.txt"], {
      cwd: tempRoot,
    }).status,
    0,
  );
  trackAll();

  const findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(
    findings.some(
      (item) => item.rule === "harness_tracked" && item.file === ".ephemeral/",
    ),
  );
  assert.ok(!findings.some((item) => item.rule === "harness_ignore"));
});

for (const [name, content, incomplete] of [
  [
    "accepts a canonical GFM harness table without outer pipes",
    "Glob | What it holds\n--- | ---\n`.scratch/` | state with an escaped \\| pipe",
    false,
  ],
  [
    "accepts formatted canonical harness table headers",
    "| **Glob** | What it holds |\n| --- | --- |\n| `.scratch/` | state |",
    false,
  ],
  [
    "does not parse a fenced harness declaration as a table",
    "```md\n| Glob | What it holds |\n| --- | --- |\n| `.scratch/` | state |\n```",
    true,
  ],
  [
    "does not borrow a harness table from a later peer section",
    "## Other\n\n| Glob | What it holds |\n| --- | --- |\n| `.scratch/` | state |",
    true,
  ],
]) {
  test(name, () => {
    write(
      "docs/harness/external-harness-boundary.md",
      `# Harness\n\n## Declared Harness Working Directories\n\n${content}\n`,
    );
    write(".gitignore", ".scratch/\n");
    initializeGit();
    trackAll();
    const findings = analyze({ includeMechanicalCoverage: true }).filter(
      (item) => item.rule.startsWith("harness_"),
    );
    assert.deepEqual(
      findings.map((item) => item.rule),
      incomplete ? ["harness_incomplete"] : [],
    );
  });
}

test("reports unsupported admitted ignore negations as incomplete coverage", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    "# Harness\n\n## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| `foo/bar/` | fixture |\n",
  );
  write(".gitignore", "foo/bar/*\n!**/bar/\n!**/bar/allowed.txt\n");
  initializeGit();
  trackAll();
  const findings = analyze({ includeMechanicalCoverage: true }).filter((item) =>
    item.rule.startsWith("harness_"),
  );
  assert.deepEqual(
    findings.map((item) => item.rule),
    ["harness_incomplete"],
  );
  assert.match(findings[0].message, /negation/);
  assert.ok(!fs.existsSync(path.join(tempRoot, "foo/bar")));
});

for (const [name, source, negation] of [
  ["ancestor globstar", "foo/.gitignore", "!**/bar/allowed.txt"],
  ["root basename", ".gitignore", "!allowed.txt"],
  ["ancestor basename", "foo/.gitignore", "!allowed.txt"],
]) {
  test(`keeps ${name} negation scope manual`, () => {
    write(
      "docs/harness/external-harness-boundary.md",
      "# Harness\n\n## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| `foo/bar/` | fixture |\n",
    );
    write(".gitignore", "foo/bar/*\n");
    write(
      source,
      `${source === ".gitignore" ? "foo/bar/*" : "bar/*"}\n${negation}\n`,
    );
    initializeGit();
    trackAll();
    const findings = analyze({ includeMechanicalCoverage: true }).filter(
      (item) => item.rule.startsWith("harness_"),
    );
    assert.deepEqual(
      findings.map((item) => item.rule),
      ["harness_incomplete"],
    );
    assert.ok(!fs.existsSync(path.join(tempRoot, "foo/bar")));
  });
}

test("retains unknown negation coverage alongside known violations and tracked leaks", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    "# Harness\n\n## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| `foo/bar/` | fixture |\n",
  );
  write(".gitignore", "foo/bar/*\n!foo/bar/known.txt\n!**/bar/allowed.txt\n");
  write("foo/bar/tracked.txt", "tracked fixture\n");
  initializeGit();
  trackAll();
  assert.equal(
    spawnSync("git", ["add", "-f", "foo/bar/tracked.txt"], { cwd: tempRoot })
      .status,
    0,
  );
  const rules = analyze({ includeMechanicalCoverage: true })
    .filter((item) => item.rule.startsWith("harness_"))
    .map((item) => item.rule)
    .sort();
  assert.deepEqual(rules, [
    "harness_incomplete",
    "harness_negation",
    "harness_tracked",
  ]);
});

for (const [glob, file, leaks] of [
  ["scratch/", "scratch", false],
  ["scratch/", "nested/scratch", false],
  ["scratch/", "nested/scratch/file.txt", true],
  ["scratch", "scratch", true],
  ["scratch", "nested/scratch", true],
  ["foo/bar/", "foo/bar", false],
  ["foo/bar/", "foo/bar/file.txt", true],
]) {
  test(`matches tracked ${file} against harness declaration ${glob}`, () => {
    write(
      "docs/harness/external-harness-boundary.md",
      `# Harness\n\n## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| \`${glob}\` | fixture |\n`,
    );
    write(".gitignore", `${glob}\n`);
    write(file, "tracked fixture\n");
    initializeGit();
    trackAll();
    assert.equal(
      spawnSync("git", ["add", "-f", file], { cwd: tempRoot }).status,
      0,
    );
    const findings = analyze({ includeMechanicalCoverage: true });
    assert.equal(
      findings.some((item) => item.rule === "harness_tracked"),
      leaks,
    );
  });
}
