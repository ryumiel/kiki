import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { test } from "node:test";
import {
  analyze,
  initializeGit,
  observeReads,
  tempRoot,
  trackAll,
  useRepositoryFixture,
  write,
} from "./test-fixture.mjs";

useRepositoryFixture();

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

test("leaves ignore policy manual and never reads ignore files", () => {
  write(
    "docs/harness/external-harness-boundary.md",
    "## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| `.scratch/` | state |\n",
  );
  write(".gitignore", "!.scratch/\n");
  write("nested/.gitignore", "*\n");
  initializeGit();
  trackAll();
  const { result, reads } = observeReads(() =>
    analyze({ includeMechanicalCoverage: true }),
  );
  assert.deepEqual(
    result.filter((item) => item.rule.startsWith("harness_")),
    [],
  );
  assert.ok(!reads.some(({ requested }) => requested.endsWith(".gitignore")));
});

for (const [glob, git] of [
  [".scratch/", false],
  ["**/scratch", true],
]) {
  test(`reports incomplete harness coverage for ${glob} with Git ${git}`, () => {
    write(
      "docs/harness/external-harness-boundary.md",
      `## Declared Harness Working Directories\n\n| Glob | What it holds |\n| --- | --- |\n| \`${glob}\` | state |\n`,
    );
    if (git) initializeGit();
    assert.deepEqual(
      analyze({ includeMechanicalCoverage: true })
        .filter((item) => item.rule.startsWith("harness_"))
        .map((item) => item.rule),
      ["harness_incomplete"],
    );
  });
}
