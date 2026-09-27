import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, test } from "node:test";
import { analyzeRepository, formatReport } from "./check-doc-conformance.mjs";

let tempRoot;

beforeEach(() => {
  tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-doc-check-"));
  fs.writeFileSync(path.join(tempRoot, "MAP.md"), "# MAP\n", "utf8");
});

afterEach(() => {
  fs.rmSync(tempRoot, { recursive: true, force: true });
});

function write(relPath, content) {
  const fullPath = path.join(tempRoot, relPath);
  fs.mkdirSync(path.dirname(fullPath), { recursive: true });
  fs.writeFileSync(fullPath, content, "utf8");
}

function initializeGit() {
  assert.equal(spawnSync("git", ["init", "-q"], { cwd: tempRoot }).status, 0);
}

function trackAll() {
  assert.equal(spawnSync("git", ["add", "-A"], { cwd: tempRoot }).status, 0);
}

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

test("detects unresolved placeholders in durable docs while skipping examples", () => {
  write(
    "docs/arch/real-doc.md",
    [
      "# Real Doc",
      "",
      "This durable doc still has <fill me in> text.",
      "",
      "```md",
      "# <Intentional Template Example>",
      "```",
      "",
    ].join("\n"),
  );
  write(
    "docs/guidelines/adr-template.md",
    ["# ADR Template", "", "# ADR-<id>: <Title>", ""].join("\n"),
  );

  const findings = analyzeRepository({ root: tempRoot });

  assert.deepEqual(
    findings.map((finding) => finding.rule),
    ["placeholder"],
  );
  assert.equal(findings[0].file, "docs/arch/real-doc.md");
  assert.equal(findings[0].line, 3);
  assert.match(findings[0].context, /<fill me in>/);
});

test("does not treat inline code generics as unresolved placeholders", () => {
  write(
    "docs/arch/generics.md",
    [
      "# Generics",
      "",
      "Use `Result<_, String>` only in examples, not public APIs.",
      "The map stores `HashMap<String, ControlValue>` values.",
      "",
    ].join("\n"),
  );

  const findings = analyzeRepository({ root: tempRoot });

  assert.equal(findings.length, 0);
});

test("reports index entries that are missing, duplicate, or unresolved", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- [one.md](one.md)\n- [one again](one.md)\n- [gone](gone.md)\n",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.deepEqual(
    findings
      .filter((finding) => finding.rule.startsWith("index_"))
      .map((finding) => finding.rule),
    ["index_duplicate", "index_unresolved"],
  );
});

test("does not register nested READMEs as bucket indexes", () => {
  write("docs/specs/feature/detail.md", "# Detail\n");
  write("docs/specs/feature/README.md", "# Local notes\n");
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(
    !findings.some(
      (item) =>
        item.file === "docs/specs/feature/README.md" &&
        item.rule.startsWith("index_"),
    ),
  );
});

test("counts only bucket listing links as index entries", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "See [one](one.md) for the introduction and [directory](nested/).",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | listed once |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_duplicate"));
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("recognizes formatted and optional-pipe canonical table document cells", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Status | Document | Notes |",
      "| --- | --- | --- |",
      "| Current | [one](one.md) | listed without a leading pipe |",
      "| Current | **[two](two.md)** | formatted document cell |",
      "",
      "Document | Notes |",
      "--- | --- |",
      "[one](one.md) | listed without a leading pipe |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(
    findings.some(
      (item) =>
        item.rule === "index_duplicate" && item.message.endsWith(" 2 times"),
    ),
  );
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("reports resolved non-members in canonical bucket listings", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/arch/overview.md", "# Overview\n");
  write("docs/specs/nested/child.md", "# Child\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "See [architecture](../arch/overview.md).",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | member |",
      "| [architecture](../arch/overview.md) | non-member |",
      "| [child](nested/child.md) | non-member |",
      "| [self](README.md) | non-member |",
      "| [directory](nested/) | navigation |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();
  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.deepEqual(
    findings
      .filter((item) => item.rule === "index_non_member")
      .map((item) => item.line),
    [8, 9, 10],
  );
  assert.ok(
    !findings.some(
      (item) =>
        item.file === "docs/specs/README.md" &&
        ["index_missing", "index_duplicate", "index_unresolved"].includes(
          item.rule,
        ),
    ),
  );
});

test("reports external canonical entries but excludes external prose citations", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "See [reference](https://example.com/reference).",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | member |",
      "| [remote](https://example.com/remote.md) | non-member |",
      "| [remote](//example.com/remote.md) | non-member |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();
  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  const indexFindings = findings.filter(
    (item) =>
      item.file === "docs/specs/README.md" && item.rule.startsWith("index_"),
  );
  assert.deepEqual(
    indexFindings.map((item) => [item.rule, item.line]),
    [
      ["index_non_member", 8],
      ["index_non_member", 9],
    ],
  );
});

