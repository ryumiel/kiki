import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { afterEach, beforeEach, test } from "node:test";
import { analyzeRepository } from "./check-doc-conformance.mjs";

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

function runGit(args) {
  const result = spawnSync("git", ["-C", tempRoot, ...args], {
    encoding: "utf8",
  });
  assert.equal(result.status, 0, result.stderr);
  return result.stdout.trim();
}

function initializeGitRepository() {
  runGit(["init", "--quiet"]);
  runGit(["config", "user.email", "test@example.com"]);
  runGit(["config", "user.name", "Conformance Test"]);
}

function commit(message) {
  runGit(["add", "."]);
  runGit(["commit", "--quiet", "-m", message]);
  return runGit(["rev-parse", "HEAD"]);
}

function validAdr({ topic = "Example decision", history } = {}) {
  return [
    `# ${topic}`,
    "",
    "## Context",
    "The context.",
    "",
    "## Decision",
    "Use the selected approach.",
    "",
    "## Rationale",
    "It fits the constraints.",
    "",
    "## Rejected alternatives",
    "- Other approach — adds complexity — 2026-09-01",
    "",
    "## Consequences",
    "The implementation follows this record.",
    "",
    "## Decision history",
    history ??
      "- 2026-09-01 — created — [PR #1](https://github.com/example/kiki/pull/1)",
    "",
  ].join("\n");
}

function adrFindings(options = {}) {
  return analyzeRepository({ root: tempRoot, ...options }).filter(
    (finding) =>
      finding.rule.startsWith("decision_record") ||
      finding.rule.startsWith("temporal_"),
  );
}

test("checks direct ADR files with either filename form and ignores fenced headings", () => {
  write("docs/adr/adr-0001-example.md", validAdr());
  write("docs/adr/topic-slug.md", validAdr({ topic: "Topic slug" }));
  write("docs/adr/README.md", "# Registry\n\n## Status\n");
  write(
    "docs/adr/fenced.md",
    `${validAdr({ topic: "Fenced example" })}\n\`\`\`md\n## Status\n## Extra\n\`\`\`\n`,
  );

  assert.deepEqual(
    adrFindings().map((finding) => finding.rule),
    ["temporal_coverage"],
  );
});

test("reports ADR snapshot structure, lifecycle, and history grammar gaps", () => {
  write(
    "docs/adr/topic.md",
    [
      "# Topic",
      "",
      "Status: proposed",
      "",
      "## Context",
      "x",
      "",
      "## Decision",
      "x",
      "",
      "### Amendment 1",
      "x",
      "",
      "## Consequences",
      "x",
      "",
      "## Decision history",
      "- malformed",
      "",
    ].join("\n"),
  );

  const rules = adrFindings().map((finding) => finding.rule);
  assert.ok(rules.includes("decision_record_structure"));
  assert.ok(rules.includes("decision_record_lifecycle"));
  assert.ok(rules.includes("decision_record_history"));
  assert.ok(rules.includes("temporal_coverage"));
});

test("rejects formatted lifecycle fields and blank history summary fields", () => {
  write(
    "docs/adr/topic.md",
    validAdr({
      history:
        "- 2026-09-01 —    — meaningful reason — [commit](https://github.com/example/kiki/commit/abcdef)",
    }).replace("The context.", "**Status:** Accepted"),
  );

  const rules = adrFindings().map((finding) => finding.rule);
  assert.ok(rules.includes("decision_record_lifecycle"));
  assert.ok(rules.includes("decision_record_history"));
});

test("requires a leading topic H1 and approved history citations", () => {
  write(
    "docs/adr/topic.md",
    validAdr({
      history: "- 2026-09-01 — created — https://example.com/unrelated",
    })
      .replace("# Example decision\n\n", "")
      .replace(
        "## Decision history",
        "# Example decision\n\n## Decision history",
      ),
  );
  const rules = adrFindings().map((finding) => finding.rule);
  assert.ok(rules.includes("decision_record_structure"));
  assert.ok(rules.includes("decision_record_history"));
});

