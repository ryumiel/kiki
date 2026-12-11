import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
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

  const findings = analyze();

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

  const findings = analyze();

  assert.equal(findings.length, 0);
});

test("requires must paths and accepts a declared should-path deviation", () => {
  const findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(findings.some((finding) => finding.rule === "structure_missing"));

  write(
    "MAP.md",
    "# MAP\n\n## Accepted deviations\n\n- `docs/specs/`: absent for fixture; revisit when product work starts.\n",
  );
  write("AGENTS.md", "# Agent\n");
  write("docs/arch/README.md", "# Architecture\n");
  write("docs/ipc/README.md", "# IPC\n");
  write("docs/harness/external-harness-boundary.md", "# Harness\n");
  write("docs/adr/README.md", "# ADR\n");
  write("contracts/README.md", "# Contracts\n");
  write("CONTRIBUTING.md", "# Contributing\n");

  const accepted = analyze({ includeMechanicalCoverage: true });
  assert.ok(!accepted.some((finding) => finding.file === "docs/specs/"));
});

test("requires both deviation reason and trigger while must paths remain non-deviable", () => {
  write(
    "MAP.md",
    "# MAP\n\n## Accepted deviations\n\n- `docs/specs/`: absent because no specs exist.\n",
  );
  const withoutTrigger = analyze({ includeMechanicalCoverage: true });
  assert.ok(
    withoutTrigger.some(
      (item) => item.rule === "structure_should" && item.file === "docs/specs/",
    ),
  );

  write(
    "MAP.md",
    "# MAP\n\n## Accepted deviations\n\n- `docs/specs/`: absent because no specs exist; revisit when product work starts.\n",
  );
  const withBoth = analyze({ includeMechanicalCoverage: true });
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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

    const ordinaryFindings = analyze({ includeMechanicalCoverage: true });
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
      analyze({ includeMechanicalCoverage: true }),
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
    const regularFileFindings = analyze({ includeMechanicalCoverage: true });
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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });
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
    ["- **Status:** Active", true],
    ["> **Status:** Active", true],
    ["> - **Status:** Active", true],
    ["- **Status:** <status>", false],
    ["> **Status:** <status>", false],
    ["- Some prose **Status:** Active", false],
    ["> Some prose **Status:** Active", false],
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
  const actual = analyze({ includeMechanicalCoverage: true })
    .filter((item) => item.rule === "structure_lifecycle")
    .map((item) => [item.file, item.line]);
  const expected = cases.flatMap(([, live], index) =>
    live ? [[`docs/guidelines/case-${index}.md`, 3]] : [],
  );
  expected.push(["docs/guidelines/adjacent.md", 3]);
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

  const findings = analyze({ includeMapCoverage: true });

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

