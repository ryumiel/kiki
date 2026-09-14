import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, test } from "node:test";
import { analyzeRequiredReading } from "./check-required-reading.mjs";

let tempRoot;

beforeEach(() => {
  tempRoot = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-read-set-"));
});

afterEach(() => {
  fs.rmSync(tempRoot, { recursive: true, force: true });
});

function write(relativePath, content) {
  const fullPath = path.join(tempRoot, relativePath);
  fs.mkdirSync(path.dirname(fullPath), { recursive: true });
  fs.writeFileSync(fullPath, content);
}

function declaration(items, budget = 20) {
  return [
    "# Agent entry",
    "",
    `Read-set budget: ${budget} words.`,
    "",
    "<!-- required-reading:start -->",
    ...items,
    "<!-- required-reading:end -->",
    "",
  ].join("\n");
}

test("follows required links, excludes navigation and conditions, and counts raw bytes", () => {
  write(
    "AGENTS.md",
    declaration([
      "- [Required](docs/required.md)",
      "- Navigation: [Map](MAP.md)",
      "- Reference: [Citation](docs/citation.md)",
      "- If editing Rust code: [Rust review](docs/rust.md)",
    ]),
  );
  write("docs/required.md", "one two\tthree\u00a0four\n");
  write("MAP.md", "not counted");
  write("docs/citation.md", "not counted");
  write("docs/rust.md", "not counted");

  const report = analyzeRequiredReading({ root: tempRoot });

  assert.equal(report.status, "PASS");
  assert.deepEqual(report.inventory, [{ path: "docs/required.md", words: 3 }]);
  assert.equal(report.totalWords, 3);
  assert.equal(report.budget, 20);
  assert.deepEqual(report.diagnostics, []);
});

test("accepts an exact budget and reports one word of excess", () => {
  write("AGENTS.md", declaration(["- [Required](required.md)"], 2));
  write("required.md", "one two");
  assert.equal(analyzeRequiredReading({ root: tempRoot }).status, "PASS");

  write("AGENTS.md", declaration(["- [Required](required.md)"], 1));
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "OVER_BUDGET");
  assert.equal(report.diagnostics.at(-1).code, "READ_SET_OVER_BUDGET");
  assert.match(report.diagnostics.at(-1).reason, /1 words over budget/);
});

test("makes invalid declarations and malformed root blocks incomplete", () => {
  write("AGENTS.md", "# Agent\n\nRead-set budget: 020 words.\n");
  let report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.deepEqual(
    report.diagnostics.map((entry) => entry.code),
    ["READ_SET_BUDGET_INVALID", "READ_SET_BLOCK_MISSING"],
  );

  write(
    "AGENTS.md",
    declaration(["- [Required](one.md)", "  - [Nested](two.md)"]),
  );
  report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.equal(report.diagnostics[0].code, "READ_SET_ITEM_INVALID");
});

test("rejects unsafe and missing required targets without reading excluded targets", () => {
  write(
    "AGENTS.md",
    declaration([
      "- [Outside](../outside.md)",
      "- [Missing](missing.md)",
      "- Navigation: [Unopened](absent.md)",
    ]),
  );
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.deepEqual(
    report.diagnostics.map((entry) => entry.code),
    ["READ_SET_TARGET_INVALID", "READ_SET_TARGET_UNREADABLE"],
  );
});

test("reports a non-file Markdown target as unreadable", () => {
  write("AGENTS.md", declaration(["- [Directory](docs/dir.md)"]));
  fs.mkdirSync(path.join(tempRoot, "docs", "dir.md"), { recursive: true });
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.equal(report.diagnostics.at(-1).code, "READ_SET_TARGET_UNREADABLE");
});

