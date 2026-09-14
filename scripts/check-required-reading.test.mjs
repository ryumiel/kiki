import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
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

test("enforces the actual 20,000-word boundary", () => {
  write("AGENTS.md", declaration(["- [Required](required.md)"], 20000));
  write("required.md", Array.from({ length: 20000 }, () => "word").join(" "));
  assert.equal(analyzeRequiredReading({ root: tempRoot }).status, "PASS");

  write("required.md", Array.from({ length: 20001 }, () => "word").join(" "));
  assert.equal(
    analyzeRequiredReading({ root: tempRoot }).status,
    "OVER_BUDGET",
  );
});

test("rejects missing, duplicate, zero, negative, and over-limit budgets", () => {
  const cases = [
    "# Agent\n",
    "Read-set budget: 1 words.\n\nRead-set budget: 2 words.\n",
    "Read-set budget: 0 words.\n",
    "Read-set budget: -1 words.\n",
    "Read-set budget: 20001 words.\n",
  ];
  for (const budget of cases) {
    write(
      "AGENTS.md",
      `${budget}\n<!-- required-reading:start -->\n- [Required](required.md)\n<!-- required-reading:end -->\n`,
    );
    write("required.md", "one");
    const report = analyzeRequiredReading({ root: tempRoot });
    assert.equal(report.status, "INCOMPLETE");
    assert.ok(
      report.diagnostics.some(
        (entry) => entry.code === "READ_SET_BUDGET_INVALID",
      ),
    );
  }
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

test("rejects a multi-line list item that contains unsupported content", () => {
  write(
    "AGENTS.md",
    declaration(["- [Required](required.md)\n  unsupported continuation"]),
  );
  write("required.md", "one");
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.equal(report.diagnostics.at(-1).code, "READ_SET_ITEM_INVALID");
});

test("requires one parsed inline link and a nonblank conditional trigger", () => {
  const invalidItems = [
    "- [Plain text](has space.md)",
    "- If    : [Conditional](required.md)",
  ];
  for (const item of invalidItems) {
    write("AGENTS.md", declaration([item]));
    write("required.md", "one");
    const report = analyzeRequiredReading({ root: tempRoot });
    assert.equal(report.status, "INCOMPLETE");
    assert.equal(report.diagnostics.at(-1).code, "READ_SET_ITEM_INVALID");
  }

  write("AGENTS.md", declaration(["- [Encoded](has%20space.md)"]));
  write("has space.md", "one");
  assert.equal(analyzeRequiredReading({ root: tempRoot }).status, "PASS");
});

test("diagnoses empty, unbalanced, multiple, and transitive malformed blocks", () => {
  const malformedRoots = [
    "Read-set budget: 20 words.\n\n<!-- required-reading:start -->\n<!-- required-reading:end -->\n",
    "Read-set budget: 20 words.\n\n<!-- required-reading:start -->\n- [Required](required.md)\n",
    "Read-set budget: 20 words.\n\n<!-- required-reading:start -->\n- [Required](required.md)\n<!-- required-reading:end -->\n<!-- required-reading:start -->\n- [Again](required.md)\n<!-- required-reading:end -->\n",
  ];
  for (const content of malformedRoots) {
    write("AGENTS.md", content);
    write("required.md", "one");
    const report = analyzeRequiredReading({ root: tempRoot });
    assert.equal(report.status, "INCOMPLETE");
    assert.ok(
      report.diagnostics.some(
        (entry) => entry.code === "READ_SET_BLOCK_MALFORMED",
      ),
    );
  }

  write("AGENTS.md", declaration(["- [Required](required.md)"]));
  write(
    "required.md",
    "<!-- required-reading:start -->\n- [Broken](other.md)\n",
  );
  const transitive = analyzeRequiredReading({ root: tempRoot });
  assert.equal(transitive.status, "INCOMPLETE");
  assert.ok(
    transitive.diagnostics.some(
      (entry) => entry.code === "READ_SET_BLOCK_MALFORMED",
    ),
  );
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

test("allows in-root aliases but rejects escaped, query, scheme, and absolute targets", () => {
  write("docs/required.md", "one");
  fs.symlinkSync("required.md", path.join(tempRoot, "docs", "alias.md"));
  write("AGENTS.md", declaration(["- [Alias](docs/alias.md)"]));
  assert.equal(analyzeRequiredReading({ root: tempRoot }).status, "PASS");

  const invalidTargets = [
    "docs/%ZZ.md",
    "docs/required.md?section=one",
    "https://example.com/required.md",
    "/tmp/required.md",
    "../outside.md",
    "docs\\required.md",
    encodeURIComponent(path.join(tempRoot, "docs", "required.md")),
  ];
  for (const target of invalidTargets) {
    write("AGENTS.md", declaration([`- [Invalid](${target})`]));
    const report = analyzeRequiredReading({ root: tempRoot });
    assert.equal(report.status, "INCOMPLETE");
    assert.equal(report.diagnostics.at(-1).code, "READ_SET_TARGET_INVALID");
  }
});

test("rejects an out-of-root symlink without opening it", () => {
  fs.symlinkSync("/etc/hosts", path.join(tempRoot, "outside.md"));
  write("AGENTS.md", declaration(["- [Outside](outside.md)"]));
  const report = analyzeRequiredReading({ root: tempRoot });
  assert.equal(report.status, "INCOMPLETE");
  assert.equal(report.diagnostics.at(-1).code, "READ_SET_TARGET_INVALID");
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

test("matches the pinned C-locale wc reference for raw bytes", () => {
  write("AGENTS.md", declaration(["- [Required](bytes.md)"]));
  write(
    "bytes.md",
    Buffer.from([0x61, 0x09, 0x62, 0xc2, 0xa0, 0x63, 0x20, 0x64]),
  );
  const expected = Number(
    execFileSync("wc", ["-w", path.join(tempRoot, "bytes.md")], {
      encoding: "utf8",
      env: { ...process.env, LC_ALL: "C", POSIXLY_CORRECT: "1" },
    })
      .trim()
      .split(/\s+/, 1)[0],
  );
  assert.equal(analyzeRequiredReading({ root: tempRoot }).totalWords, expected);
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

  const defaultRoot = path.resolve(import.meta.dirname, "..");
  const duplicateRoot = spawnSync(
    process.execPath,
    [checker, "--root", defaultRoot, "--root", tempRoot],
    { encoding: "utf8" },
  );
  assert.equal(duplicateRoot.status, 2);
  assert.match(duplicateRoot.stderr, /may appear once/);

  for (const args of [["--root"], ["--root", ""]]) {
    const missingRoot = spawnSync(process.execPath, [checker, ...args], {
      encoding: "utf8",
    });
    assert.equal(missingRoot.status, 2);
    assert.match(missingRoot.stderr, /requires one non-empty value/);
  }
});

test("validates excluded destination syntax without opening excluded files", () => {
  write("required.md", "one");
  for (const prefix of ["Navigation", "Reference", "If editing code"]) {
    for (const target of [
      "https://example.com/MAP.md",
      "../outside.md",
      "docs/%ZZ.md",
      "/outside/MAP.md",
      "MAP.txt",
      "MAP.md?view=all",
    ]) {
      write(
        "AGENTS.md",
        declaration([
          "- [Required](required.md)",
          `- ${prefix}: [Excluded](${target})`,
        ]),
      );
      const report = analyzeRequiredReading({ root: tempRoot });
      assert.equal(report.status, "INCOMPLETE", `${prefix}: ${target}`);
      assert.ok(
        report.diagnostics.some(
          (item) => item.code === "READ_SET_TARGET_INVALID",
        ),
      );
      assert.equal(report.totalWords, 1);
    }
    write(
      "AGENTS.md",
      declaration([
        "- [Required](required.md)",
        `- ${prefix}: [Missing but excluded](missing.md)`,
      ]),
    );
    const report = analyzeRequiredReading({ root: tempRoot });
    assert.equal(report.status, "PASS");
    assert.equal(report.totalWords, 1);
    assert.deepEqual(report.diagnostics, []);
  }
});