test("excludes related links and directory navigation from index entries", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "## Documents",
      "",
      "- [one](one.md)",
      "",
      "## Related interfaces",
      "",
      "- [one reference](one.md)",
      "- [directory](nested/)",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_duplicate"));
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("excludes existing directory navigation from ordinary index listings", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/aircraft/f-14.txt", "navigation target without an index\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [one](one.md)",
      "- [Aircraft directory](aircraft/)",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("excludes canonical table rows in related sections from index membership", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [one](one.md)",
      "",
      "## Related documents",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one reference](one.md) | Related material |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_duplicate"));
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("keeps related ownership through nested headings and ends at a peer heading", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [one](one.md)",
      "",
      "## Related documents",
      "",
      "### Further reading",
      "",
      "- [one reference](one.md)",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one reference](one.md) | Related material |",
      "",
      "## Documents",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one again](one.md) | A genuine listing |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(
    findings.some(
      (item) =>
        item.rule === "index_duplicate" && item.message.endsWith(" 2 times"),
    ),
  );
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("leaves same-document index fragments to links-and-paths coverage", () => {
  write(
    "docs/specs/README.md",
    "# Specs\n\n- [Section](#section)\n\n## Section\n",
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
});

test("requires must paths and accepts a declared should-path deviation", () => {
  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(findings.some((finding) => finding.rule === "structure_missing"));

  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n## Accepted deviations\n\n- `docs/specs/`: absent for fixture; revisit when product work starts.\n",
    "utf8",
  );
  write("AGENTS.md", "# Agent\n");
  write("docs/arch/README.md", "# Architecture\n");
  write("docs/ipc/README.md", "# IPC\n");
  write("docs/harness/external-harness-boundary.md", "# Harness\n");
  write("docs/adr/README.md", "# ADR\n");
  write("contracts/README.md", "# Contracts\n");
  write("CONTRIBUTING.md", "# Contributing\n");

  const accepted = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(!accepted.some((finding) => finding.file === "docs/specs/"));
});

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
  const initial = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.equal(
    initial.filter((item) => item.rule.startsWith("harness_")).length,
    1,
  );
  assert.equal(
    initial.find((item) => item.rule.startsWith("harness_")).rule,
    "harness_incomplete",
  );

  initializeGit();
  const passing = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.equal(
    passing.filter((item) => item.rule.startsWith("harness_")).length,
    0,
  );

  write(".gitignore", ".scratch/\n!.scratch/keep.md\n");
  const negated = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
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
  let findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(findings.some((item) => item.rule === "harness_ignore"));

  write(".gitignore", ".scratch/\n");
  write(".scratch/.gitignore", "!keep.md\n");
  findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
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

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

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

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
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

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(findings.some((item) => item.rule === "harness_tracked"));
  assert.ok(findings.some((item) => item.rule === "harness_incomplete"));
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

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(
    findings.some(
      (item) => item.rule === "harness_tracked" && item.file === ".ephemeral/",
    ),
  );
  assert.ok(!findings.some((item) => item.rule === "harness_ignore"));
});

test("checks tracked non-Markdown and reference-style index entries", () => {
  write("docs/specs/guide.txt", "durable guide\n");
  write("docs/tools/tool.md", "# Tool\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [guide][guide]",
      "- [guide duplicate][guide]",
      "- [gone](gone.md)",
      "",
      "[guide]: guide.txt",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(findings.some((item) => item.rule === "index_duplicate"));
  assert.ok(findings.some((item) => item.rule === "index_unresolved"));
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "index_missing_index" &&
        item.file === "docs/tools/README.md",
    ),
  );
  assert.ok(
    !findings.some(
      (item) =>
        item.rule === "index_missing" &&
        item.message.includes("docs/specs/guide.txt"),
    ),
  );
});

test("counts canonical table rows without leading pipes and stops at later prose", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "Document | Notes",
      "--- | ---",
      "[one](one.md) | listed once",
      "[two](two.md) | listed once",
      "",
      "Later prose [gone](gone.md) is not a table member.",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_missing"));
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
  assert.ok(!findings.some((item) => item.rule === "index_duplicate"));
});

test("keeps short canonical rows without leading pipes before following members", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "[one](one.md)",
      "| [two](two.md) | listed after an omitted Notes cell |",
      "Later prose [gone](gone.md) is not a table member.",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_missing"));
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
});

test("continues canonical tables across empty Document cells", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | listed once |",
      "| | Reserved |",
      "| [two](two.md) | listed after the reserved row |",
      "| [gone](gone.md) | unresolved member |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_missing"));
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "index_unresolved" && item.message.includes("gone.md"),
    ),
  );
});

test("continues canonical tables across ordinary Document cells without links", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | listed once |",
      "| Reserved | pending |",
      "| [two](two.md) | listed after the reserved row |",
      "| [gone](gone.md) | unresolved member |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_missing"));
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "index_unresolved" && item.message.includes("gone.md"),
    ),
  );
});

test("recognizes shortcut references in canonical cells before later members", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one] |",
      "| [two](two.md) | explicit member after shortcut |",
      "",
      "[one]: one.md",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_missing"));
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
});

test("stops canonical table membership at a heading with table punctuation", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | listed once |",
      "## Additional | [two](two.md)",
      "More [gone](gone.md) | prose",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("keeps escaped-pipe canonical table rows and later rows in membership", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | a \\| b |",
      "| [two](two.md) | listed after an escaped pipe |",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
});

test("keeps omitted canonical table cells bounded before quoted prose", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) |",
      "| [two](two.md) | listed once |",
      "> See [gone](gone.md) | quoted prose",
      "",
    ].join("\n"),
  );
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "index_missing"));
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
});