test("deduplicates aliases and terminates self and multi-file cycles", () => {
  write(
    "AGENTS.md",
    declaration([
      "- [First](docs/a.md#heading)",
      "- [Alias](docs/../docs/a.md)",
    ]),
  );
  write(
    "docs/a.md",
    [
      "<!-- required-reading:start -->",
      "- [Self](a.md)",
      "- [Other](b.md)",
      "<!-- required-reading:end -->",
      "",
    ].join("\n"),
  );
  write(
    "docs/b.md",
    [
      "<!-- required-reading:start -->",
      "- [Back](a.md)",
      "<!-- required-reading:end -->",
      "",
    ].join("\n"),
  );
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "PASS");
  assert.deepEqual(
    report.inventory.map((entry) => entry.path),
    ["docs/a.md", "docs/b.md"],
  );
  assert.ok(
    report.diagnostics.some((entry) => entry.code === "READ_SET_DUPLICATE"),
  );
  assert.ok(
    report.diagnostics.some((entry) => entry.code === "READ_SET_CYCLE"),
  );
});

test("counts AGENTS.md once when a required edge returns to the entry point", () => {
  write("AGENTS.md", declaration(["- [Required](required.md)"], 200));
  write(
    "required.md",
    [
      "<!-- required-reading:start -->",
      "- [Entry](AGENTS.md)",
      "<!-- required-reading:end -->",
      "",
    ].join("\n"),
  );
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "PASS");
  assert.deepEqual(
    report.inventory.map((entry) => entry.path),
    ["AGENTS.md", "required.md"],
  );
});

test("keeps fenced marker examples inert and diagnoses invalid UTF-8", () => {
  write(
    "AGENTS.md",
    [
      "# Agent",
      "",
      "Read-set budget: 20 words.",
      "",
      "```md",
      "<!-- required-reading:start -->",
      "- [Example](never.md)",
      "<!-- required-reading:end -->",
      "```",
      "",
      "<!-- required-reading:start -->",
      "- [Required](bad.md)",
      "<!-- required-reading:end -->",
      "",
    ].join("\n"),
  );
  write("bad.md", Buffer.from([0xc3, 0x28]));
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.equal(report.diagnostics.at(-1).code, "READ_SET_ENCODING_INVALID");
});

test("keeps inline-code marker examples inert", () => {
  write(
    "AGENTS.md",
    [
      "# Agent",
      "",
      "Read-set budget: 20 words.",
      "",
      "Use `<!-- required-reading:start -->` only as documented.",
      "",
      "<!-- required-reading:start -->",
      "- [Required](required.md)",
      "<!-- required-reading:end -->",
      "",
    ].join("\n"),
  );
  write("required.md", "one");
  assert.equal(analyzeRequiredReading({ root: tempRoot }).status, "PASS");
});

test("uses Markdown fence matching when marker-looking text occurs in code", () => {
  write(
    "AGENTS.md",
    [
      "Read-set budget: 20 words.",
      "",
      "~~~md",
      "<!-- required-reading:start -->",
      "- [Example](required.md)",
      "```",
      "<!-- required-reading:start -->",
      "- [Still example](required.md)",
      "<!-- required-reading:end -->",
      "",
    ].join("\n"),
  );
  write("required.md", "one");
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.equal(report.diagnostics.at(-1).code, "READ_SET_BLOCK_MISSING");
});

test("uses only the six declared delimiter bytes", () => {
  const delimiters = [0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20];
  for (const byte of delimiters) {
    write("AGENTS.md", declaration(["- [Required](bytes.md)"]));
    write("bytes.md", Buffer.from([0x61, byte, 0x62]));
    assert.equal(analyzeRequiredReading({ root: tempRoot }).totalWords, 2);
  }
  write("bytes.md", Buffer.from([0x61, 0xc2, 0xa0, 0x62]));
  assert.equal(analyzeRequiredReading({ root: tempRoot }).totalWords, 1);
});

test("keeps normal findings advisory while CLI argument errors exit two", () => {
  write("AGENTS.md", "# Agent\n");
  const checker = path.join(import.meta.dirname, "check-required-reading.mjs");
  const findings = spawnSync(process.execPath, [checker, "--root", tempRoot], {
    encoding: "utf8",
  });
  assert.equal(findings.status, 0, findings.stderr);
  assert.match(findings.stdout, /Status: INCOMPLETE/);

  const invalidArgs = spawnSync(process.execPath, [checker, "--bad"], {
    encoding: "utf8",
  });
  assert.equal(invalidArgs.status, 2);
  assert.match(invalidArgs.stderr, /operational failure/);
});