test("uses an explicit local base for append-only and summary checks", () => {
  initializeGitRepository();
  write("docs/adr/topic.md", validAdr());
  const base = commit("base ADR");

  write(
    "docs/adr/topic.md",
    validAdr({
      history:
        "- 2026-09-01 — created — [PR #1](https://github.com/example/kiki/pull/1)\n- 2026-09-02 — selected approach now includes a guard — it prevents unsafe use — [PR #2](https://github.com/example/kiki/pull/2)",
    }).replace(
      "Use the selected approach.",
      "Use the selected approach with a guard.",
    ),
  );

  assert.deepEqual(adrFindings({ baseRef: base }), []);

  write(
    "docs/adr/topic.md",
    validAdr().replace(
      "Use the selected approach.",
      "Use a different approach.",
    ),
  );
  assert.ok(
    adrFindings({ baseRef: base }).some(
      (finding) => finding.rule === "temporal_summary",
    ),
  );
});

test("treats final Related records as canonical and preserves code identifiers", () => {
  initializeGitRepository();
  const baseRecord = `${validAdr().replace("Use the selected approach.", "Use `old_api`.")}\n## Related\n[Spec](../specs/example.md)\n`;
  write("docs/adr/topic.md", baseRecord);
  const base = commit("base Related ADR");

  write("docs/adr/topic.md", baseRecord.replace("`old_api`", "`oldapi`"));
  const changed = adrFindings({ baseRef: base });
  assert.ok(changed.some((finding) => finding.rule === "temporal_summary"));

  write(
    "docs/adr/topic.md",
    baseRecord.replace("Use `old_api`.", "Use **`old_api`**."),
  );
  assert.deepEqual(adrFindings({ baseRef: base }), []);
});

test("preserves legacy history and requires exactly one newly appended migration summary", () => {
  initializeGitRepository();
  const prior =
    "- 2026-09-01 — prior migration — existing reason — [PR #1](https://github.com/example/kiki/pull/1)";
  write(
    "docs/adr/topic.md",
    [
      "# Topic",
      "",
      "## Decision",
      "Old",
      "",
      "## Decision history",
      prior,
      "",
    ].join("\n"),
  );
  const base = commit("legacy history");
  const migration =
    "- 2026-09-02 — migrated record structure — AFDS v3 requires current sections — [PR #2](https://github.com/example/kiki/pull/2)";
  write("docs/adr/topic.md", validAdr({ history: `${prior}\n${migration}` }));
  assert.ok(
    !adrFindings({ baseRef: base }).some((finding) =>
      ["temporal_history", "temporal_summary"].includes(finding.rule),
    ),
  );

  write("docs/adr/topic.md", validAdr({ history: migration }));
  assert.ok(
    adrFindings({ baseRef: base }).some(
      (finding) => finding.rule === "temporal_history",
    ),
  );
});

test("keeps history and rejected entries append-only while allowing appended alternatives", () => {
  initializeGitRepository();
  const prior =
    "- 2026-09-01 — created — [PR #1](https://github.com/example/kiki/pull/1)\n- 2026-09-02 — guard added — it protects callers — [PR #2](https://github.com/example/kiki/pull/2)";
  write("docs/adr/topic.md", validAdr({ history: prior }));
  const base = commit("canonical history");

  write(
    "docs/adr/topic.md",
    validAdr({
      history: `${prior}\n- 2026-09-03 — context clarified — reader feedback — [PR #3](https://github.com/example/kiki/pull/3)`,
    }).replace(
      "- Other approach — adds complexity — 2026-09-01",
      "- Other approach — adds complexity — 2026-09-01\n- Linked alternative — adds cost — 2026-09-03",
    ),
  );
  assert.deepEqual(adrFindings({ baseRef: base }), []);

  write(
    "docs/adr/topic.md",
    validAdr({ history: prior.split("\n").reverse().join("\n") }),
  );
  assert.ok(
    adrFindings({ baseRef: base }).some(
      (finding) => finding.rule === "temporal_history",
    ),
  );

  write(
    "docs/adr/topic.md",
    validAdr({
      history: `${prior}\n- 2026-09-03 — one — why — [PR #3](https://github.com/example/kiki/pull/3)\n- 2026-09-04 — two — why — [PR #4](https://github.com/example/kiki/pull/4)`,
    }).replace("Use the selected approach.", "Use the guarded approach."),
  );
  assert.ok(
    adrFindings({ baseRef: base }).some(
      (finding) => finding.rule === "temporal_summary",
    ),
  );

  write(
    "docs/adr/topic.md",
    validAdr({ history: prior }).replace("adds complexity", "adds cost"),
  );
  assert.ok(
    adrFindings({ baseRef: base }).some(
      (finding) => finding.rule === "temporal_rejected_alternatives",
    ),
  );
});