test("requires both deviation reason and trigger while must paths remain non-deviable", () => {
  write(
    "MAP.md",
    "# MAP\n\n## Accepted deviations\n\n- `docs/specs/`: absent because no specs exist.\n",
  );
  const withoutTrigger = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(
    withoutTrigger.some(
      (item) => item.rule === "structure_should" && item.file === "docs/specs/",
    ),
  );

  write(
    "MAP.md",
    "# MAP\n\n## Accepted deviations\n\n- `docs/specs/`: absent because no specs exist; revisit when product work starts.\n",
  );
  const withBoth = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(!withBoth.some((item) => item.file === "docs/specs/"));
  assert.ok(
    withBoth.some(
      (item) => item.rule === "structure_missing" && item.file === "AGENTS.md",
    ),
  );
});

test("requires an exact accepted-deviation path token", () => {
  write(
    "MAP.md",
    [
      "# MAP",
      "",
      "## Accepted deviations",
      "",
      "- `docs/specs/child/`: absent because the fixture has no specs; revisit when product work starts.",
      "- `docs/guidelines/extra`: absent because the fixture has no guidelines; revisit when product work starts.",
      "- prefix-docs/roadmap/: absent because the fixture has no roadmap; revisit when product work starts.",
      "- `docs/tech-debt/.backup`: absent because the fixture has no debt; revisit when product work starts.",
      "",
    ].join("\n"),
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  for (const shouldPath of [
    "docs/specs/",
    "docs/guidelines/",
    "docs/roadmap/",
    "docs/tech-debt/",
  ])
    assert.ok(
      findings.some(
        (item) => item.rule === "structure_should" && item.file === shouldPath,
      ),
      shouldPath,
    );
});

test("accepts only complete code or plain-text deviation paths", () => {
  write(
    "MAP.md",
    [
      "# MAP",
      "",
      "## Accepted deviations",
      "",
      "- docs/specs/**archive**/: absent because the fixture has no specs; revisit when product work starts.",
      "- docs/specs/@archive/: absent because the fixture has no specs; revisit when product work starts.",
      "- docs/tech-debt/+archive/: absent because the fixture has no debt; revisit when product work starts.",
      "- docs/guidelines/: absent because the fixture has no guidelines; revisit when product work starts.",
      "- `docs/roadmap/`: absent because the fixture has no roadmap; revisit when product work starts.",
      "",
    ].join("\n"),
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(
    findings.some(
      (item) => item.rule === "structure_should" && item.file === "docs/specs/",
    ),
  );
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "structure_should" && item.file === "docs/tech-debt/",
    ),
  );
  assert.ok(!findings.some((item) => item.file === "docs/guidelines/"));
  assert.ok(!findings.some((item) => item.file === "docs/roadmap/"));
});

test("does not let adjacent inline code shorten a plain deviation path", () => {
  write(
    "MAP.md",
    [
      "# MAP",
      "",
      "## Accepted deviations",
      "",
      "- docs/specs/`archive/`: absent because the fixture has no specs; revisit when product work starts.",
      "",
    ].join("\n"),
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(
    findings.some(
      (item) => item.rule === "structure_should" && item.file === "docs/specs/",
    ),
  );
});

test("accepts a plain deviation path before a continuation paragraph", () => {
  write(
    "MAP.md",
    [
      "# MAP",
      "",
      "## Accepted deviations",
      "",
      "- docs/specs/",
      "",
      "  absent because the fixture has no specs; revisit when product work starts.",
      "",
    ].join("\n"),
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.file === "docs/specs/"));
});

test("requires contained directories while retaining contained directory symlinks", (t) => {
  let outside;
  try {
    outside = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-doc-check-outside-"));
    const escaped = path.join(tempRoot, "docs", "arch");
    const containedTarget = path.join(tempRoot, "docs", "ipc-target");
    fs.mkdirSync(path.dirname(escaped), { recursive: true });
    fs.mkdirSync(escaped);
    fs.mkdirSync(containedTarget, { recursive: true });
    fs.writeFileSync(
      path.join(outside, "canary.md"),
      "OUTSIDE_DIRECTORY_CANARY\n",
    );
    const canary = path.join(outside, "canary.md");
    const canonicalCanary = fs.realpathSync(canary);

    const ordinaryFindings = analyzeRepository({
      root: tempRoot,
      includeMechanicalCoverage: true,
    });
    assert.ok(
      !ordinaryFindings.some(
        (item) =>
          item.rule === "structure_missing" && item.file === "docs/arch/",
      ),
    );

    fs.rmdirSync(escaped);
    try {
      fs.symlinkSync(outside, escaped);
      fs.symlinkSync(containedTarget, path.join(tempRoot, "docs", "ipc"));
    } catch (error) {
      if (error.code === "EPERM") {
        t.skip("symlinks unavailable");
        return;
      }
      throw error;
    }

    const { result: findings, reads } = observeReads(() =>
      analyzeRepository({ root: tempRoot, includeMechanicalCoverage: true }),
    );

    assert.ok(
      findings.some(
        (item) =>
          item.rule === "structure_missing" && item.file === "docs/arch/",
      ),
    );
    assert.ok(
      !findings.some(
        (item) =>
          item.rule === "structure_missing" && item.file === "docs/ipc/",
      ),
    );
    assert.ok(
      reads.every(
        ({ requested, resolved }) =>
          requested !== canary && resolved !== canonicalCanary,
      ),
      "escaping directory metadata must not authorize outside content reads",
    );
    assert.doesNotMatch(JSON.stringify(findings), /OUTSIDE_DIRECTORY_CANARY/);

    fs.unlinkSync(escaped);
    fs.writeFileSync(escaped, "not a directory\n", "utf8");
    const regularFileFindings = analyzeRepository({
      root: tempRoot,
      includeMechanicalCoverage: true,
    });
    assert.ok(
      regularFileFindings.some(
        (item) =>
          item.rule === "structure_missing" && item.file === "docs/arch/",
      ),
    );
  } finally {
    if (outside) fs.rmSync(outside, { recursive: true, force: true });
  }
});

