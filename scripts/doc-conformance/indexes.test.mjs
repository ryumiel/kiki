import assert from "node:assert/strict";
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

test("reports index entries that are missing, duplicate, or unresolved", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- [one.md](one.md)\n- [one again](one.md)\n- [gone](gone.md)\n",
  );

  initializeGit();
  trackAll();
  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

  assert.ok(
    findings.some(
      (item) =>
        item.rule === "index_duplicate" && item.message.endsWith(" 2 times"),
    ),
  );
  assert.ok(!findings.some((item) => item.rule === "index_missing"));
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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });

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

  const findings = analyze({ includeMechanicalCoverage: true });
  assert.ok(!findings.some((item) => item.rule === "index_unresolved"));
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

  const findings = analyze({ includeMechanicalCoverage: true });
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

const tableCases = [
  {
    name: "counts canonical table rows without leading pipes and stops at later prose",
    pages: ["one.md", "two.md"],
    content: [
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
    expected: [],
  },
  {
    name: "uses GFM continuation rows until a blank line or block interrupts the table",
    pages: ["one.md", "two.md"],
    content: [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "[one](one.md)",
      "| [two](two.md) | listed after an omitted Notes cell |",
      "Unseparated text [gone](gone.md) remains a GFM table cell.",
      "",
    ].join("\n"),
    expected: ["index_unresolved"],
  },
  {
    name: "continues canonical tables across empty Document cells",
    pages: ["one.md", "two.md"],
    content: [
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
    expected: ["index_unresolved"],
  },
  {
    name: "continues canonical tables across ordinary Document cells without links",
    pages: ["one.md", "two.md"],
    content: [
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
    expected: ["index_unresolved"],
  },
  {
    name: "recognizes shortcut references in canonical cells before later members",
    pages: ["one.md", "two.md"],
    content: [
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
    expected: [],
  },
  {
    name: "stops canonical table membership at a heading with table punctuation",
    pages: ["one.md"],
    content: [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | listed once |",
      "## Additional | [two](two.md)",
      "More [gone](gone.md) | prose",
      "",
    ].join("\n"),
    expected: [],
  },
  {
    name: "keeps escaped-pipe canonical table rows and later rows in membership",
    pages: ["one.md", "two.md"],
    content: [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) | a \\| b |",
      "| [two](two.md) | listed after an escaped pipe |",
      "",
    ].join("\n"),
    expected: [],
  },
  {
    name: "keeps omitted canonical table cells bounded before quoted prose",
    pages: ["one.md", "two.md"],
    content: [
      "# Specs",
      "",
      "| Document | Notes |",
      "| --- | --- |",
      "| [one](one.md) |",
      "| [two](two.md) | listed once |",
      "> See [gone](gone.md) | quoted prose",
      "",
    ].join("\n"),
    expected: [],
  },
];
for (const { name, pages, content, expected } of tableCases) {
  test(name, () => {
    for (const page of pages) write(`docs/specs/${page}`, "# Page\n");
    write("docs/specs/README.md", content);
    initializeGit();
    trackAll();
    const findings = analyze({ includeMechanicalCoverage: true }).filter(
      (item) => item.rule.startsWith("index_"),
    );
    assert.deepEqual(
      findings.map((item) => item.rule),
      expected,
    );
    if (expected.includes("index_unresolved"))
      assert.match(findings[0].message, /gone\.md/);
  });
}

test("bounds inventory detection to explicit entries and reports unsupported inventories", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/arch/overview.md", "# Overview\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- See [architecture](../arch/overview.md) for context.\n- **Roadmap doc:** [one](one.md)\n",
  );
  initializeGit();
  trackAll();
  let findings = analyze({ includeMechanicalCoverage: true });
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
  findings = analyze({ includeMechanicalCoverage: true });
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
  const findings = analyze({ includeMechanicalCoverage: true });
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
  const findings = analyze({ includeMechanicalCoverage: true });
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

for (const [name, entry, member] of [
  ["strong", "**[one](one.md)**", true],
  ["emphasis", "*[one](one.md)*", true],
  ["nested", "***[one](one.md)***", true],
  ["reference", "**[one][one]**", true],
  ["roadmap", "**Roadmap doc:** *[one](one.md)*", true],
  ["explanatory", "**Read [one](one.md)**", false],
  ["multiple", "**[one](one.md) [again](one.md)**", false],
  ["code", "`[one](one.md)`", false],
]) {
  test(`bounds ${name} formatted index list membership`, () => {
    write("docs/specs/one.md", "# One\n");
    write("docs/specs/README.md", `# Specs\n\n- ${entry}\n\n[one]: one.md\n`);
    initializeGit();
    trackAll();
    const findings = analyze({ includeMechanicalCoverage: true }).filter(
      (item) => item.rule.startsWith("index_"),
    );
    assert.deepEqual(
      findings.map((item) => item.rule),
      member ? [] : ["index_incomplete"],
    );
  });
}

test("excludes images from inventory while retaining an outer navigable link", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- ![one](one.md)\n- ![reference][one]\n- [![badge](badge.png)](one.md)\n\n[one]: one.md\n",
  );
  initializeGit();
  trackAll();
  assert.deepEqual(
    analyze({ includeMechanicalCoverage: true }).filter((item) =>
      item.rule.startsWith("index_"),
    ),
    [],
  );
});

test("uses only root headings to delimit related index sections", () => {
  write("docs/specs/one.md", "# One\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n## Related\n\n> ## Documents\n\n- [unlisted](gone.md)\n\nDocuments\n---------\n\n> ## Related\n\n- Example\n\n  ## References\n\n- [one](one.md)\n",
  );
  initializeGit();
  trackAll();
  assert.deepEqual(
    analyze({ includeMechanicalCoverage: true }).filter((item) =>
      item.rule.startsWith("index_"),
    ),
    [],
  );
});

for (const [name, inventory] of [
  ["quoted list", "> - [one](one.md)"],
  ["nested list", "- Group\n  - [one](one.md)"],
  ["quoted table", "> | Document |\n> | --- |\n> | [one](one.md) |"],
  ["nested table", "- Group\n\n  | Document |\n  | --- |\n  | [one](one.md) |"],
]) {
  test(`leaves ${name} inventory to manual review`, () => {
    write("docs/specs/one.md", "# One\n");
    write("docs/specs/README.md", `# Specs\n\n${inventory}\n`);
    initializeGit();
    trackAll();
    assert.deepEqual(
      analyze({ includeMechanicalCoverage: true })
        .filter((item) => item.rule.startsWith("index_"))
        .map((item) => item.rule),
      ["index_incomplete"],
    );
  });
}

test("does not credit an untracked alias as an immediate tracked inventory member", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/README.md", "# Specs\n\n- [Alias](alias.md)\n");
  initializeGit();
  trackAll();
  fs.symlinkSync("one.md", path.join(tempRoot, "docs/specs/alias.md"));
  const findings = analyze({ includeMechanicalCoverage: true }).filter((item) =>
    item.rule.startsWith("index_"),
  );
  assert.deepEqual(findings.map((item) => item.rule).sort(), [
    "index_missing",
    "index_non_member",
  ]);
});

test("normalizes percent escapes and dot segments for inventory membership", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/two.md", "# Two\n");
  write(
    "docs/specs/README.md",
    "# Specs\n\n- [One](./%6fne.md#section)\n- [Two](../specs/two.md?view=1)\n",
  );
  initializeGit();
  trackAll();
  assert.deepEqual(
    analyze({ includeMechanicalCoverage: true }).filter((item) =>
      item.rule.startsWith("index_"),
    ),
    [],
  );
});

test("reports unavailable Git inventory input without comparing discovered Markdown", () => {
  write("docs/specs/one.md", "# One\n");
  write("docs/specs/README.md", "# Specs\n\n- [Gone](gone.md)\n");
  assert.deepEqual(
    analyze({ includeMechanicalCoverage: true })
      .filter((item) => item.rule.startsWith("index_"))
      .map((item) => item.rule),
    ["index_incomplete"],
  );
});