test("compares complete alternatives, reference links, and fenced decision content", () => {
  initializeGitRepository();
  const baseRecord = validAdr()
    .replace(
      "- Other approach — adds complexity — 2026-09-01",
      "* [Other][alternative] — adds complexity\n  with a wrapped reason — 2026-09-01\n\n[alternative]: old.md",
    )
    .replace("Use the selected approach.", "```text\nmode=strict\n```");
  write("docs/adr/topic.md", baseRecord);
  write("docs/adr/old.md", validAdr({ topic: "Old" }));
  const base = commit("base complete alternative");

  write(
    "docs/adr/topic.md",
    baseRecord
      .replace("with a wrapped reason", "with a changed reason")
      .replace("mode=strict", "mode=permissive"),
  );
  const findings = adrFindings({ baseRef: base });
  assert.ok(
    findings.some(
      (finding) => finding.rule === "temporal_rejected_alternatives",
    ),
  );
  assert.ok(findings.some((finding) => finding.rule === "temporal_summary"));

  write("docs/adr/topic.md", baseRecord.replace("old.md", "arbitrary.md"));
  const referenceRepair = adrFindings({ baseRef: base });
  assert.ok(
    referenceRepair.some(
      (finding) => finding.rule === "temporal_rejected_alternatives",
    ),
  );
});

test("keeps unavailable and legacy temporal coverage explicit while checking snapshots", () => {
  write("docs/adr/topic.md", validAdr());
  assert.ok(
    adrFindings({ baseRef: "not-a-local-ref" }).some(
      (finding) => finding.rule === "temporal_coverage",
    ),
  );

  initializeGitRepository();
  write(
    "docs/adr/topic.md",
    [
      "# Topic",
      "",
      "## Status",
      "",
      "Accepted",
      "",
      "## Decision",
      "Old",
      "",
    ].join("\n"),
  );
  const legacyBase = commit("legacy ADR");
  write(
    "docs/adr/topic.md",
    validAdr({
      history:
        "- 2026-09-02 — migrated record structure — AFDS v3 requires the current sections — [PR #2](https://github.com/example/kiki/pull/2)",
    }),
  );

  const findings = adrFindings({ baseRef: legacyBase });
  assert.ok(
    findings.some((finding) => finding.rule === "temporal_legacy_coverage"),
  );
  assert.ok(!findings.some((finding) => finding.rule === "temporal_coverage"));
});

test("rejects unevidenced alternative repairs and provenance claims", () => {
  initializeGitRepository();
  write(
    "docs/adr/topic.md",
    validAdr().replace(
      "Other approach — adds complexity — 2026-09-01",
      "[Other approach](other.md) — adds complexity — 2026-09-01",
    ),
  );
  write("docs/adr/other.md", validAdr({ topic: "Other approach" }));
  const base = commit("base alternatives");

  write(
    "docs/adr/replacement.md",
    validAdr({ topic: "Replacement" })
      .replace(
        "The context.",
        Array.from(
          { length: 40 },
          (_, index) => `Replacement context ${index} is unrelated.`,
        ).join("\n"),
      )
      .replace("Use the selected approach.", "Use replacement machinery.")
      .replace(
        "It fits the constraints.",
        "Replacement has distinct rationale.",
      )
      .replace(
        "Other approach — adds complexity",
        "Different option — differs entirely",
      )
      .replace(
        "The implementation follows this record.",
        "Replacement has separate consequences.",
      ),
  );
  write(
    "docs/adr/topic.md",
    validAdr({
      history:
        "- 2026-09-01 — created — [PR #1](https://github.com/example/kiki/pull/1)\n- 2026-09-02 — absorbed missing-record — [PR #2](https://github.com/example/kiki/pull/2)",
    }).replace(
      "Other approach — adds complexity — 2026-09-01",
      "[Other approach](replacement.md) — adds complexity — 2026-09-01",
    ),
  );

  const rules = adrFindings({ baseRef: base }).map((finding) => finding.rule);
  assert.ok(rules.includes("temporal_rejected_alternatives"));
  assert.ok(rules.includes("temporal_provenance"));
});