test("accepts wrapped deviation entries without borrowing another entry trigger", () => {
  write(
    "MAP.md",
    [
      "# MAP",
      "",
      "## Accepted deviations",
      "",
      "- `docs/specs/`: absent because the fixture has no specs;",
      "  revisit when product work starts.",
      "- `docs/roadmap/`: absent because this fixture has no roadmap.",
      "- Revisit when planning starts.",
      "",
    ].join("\n"),
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.file === "docs/specs/"));
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "structure_should" && item.file === "docs/roadmap/",
    ),
  );
});

test("keeps nested accepted deviations scoped to their section and entry", () => {
  write(
    "MAP.md",
    [
      "# MAP",
      "",
      "## Accepted deviations",
      "",
      "### Product documents",
      "",
      "- `docs/specs/`: absent because the fixture has no specs;",
      "  revisit when product work starts.",
      "- `docs/roadmap/`: absent because the fixture has no roadmap.",
      "- Revisit when planning starts.",
      "- `docs/adr/`: absent because records are not needed; revisit when records exist.",
      "",
      "## Other notes",
      "",
      "- `docs/tech-debt/`: absent because debt is not tracked; revisit when debt exists.",
      "",
    ].join("\n"),
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.file === "docs/specs/"));
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "structure_should" && item.file === "docs/roadmap/",
    ),
  );
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "structure_should" && item.file === "docs/tech-debt/",
    ),
  );
  assert.ok(
    findings.some(
      (item) =>
        item.rule === "structure_non_deviable" && item.file === "docs/adr/",
    ),
  );
  assert.ok(
    findings.some(
      (item) => item.rule === "structure_missing" && item.file === "AGENTS.md",
    ),
  );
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

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(findings.some((item) => item.rule === "harness_ignore"));
  assert.ok(findings.some((item) => item.rule === "harness_negation"));
  assert.ok(!fs.existsSync(path.join(tempRoot, "nested/.ephemeral")));
});

test("flags live guideline status lines but exempts template placeholders and fenced examples", () => {
  write(
    "docs/guidelines/live-template.md",
    "# Template\n\n**Status:** Active\n",
  );
  write("docs/guidelines/template.md", "# Template\n\n**Status:** <status>\n");
  write(
    "docs/guidelines/example.md",
    "# Example\n\n```md\n**Status:** Active\n```\n",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.deepEqual(
    findings
      .filter((item) => item.rule === "structure_lifecycle")
      .map((item) => item.file),
    ["docs/guidelines/live-template.md"],
  );
});

test("uses Markdown structure to distinguish status values from unrelated markup", () => {
  const cases = [
    ["**Status:** Active <https://example.com>", true],
    ["**Status:** Active <!-- note -->", true],
    ["**Status:** <https://example.com>", true],
    ["**Status:** <em>Active</em>", true],
    ["**Status:** Active <status>", true],
    ["**Status:** <status> Active", true],
    ["**Status:** <status>", false],
    ["`**Status:** Active`", false],
    ["    **Status:** Active", false],
    ["<!--\n**Status:** Active\n-->", false],
    ["Some prose **Status:** Active", false],
    ["__Status:__ Active", false],
    ["Status: Active", false],
  ];
  for (const [index, [content]] of cases.entries())
    write(`docs/guidelines/case-${index}.md`, `# Example\n\n${content}\n`);
  write(
    "docs/guidelines/adjacent.md",
    "# Example\n\n**Status:** <status>\n**Status:** Active <!-- note -->\n",
  );
  const actual = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  })
    .filter((item) => item.rule === "structure_lifecycle")
    .map((item) => [item.file, item.line]);
  const expected = cases.flatMap(([, live], index) =>
    live ? [[`docs/guidelines/case-${index}.md`, 3]] : [],
  );
  expected.push(["docs/guidelines/adjacent.md", 4]);
  assert.deepEqual(actual.sort(), expected.sort());
});

test("checks required headings for roadmap, tech-debt, and module docs", () => {
  write(
    "docs/roadmap/example.md",
    [
      "# Example Roadmap",
      "",
      "## Goal",
      "## Why This Is A Roadmap Item",
      "## Current Status",
      "## Pilot-Visible Outcomes",
      "## Technical Enablers",
      "## Key Risks / Unknowns",
      "## Dependencies",
      "## Exit Criteria",
      "## Non-Goals",
      "## Closeout Rule",
      "",
    ].join("\n"),
  );
  write(
    "docs/tech-debt/example.md",
    [
      "# Example Debt",
      "",
      "## Affected Modules",
      "## Impact",
      "## Why It Exists",
      "",
    ].join("\n"),
  );
  write(
    "crates/example/src/README.md",
    ["# Example Module", "", "## Purpose", ""].join("\n"),
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => `${finding.file}:${finding.rule}`),
    [
      "crates/example/src/README.md:required_heading",
      "docs/tech-debt/example.md:required_heading",
    ],
  );
  assert.match(findings[0].message, /Quickstart/);
  assert.match(findings[1].message, /Suggested Cleanup Direction/);
});

