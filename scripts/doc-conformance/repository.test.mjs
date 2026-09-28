import assert from "node:assert/strict";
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
