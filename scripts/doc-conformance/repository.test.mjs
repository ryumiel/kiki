import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { formatReport } from "../check-doc-conformance.mjs";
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
    analyze({ includeMapCoverage: true }),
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
    analyze({ includeMechanicalCoverage: true, includeMapCoverage: false }),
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
    analyze({ includeMapCoverage: true, includeMechanicalCoverage: true }),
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
    analyze({ includeMechanicalCoverage: true }),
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
      analyze({ includeMechanicalCoverage: true }),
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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

  assert.ok(!findings.some((item) => item.rule === "source_incomplete"));
  assert.ok(!findings.some((item) => item.rule === "harness_incomplete"));
  assert.ok(findings.some((item) => item.rule === "harness_ignore"));
});