test("reports possible discoverability gaps as advisory findings", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- Existing docs only\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.rule),
    ["map_coverage"],
  );
  assert.equal(findings[0].file, "docs/specs/new-capability.md");
  assert.match(findings[0].message, /possible discoverability gap/i);
});

test("treats the owning directory index as discoverability coverage", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- [new-capability.md](new-capability.md)\n",
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/README.md](docs/specs/README.md)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(findings, []);
});

test("requires a real index link rather than a bare filename mention", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "Superseded by new-capability.md; see the link below.",
      "",
      "- [legacy-new-capability.md](legacy-new-capability.md)",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/README.md](docs/specs/README.md)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("does not let a bucket index MAP.md never links suppress findings", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- [new-capability.md](new-capability.md)\n",
  );
  fs.writeFileSync(path.join(tempRoot, "MAP.md"), "# MAP\n", "utf8");

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("does not let an orphan nested index suppress findings", () => {
  write("docs/specs/new-set/page.md", "# Page\n");
  write("docs/specs/new-set/README.md", "# New Set\n\n- [page.md](page.md)\n");
  write("docs/specs/README.md", "# Specs\n\nNothing links the new set.\n");
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/README.md](docs/specs/README.md)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-set/page.md"],
  );
});

test("follows links through an entry document to a nested index", () => {
  write("docs/specs/new-set/page.md", "# Page\n");
  write("docs/specs/new-set/README.md", "# New Set\n\n- [page.md](page.md)\n");
  write(
    "docs/specs/new-set.md",
    "# New Set Entry\n\n- Index: [new-set/README.md](new-set/README.md)\n",
  );
  write("docs/specs/README.md", "# Specs\n\n- [new-set.md](new-set.md)\n");
  // A directory link reaches that directory's README.md.
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(findings, []);
});