test("accepts locally evidenced ADR rename repairs and absorbed history", () => {
  initializeGitRepository();
  const ownHistory =
    "- 2026-09-01 — created — [PR #1](https://github.com/example/kiki/pull/1)";
  const sourceHistory = `${ownHistory}\n- 2026-09-02 — source guard added — it protects the absorbed path — [PR #2](https://github.com/example/kiki/pull/2)`;
  write(
    "docs/adr/topic.md",
    validAdr({ history: ownHistory }).replace(
      "Other approach — adds complexity — 2026-09-01",
      "[Other approach](other.md) — adds complexity — 2026-09-01",
    ),
  );
  write(
    "docs/adr/other.md",
    validAdr({ topic: "Other approach", history: sourceHistory }),
  );
  write(
    "docs/adr/absorbed.md",
    validAdr({ topic: "Absorbed decision", history: sourceHistory }),
  );
  const base = commit("base records");

  fs.renameSync(
    path.join(tempRoot, "docs/adr/other.md"),
    path.join(tempRoot, "docs/adr/renamed-other.md"),
  );
  fs.rmSync(path.join(tempRoot, "docs/adr/absorbed.md"));
  write(
    "docs/adr/topic.md",
    validAdr({
      history: `${ownHistory}\n${sourceHistory}\n- 2026-09-03 — topic decision now includes the source guard — it protects callers — [PR #3](https://github.com/example/kiki/pull/3)\n- 2026-09-03 — absorbed absorbed — [PR #3](https://github.com/example/kiki/pull/3)`,
    })
      .replace(
        "Use the selected approach.",
        "Use the selected approach with the source guard.",
      )
      .replace(
        "Other approach — adds complexity — 2026-09-01",
        "[Other approach](renamed-other.md) — adds complexity — 2026-09-01",
      ),
  );
  runGit(["add", "-A"]);

  const findings = adrFindings({ baseRef: base });
  assert.ok(
    !findings.some((finding) =>
      [
        "temporal_rejected_alternatives",
        "temporal_provenance",
        "temporal_summary",
      ].includes(finding.rule),
    ),
  );

  write(
    "docs/adr/topic.md",
    validAdr({
      history: `${ownHistory}\n${sourceHistory
        .split("\n")
        .reverse()
        .join(
          "\n",
        )}\n- 2026-09-03 — topic decision now includes the source guard — it protects callers — [PR #3](https://github.com/example/kiki/pull/3)\n- 2026-09-03 — absorbed absorbed — [PR #3](https://github.com/example/kiki/pull/3)`,
    }).replace(
      "Use the selected approach.",
      "Use the selected approach with the source guard.",
    ),
  );
  assert.ok(
    adrFindings({ baseRef: base }).some(
      (finding) => finding.rule === "temporal_provenance",
    ),
  );
});