test("required document paths must be regular repository sources", () => {
  write("AGENTS.md/content.md", "# Not the required file\n");
  write("contracts/README.md/content.md", "# Not the required file\n");
  write("CONTRIBUTING.md/content.md", "# Not the required file\n");
  initializeGit();
  trackAll();
  const findings = analyze({ includeMechanicalCoverage: true });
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
    const findings = analyze({ includeMechanicalCoverage: true });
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

test("checks rendered required headings rather than Markdown-looking code", () => {
  write(
    "crates/example/README.md",
    [
      "# Module",
      "",
      "Purpose",
      "-------",
      "",
      "## **Public API / entry points**",
      "",
      "~~~md",
      "## Dependencies",
      "~~~",
      "",
      "    ## Quickstart",
      "",
    ].join("\n"),
  );
  const headings = analyze().filter((item) => item.rule === "required_heading");
  assert.equal(headings.length, 1);
  assert.equal(
    headings[0].message,
    "module README is missing required heading(s): Dependencies, Quickstart",
  );
});

for (const [name, markers, accepted] of [
  ["destination-only", "[details](https://example.com/because/revisit)", false],
  ["code-only", "`because revisit`", false],
  ["split marker", "rea`irrelevant`son; revisit later", false],
  [
    "HTML-attribute-only",
    '<span title="because revisit">details</span>',
    false,
  ],
  ["image-alt-only", "![because revisit](diagram.png)", false],
  [
    "visible formatted",
    "**absent** because there is no product; *revisit* when needed",
    true,
  ],
  [
    "visible link labels",
    "[because](https://example.com) no product; [revisit](https://example.com) when needed",
    true,
  ],
]) {
  test(`uses prose rather than ${name} metadata for deviation rationale`, () => {
    write(
      "MAP.md",
      `# MAP\n\n## Accepted deviations\n\n- \`docs/specs/\`: ${markers}.\n`,
    );
    const finding = analyze({ includeMechanicalCoverage: true }).some(
      (item) => item.rule === "structure_should" && item.file === "docs/specs/",
    );
    assert.equal(finding, !accepted);
  });
}

test("does not count quoted or list-contained examples as required sections", () => {
  write(
    "crates/example/README.md",
    [
      "# Module",
      "",
      "> ## Purpose",
      "",
      "- Example",
      "",
      "  ## Public API / entry points",
      "",
      "## Dependencies",
      "",
      "## Quickstart",
      "",
    ].join("\n"),
  );
  const headings = analyze().filter((item) => item.rule === "required_heading");
  assert.equal(headings.length, 1);
  assert.equal(
    headings[0].message,
    "module README is missing required heading(s): Purpose, Public API / entry points",
  );
});

for (const [name, entries, accepted] of [
  [
    "parent cannot borrow child markers",
    "- `docs/specs/`\n  - absent because no product; revisit later",
    false,
  ],
  [
    "child cannot borrow parent markers",
    "- absent because no product; revisit later\n  - `docs/specs/`",
    false,
  ],
  [
    "siblings cannot combine path and markers",
    "- Group\n  - `docs/specs/`\n  - absent because no product; revisit later",
    false,
  ],
  [
    "complete child stands alone",
    "- Group\n  - `docs/specs/`: absent because no product; revisit later",
    true,
  ],
  [
    "complete parent stands alone",
    "- `docs/specs/`: absent because no product; revisit later\n  - Additional context",
    true,
  ],
]) {
  test(`keeps deviation entry evidence local: ${name}`, () => {
    write("MAP.md", `# MAP\n\n## Accepted deviations\n\n${entries}\n`);
    assert.equal(
      analyze({ includeMechanicalCoverage: true }).some(
        (item) =>
          item.rule === "structure_should" && item.file === "docs/specs/",
      ),
      !accepted,
    );
  });
}

test("recognizes Status after Markdown hard breaks without accepting inline prose", () => {
  for (const [name, content] of [
    ["spaces", "Introduction  \n**Status:** Active"],
    ["backslash", "Introduction\\\n**Status:** Active"],
    ["prose", "Introduction  \nSome prose **Status:** Active"],
    ["soft", "Introduction\n**Status:** Active"],
    ["soft-list", "- Introduction\n  **Status:** Active"],
    ["soft-quote", "> Introduction\n> **Status:** Active"],
    ["placeholder", "Introduction\\\n**Status:** <status>"],
  ])
    write(`docs/guidelines/${name}.md`, `${content}\n`);
  const findings = analyze({ includeMechanicalCoverage: true }).filter(
    (item) => item.rule === "structure_lifecycle",
  );
  assert.deepEqual(
    findings.map((item) => [item.file, item.line]),
    [
      ["docs/guidelines/backslash.md", 2],
      ["docs/guidelines/spaces.md", 2],
    ],
  );
});

test("accepts equivalent module headings at each entry layout", () => {
  const roots = [
    "crates/example",
    "crates/example/src",
    "desktop",
    "desktop/src",
  ];
  const paths = roots.flatMap((root) =>
    ["README.md", "architecture.md", "tests/README.md"].map(
      (file) => `${root}/${file}`,
    ),
  );
  for (const file of paths) write(file, "# Incomplete\n");
  const unmatched = () =>
    analyze().filter((item) => item.rule === "required_heading");
  assert.deepEqual(
    unmatched()
      .map((item) => item.file)
      .sort(),
    paths.sort(),
  );

  for (const root of roots) {
    write(
      `${root}/README.md`,
      "# Example\n\n## Purpose\n## **Public API And Entry Points**\n## Dependencies\n## Quick Start\n",
    );
    write(
      `${root}/architecture.md`,
      "# Design\n\n## Ownership Boundary\n## Data flow\n## Key Design Decisions\n## Non-obvious constraints\n## Failure Modes And Observability\n",
    );
    write(
      `${root}/tests/README.md`,
      "# Tests\n\n## How to run\n## Fixtures and env vars\n## Coverage Highlights\n",
    );
  }
  assert.deepEqual(unmatched(), []);
});

test("keeps unmatched sections advisory and rejects near matches and prose", () => {
  write(
    "desktop/README.md",
    "# Desktop\n\n## Purpose\n## Main Entry Points\n## Quick Start Guide\n\nDependencies\n",
  );
  write(
    "crates/example/src/tests/README.md",
    "# Tests\n\n## How to run\n## What is covered\n",
  );
  write(
    "crates/example/architecture.md",
    "# Design\n\n## Ownership Boundary\n## Data flow\n## Key Design Decisions\n## Non-obvious constraints\n> ## Failure Modes And Observability\n",
  );
  const findings = analyze().filter((item) => item.rule === "required_heading");
  assert.ok(findings.every((item) => item.severity === "advisory"));
  assert.deepEqual(findings.map((item) => item.message).sort(), [
    "module README is missing required heading(s): Dependencies, Quickstart",
    "module architecture is missing required heading(s): Failure modes & observability",
    "module test README is missing required heading(s): Fixtures and env vars",
  ]);
});

test("specialized guides keep placeholder checks without module heading advice", () => {
  write(
    "crates/example/src/detail/architecture.md",
    "# Detail\n\n<fill me in>\n",
  );
  write("desktop/src/detail/tests/README.md", "# Device scenarios\n");
  write("crates/example/src/detail/README.md", "# Detail\n");
  assert.deepEqual(
    analyze().map((item) => [item.file, item.rule]),
    [["crates/example/src/detail/architecture.md", "placeholder"]],
  );
});