test("ignores links inside fenced code blocks when following the chain", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "```md",
      "- [new-capability.md](new-capability.md)",
      "```",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("ignores links inside inline code spans when following the chain", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "Write the entry as `[new-capability.md](new-capability.md)`.",
      "",
      "- Run `make docs`, then read [other.md](other.md) for the `Other` flow.",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("accepts optional titles on Markdown links", () => {
  write("docs/specs/quoted.md", "# Quoted\n");
  write("docs/specs/single.md", "# Single\n");
  write("docs/specs/parenthesized.md", "# Parenthesized\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      '- [quoted.md](quoted.md "Quoted title")',
      "- [single.md](single.md 'Single-quoted title')",
      "- [parenthesized.md](parenthesized.md (Parenthesized title))",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    '# MAP\n\n- [docs/specs/](docs/specs/ "Specs bucket")\n',
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(findings, []);
});

test("does not follow links that resolve outside the repository", () => {
  // The repository root sits two levels below tempRoot so a traversal link
  // lands on a real file outside it.
  const root = path.join(tempRoot, "a", "repo");
  write("a/repo/docs/specs/new-capability.md", "# New Capability\n");
  write(
    "outside.md",
    "# Outside\n\n- [page](a/repo/docs/specs/new-capability.md)\n",
  );
  write("a/repo/MAP.md", "# MAP\n\n- [outside](../../outside.md)\n");

  const findings = analyzeRepository({ root, includeMapCoverage: true });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("does not treat an image as a navigable link", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n![rendered inline](new-capability.md)\n",
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("follows reference-style links through their definitions", () => {
  write("docs/specs/full.md", "# Full\n");
  write("docs/specs/collapsed.md", "# Collapsed\n");
  write("docs/specs/shortcut.md", "# Shortcut\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- Full form: [the full spec][Full Spec]",
      "- Collapsed form: [collapsed][]",
      "- Shortcut form: [shortcut]",
      "",
      '[full spec]: full.md "Full"',
      "[collapsed]: collapsed.md",
      "  [shortcut]: shortcut.md 'Shortcut'",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [Specs][specs]\n\n[specs]: docs/specs/\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(findings, []);
});

test("ignores links inside tilde fences and shorter nested fences", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "~~~md",
      "- [new-capability.md](new-capability.md)",
      "~~~",
      "",
      "````md",
      "```",
      "- [new-capability.md](new-capability.md)",
      "```",
      "````",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("does not follow a symlink that resolves outside the repository", (t) => {
  const root = path.join(tempRoot, "a", "repo");
  write("a/repo/docs/specs/new-capability.md", "# New Capability\n");
  // Resolved from the symlink's own directory this link would reach the page.
  write("outside.md", "# Outside\n\n- [page](new-capability.md)\n");
  write("a/repo/MAP.md", "# MAP\n\n- [link](docs/specs/link.md)\n");
  try {
    fs.symlinkSync(
      path.join("..", "..", "..", "..", "outside.md"),
      path.join(root, "docs", "specs", "link.md"),
    );
  } catch (error) {
    if (error.code === "EPERM") return t.skip("symlinks unavailable");
    throw error;
  }

  const findings = analyzeRepository({ root, includeMapCoverage: true });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("ignores links inside HTML comments", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "<!-- [new-capability.md](new-capability.md) -->",
      "",
      "<!--",
      "- [New capability][cap]",
      "-->",
      "",
      "- [other.md](other.md) <!-- keep --> stays navigable",
      "",
      "[cap]: new-capability.md",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  // The placeholder rule reads the comment markers as angle placeholders;
  // only the coverage rule is under test here.
  assert.deepEqual(
    findings
      .filter((finding) => finding.rule === "map_coverage")
      .map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("does not treat a reference-style image as a link", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "![diagram][cap]",
      "",
      "![shortcut image]",
      "",
      "- [![badge](badge.svg)](other.md)",
      "",
      "[cap]: new-capability.md",
      "[shortcut image]: new-capability.md",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("parses an inline link that breaks across lines", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [New",
      "  capability](",
      "  new-capability.md)",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(findings, []);
});

test("ignores links inside indented code blocks but not nested lists", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "Write an entry as:",
      "",
      "    - [new-capability.md](new-capability.md)",
      "",
      "\t[new-capability.md](new-capability.md)",
      "",
      "- Group",
      "  - Subgroup",
      "    - [other.md](other.md)",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("ignores links inside code spans of any delimiter length", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "Write ``[new-capability.md](new-capability.md)`` or",
      "`` ` [new-capability.md](new-capability.md) ` `` for the entry;",
      "see [other.md](other.md).",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("treats an indented fence line as code, not as an open fence", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "Example:",
      "",
      "    ```",
      "    [new-capability.md](new-capability.md)",
      "",
      "- [other.md](other.md)",
      "- Nested",
      "",
      "    ```md",
      "    [new-capability.md](new-capability.md)",
      "    ```",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("resolves destinations with parentheses, spaces, and encoding", () => {
  write("docs/specs/page(1).md", "# Page 1\n");
  write("docs/specs/with space.md", "# With Space\n");
  write("docs/specs/encoded name.md", "# Encoded\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [Page](page(1).md)",
      "- [Space](<with space.md>)",
      "- [Encoded](encoded%20name.md)",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  // The placeholder rule reads the angle-bracketed destination as an angle
  // placeholder; only the coverage rule is under test here.
  assert.deepEqual(
    findings.filter((finding) => finding.rule === "map_coverage"),
    [],
  );
});

test("ignores query strings and fragments on destinations", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write("docs/specs/what?.md", "# Literal Question Mark\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [Plain view](new-capability.md?plain=1)",
      "- [Section](other.md?plain=1#top)",
      "- [Encoded](what%3F.md)",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(findings, []);
});

test("does not treat an escaped bracket as a link opener", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "Literal syntax: \\[new-capability.md](new-capability.md)",
      "",
      "Escaped backslash, live link: \\\\[other.md](other.md)",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("ignores links inside raw HTML blocks", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "<pre>",
      "[new-capability.md](new-capability.md)",
      "</pre>",
      "",
      "<script>",
      "const s = '[new-capability.md](new-capability.md)';",
      "</script>",
      "",
      "- [other.md](other.md)",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  // The placeholder rule reads the HTML tags as angle placeholders; only the
  // coverage rule is under test here.
  assert.deepEqual(
    findings
      .filter((finding) => finding.rule === "map_coverage")
      .map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("resolves a duplicated reference label to its first definition", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("docs/specs/other.md", "# Other\n");
  write(
    "docs/specs/README.md",
    [
      "# Specs",
      "",
      "- [The spec][spec]",
      "",
      "[spec]: other.md",
      "[spec]: new-capability.md",
      "",
    ].join("\n"),
  );
  fs.writeFileSync(
    path.join(tempRoot, "MAP.md"),
    "# MAP\n\n- [docs/specs/](docs/specs/)\n",
    "utf8",
  );

  const findings = analyzeRepository({
    root: tempRoot,
    includeMapCoverage: true,
  });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

test("CLI remains advisory and exits zero when findings are present", () => {
  write("docs/arch/placeholder.md", "# Placeholder\n\nTODO: fill this in\n");

  const result = spawnSync(
    process.execPath,
    [
      path.join(import.meta.dirname, "check-doc-conformance.mjs"),
      "--root",
      tempRoot,
    ],
    { encoding: "utf8" },
  );

  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /Advisory findings/);
  assert.match(result.stdout, /docs\/arch\/placeholder\.md:3/);
});

test("reports a Gitless dangling MAP source as incomplete without reading it", (t) => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  const map = path.join(tempRoot, "MAP.md");
  fs.rmSync(map);
  try {
    fs.symlinkSync("missing-map-target.md", map);
  } catch (error) {
    if (error.code === "EPERM") return t.skip("symlinks unavailable");
    throw error;
  }

  const { result, reads } = observeReads(() =>
    analyzeRepository({ root: tempRoot, includeMapCoverage: true }),
  );
  const report = formatReport(result);

  assert.ok(
    result.some(
      (item) => item.rule === "source_incomplete" && item.file === "MAP.md",
    ),
  );
  assert.ok(reads.every(({ requested }) => requested !== map));
  assert.match(report, /MAP\.md:1 \[source_incomplete\]/);
  assert.doesNotMatch(report, /No advisory findings\./);
});

test("reports a Gitless dangling MAP source as incomplete with map coverage disabled", (t) => {
  const map = path.join(tempRoot, "MAP.md");
  fs.rmSync(map);
  try {
    fs.symlinkSync("missing-map-target.md", map);
  } catch (error) {
    if (error.code === "EPERM") return t.skip("symlinks unavailable");
    throw error;
  }

  const { result, reads } = observeReads(() =>
    analyzeRepository({
      root: tempRoot,
      includeMechanicalCoverage: true,
      includeMapCoverage: false,
    }),
  );
  const report = formatReport(result);

  assert.ok(
    result.some(
      (item) => item.rule === "source_incomplete" && item.file === "MAP.md",
    ),
  );
  assert.ok(
    result.some(
      (item) => item.rule === "structure_missing" && item.file === "MAP.md",
    ),
  );
  assert.ok(reads.every(({ requested }) => requested !== map));
  assert.match(report, /MAP\.md:1 \[source_incomplete\]/);
  assert.doesNotMatch(report, /No advisory findings\./);
});

test("rejects collected and direct source symlinks before reading their targets", (t) => {
  write("docs/arch/unsafe.md", "TODO: safe placeholder before replacement\n");
  write("docs/specs/README.md", "# Specs\n\n- [entry](entry.md)\n");
  write("docs/specs/entry.md", "# Entry\n");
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
  initializeGit();
  trackAll();
  const outside = fs.mkdtempSync(
    path.join(os.tmpdir(), "kiki-doc-check-outside-"),
  );
  t.after(() => fs.rmSync(outside, { recursive: true, force: true }));
  const canary = path.join(outside, "canary.md");
  fs.writeFileSync(canary, "TODO: OUTSIDE_SOURCE_CANARY\n", "utf8");
  for (const rel of [
    "docs/arch/unsafe.md",
    "docs/specs/README.md",
    "docs/harness/external-harness-boundary.md",
    "MAP.md",
  ]) {
    fs.rmSync(path.join(tempRoot, rel));
    fs.symlinkSync(canary, path.join(tempRoot, rel));
  }

  const { result, reads } = observeReads(() =>
    analyzeRepository({
      root: tempRoot,
      includeMapCoverage: true,
      includeMechanicalCoverage: true,
    }),
  );

  const unsafeSources = [
    "docs/arch/unsafe.md",
    "docs/specs/README.md",
    "docs/harness/external-harness-boundary.md",
    "MAP.md",
  ].map((rel) => path.join(tempRoot, rel));
  assert.ok(
    reads.every(
      ({ requested, resolved }) =>
        !unsafeSources.includes(requested) && resolved !== canary,
    ),
  );
  assert.doesNotMatch(JSON.stringify(result), /OUTSIDE_SOURCE_CANARY/);
  for (const rel of [
    "docs/arch/unsafe.md",
    "docs/specs/README.md",
    "docs/harness/external-harness-boundary.md",
    "MAP.md",
  ])
    assert.ok(
      result.some(
        (item) => item.rule === "source_incomplete" && item.file === rel,
      ),
      rel,
    );
});

test("contains unsafe ignore sources while retaining raw harness leakage coverage", (t) => {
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
  write("nested/.gitignore", "!keep.md\n");
  write("nested/owned.md", "tracked parent\n");
  write(".scratch/leak.md", "tracked by mistake\n");
  initializeGit();
  trackAll();
  assert.equal(
    spawnSync("git", ["add", "-f", ".scratch/leak.md"], { cwd: tempRoot })
      .status,
    0,
  );
  const outside = fs.mkdtempSync(
    path.join(os.tmpdir(), "kiki-doc-check-outside-"),
  );
  t.after(() => fs.rmSync(outside, { recursive: true, force: true }));
  const canary = path.join(outside, "canary.gitignore");
  fs.writeFileSync(canary, "!OUTSIDE_SOURCE_CANARY\n", "utf8");
  try {
    fs.rmSync(path.join(tempRoot, ".gitignore"));
    fs.rmSync(path.join(tempRoot, "nested/.gitignore"));
    fs.symlinkSync(canary, path.join(tempRoot, ".gitignore"));
    fs.symlinkSync(canary, path.join(tempRoot, "nested/.gitignore"));
  } catch (error) {
    if (error.code === "EPERM") return t.skip("symlinks unavailable");
    throw error;
  }

  const { result, reads } = observeReads(() =>
    analyzeRepository({ root: tempRoot, includeMechanicalCoverage: true }),
  );

  const unsafeSources = [".gitignore", "nested/.gitignore"].map((rel) =>
    path.join(tempRoot, rel),
  );
  assert.ok(
    reads.every(
      ({ requested, resolved }) =>
        !unsafeSources.includes(requested) && resolved !== canary,
    ),
  );
  assert.doesNotMatch(JSON.stringify(result), /OUTSIDE_SOURCE_CANARY/);
  for (const rel of [".gitignore", "nested/.gitignore"])
    assert.ok(
      result.some(
        (item) => item.rule === "source_incomplete" && item.file === rel,
      ),
      rel,
    );
  assert.ok(result.some((item) => item.rule === "harness_tracked"));
});

test("reports dangling ignore sources as incomplete without reading them", (t) => {
  for (const rel of [
    ".gitignore",
    "nested/.gitignore",
    ".scratch/.gitignore",
  ]) {
    fs.rmSync(tempRoot, { recursive: true, force: true });
    fs.mkdirSync(tempRoot, { recursive: true });
    write("MAP.md", "# MAP\n");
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
    write("nested/.gitignore", "# nested policy\n");
    write("nested/owned.md", "tracked parent\n");
    initializeGit();
    trackAll();

    const dangling = path.join(tempRoot, rel);
    try {
      fs.rmSync(dangling, { force: true });
      fs.mkdirSync(path.dirname(dangling), { recursive: true });
      fs.symlinkSync("missing-ignore-source", dangling);
    } catch (error) {
      if (error.code === "EPERM") return t.skip("symlinks unavailable");
      throw error;
    }

    const { result, reads } = observeReads(() =>
      analyzeRepository({ root: tempRoot, includeMechanicalCoverage: true }),
    );
    const report = formatReport(result);

    assert.ok(
      result.some(
        (item) => item.rule === "source_incomplete" && item.file === rel,
      ),
      rel,
    );
    assert.ok(
      result.some((item) => item.rule === "harness_incomplete"),
      rel,
    );
    assert.ok(
      reads.every(({ requested }) => requested !== dangling),
      rel,
    );
    assert.match(
      report,
      new RegExp(
        `${rel.replace(".", "\\.").replace("/", "\\/")}:1 \\[source_incomplete\\]`,
      ),
    );
    assert.doesNotMatch(report, /No advisory findings\./, rel);
  }
});

test("accepts regular optional ignore sources", () => {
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
  write("nested/.gitignore", "# nested policy\n");
  write("nested/owned.md", "tracked parent\n");
  write(".scratch/.gitignore", "# declared-prefix policy\n");
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "source_incomplete"));
  assert.ok(!findings.some((item) => item.rule === "harness_incomplete"));
});

test("keeps absent optional ignore sources out of incomplete coverage", () => {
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
  write("nested/owned.md", "tracked parent\n");
  initializeGit();
  trackAll();

  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });

  assert.ok(!findings.some((item) => item.rule === "source_incomplete"));
  assert.ok(!findings.some((item) => item.rule === "harness_incomplete"));
  assert.ok(findings.some((item) => item.rule === "harness_ignore"));
});

test("bounds inventory detection to explicit entries and reports unsupported inventories", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/arch/overview.md", "# Overview\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- See [architecture](../arch/overview.md) for context.\n- **Roadmap doc:** [one](one.md)\n",
  );
  initializeGit();
  trackAll();
  let findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(
    !findings.some(
      (item) =>
        item.file === "docs/specs/README.md" && item.rule.startsWith("index_"),
    ),
  );
  write(
    "docs/specs/README.md",
    "# Specs\n\n- See [one](one.md) for context.\n",
  );
  findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(
    findings.some(
      (item) =>
        item.file === "docs/specs/README.md" &&
        item.rule === "index_incomplete",
    ),
  );
  assert.ok(
    !findings.some(
      (item) =>
        item.file === "docs/specs/README.md" && item.rule === "index_missing",
    ),
  );
});

test("required document paths must be regular repository sources", () => {
  write("AGENTS.md/content.md", "# Not the required file\n");
  write("contracts/README.md/content.md", "# Not the required file\n");
  write("CONTRIBUTING.md/content.md", "# Not the required file\n");
  initializeGit();
  trackAll();
  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  for (const file of ["AGENTS.md", "contracts/README.md", "CONTRIBUTING.md"])
    assert.ok(
      findings.some(
        (item) =>
          item.file === file &&
          ["structure_missing", "structure_non_deviable"].includes(item.rule),
      ),
      file,
    );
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
  const findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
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
  let findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
  assert.ok(findings.some((item) => item.rule === "harness_negation"));
  write("foo/.gitignore", "bar/*\n!unrelated/keep.md\n");
  findings = analyzeRepository({
    root: tempRoot,
    includeMechanicalCoverage: true,
  });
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
    const findings = analyzeRepository({
      root: tempRoot,
      includeMechanicalCoverage: true,
    });
    assert.ok(
      findings.some((item) => item.rule === "harness_incomplete"),
      row,
    );
  }
});

test("requires recommended directories to be contained directories", (t) => {
  const outside = fs.mkdtempSync(
    path.join(os.tmpdir(), "kiki-recommended-outside-"),
  );
  try {
    write("docs/specs", "not a directory\n");
    fs.mkdirSync(path.join(tempRoot, "docs", "internal"));
    try {
      fs.symlinkSync(outside, path.join(tempRoot, "docs", "guidelines"));
      fs.symlinkSync("internal", path.join(tempRoot, "docs", "roadmap"));
      fs.symlinkSync(
        "missing-target",
        path.join(tempRoot, "docs", "tech-debt"),
      );
    } catch (error) {
      if (error.code === "EPERM") return t.skip("symlinks unavailable");
      throw error;
    }
    const findings = analyzeRepository({
      root: tempRoot,
      includeMechanicalCoverage: true,
    });
    for (const name of ["specs", "guidelines", "tech-debt"])
      assert.ok(
        findings.some(
          (item) =>
            item.rule === "structure_should" && item.file === `docs/${name}/`,
        ),
        name,
      );
    assert.ok(
      !findings.some(
        (item) =>
          item.rule === "structure_should" && item.file === "docs/roadmap/",
      ),
    );
  } finally {
    fs.rmSync(outside, { recursive: true, force: true });
  }
});