test("compares renamed records and rejects fabricated new-record provenance", () => {
  initializeGitRepository();
  const created =
    "- 2026-09-01 — created — [PR #1](https://github.com/example/kiki/pull/1)";
  write("docs/adr/old-topic.md", validAdr({ history: created }));
  write("docs/adr/source.md", validAdr({ topic: "Source", history: created }));
  const base = commit("base renamed record");

  fs.renameSync(
    path.join(tempRoot, "docs/adr/old-topic.md"),
    path.join(tempRoot, "docs/adr/new-topic.md"),
  );
  write(
    "docs/adr/new-topic.md",
    validAdr({
      history: `${created}\n- 2026-09-02 — renamed from old-topic — [PR #2](https://github.com/example/kiki/pull/2)`,
    }),
  );
  write(
    "docs/adr/new-record.md",
    validAdr({
      topic: "New record",
      history: `${created}\n- 2026-09-02 — absorbed source — [PR #2](https://github.com/example/kiki/pull/2)`,
    }),
  );
  runGit(["add", "-A"]);

  const findings = adrFindings({ baseRef: base });
  assert.ok(
    !findings.some(
      (finding) =>
        finding.file === "docs/adr/new-topic.md" &&
        finding.rule === "temporal_coverage",
    ),
  );
  assert.ok(
    findings.some(
      (finding) =>
        finding.file === "docs/adr/new-record.md" &&
        finding.rule === "temporal_provenance",
    ),
  );
});

test("requires the registry's actual successor for deleted-link repairs", () => {
  initializeGitRepository();
  write(
    "docs/adr/topic.md",
    validAdr().replace(
      "Other approach — adds complexity — 2026-09-01",
      "[Other approach](old.md) — adds complexity — 2026-09-01",
    ),
  );
  write(
    "docs/adr/old.md",
    validAdr({ topic: "Old record" }).replace(
      "The context.",
      Array.from(
        { length: 40 },
        (_, index) => `Old record context ${index} differs.`,
      ).join("\n"),
    ),
  );
  const base = commit("base deleted link");

  fs.rmSync(path.join(tempRoot, "docs/adr/old.md"));
  write("docs/adr/replacement.md", validAdr({ topic: "Replacement" }));
  write(
    "docs/adr/topic.md",
    validAdr().replace(
      "Other approach — adds complexity — 2026-09-01",
      "[Other approach](replacement.md) — adds complexity — 2026-09-01",
    ),
  );
  write(
    "docs/adr/README.md",
    "| old | Old record | 2026-09-02 | #2 | obsolete | none |\n| unrelated | Other | 2026-09-02 | #2 | why | replacement |\n",
  );
  runGit(["add", "-A"]);
  const missingSuccessor = adrFindings({ baseRef: base });
  assert.ok(
    missingSuccessor.some(
      (finding) => finding.rule === "temporal_rejected_alternatives",
    ),
    JSON.stringify(missingSuccessor),
  );

  write(
    "docs/adr/README.md",
    "| old | Old record | 2026-09-02 | #2 | obsolete | replacement |\n",
  );
  assert.ok(
    !adrFindings({ baseRef: base }).some(
      (finding) => finding.rule === "temporal_rejected_alternatives",
    ),
  );
});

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

test("checks required headings for non-ADR docs while ADRs use record findings", () => {
  write(
    "docs/adr/adr-0001-example.md",
    ["# ADR-0001: Example", "", "## Status", "", "Accepted", ""].join("\n"),
  );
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
      "docs/adr:temporal_coverage",
      "docs/adr/adr-0001-example.md:decision_record_structure",
      "docs/adr/adr-0001-example.md:decision_record_history",
      "docs/adr/adr-0001-example.md:decision_record_lifecycle",
      "docs/tech-debt/example.md:required_heading",
    ],
  );
  assert.match(findings[0].message, /Quickstart/);
  assert.match(findings.at(-1).message, /Suggested Cleanup Direction/);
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

test("CLI distinguishes missing base usage from unavailable advisory coverage", () => {
  write("docs/adr/topic.md", validAdr());
  const script = path.join(import.meta.dirname, "check-doc-conformance.mjs");
  const missing = spawnSync(
    process.execPath,
    [script, "--root", tempRoot, "--base"],
    {
      encoding: "utf8",
    },
  );
  assert.equal(missing.status, 2);
  assert.match(missing.stderr, /Missing value for --base/);

  const unavailable = spawnSync(
    process.execPath,
    [script, "--root", tempRoot, "--base", "missing-local-ref"],
    { encoding: "utf8" },
  );
  assert.equal(unavailable.status, 0, unavailable.stderr);
  assert.match(unavailable.stdout, /temporal_coverage/);
});
