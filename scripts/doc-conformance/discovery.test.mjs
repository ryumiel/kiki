import assert from "node:assert/strict";
import fs from "node:fs";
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

test("reports possible discoverability gaps as advisory findings", () => {
  write("docs/specs/new-capability.md", "# New Capability\n");
  write("MAP.md", "# MAP\n\n- Existing docs only\n");

  const findings = analyze({ includeMapCoverage: true });

  assert.deepEqual(
    findings.map((finding) => finding.rule),
    ["map_coverage"],
  );
  assert.equal(findings[0].file, "docs/specs/new-capability.md");
  assert.match(findings[0].message, /possible discoverability gap/i);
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

  const findings = analyze({ includeMapCoverage: true });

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

  const findings = analyze({ root, includeMapCoverage: true });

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

  const findings = analyze({ root, includeMapCoverage: true });

  assert.deepEqual(
    findings.map((finding) => finding.file),
    ["docs/specs/new-capability.md"],
  );
});

const linkCases = [
  {
    name: "treats the owning directory index as discoverability coverage",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      [
        "docs/specs/README.md",
        "# Specs\n\n- [new-capability.md](new-capability.md)\n",
      ],
    ],
    expected: [],
    map: "# MAP\n\n- [docs/specs/README.md](docs/specs/README.md)\n",
  },
  {
    name: "requires a real index link rather than a bare filename mention",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "Superseded by new-capability.md; see the link below.",
          "",
          "- [legacy-new-capability.md](legacy-new-capability.md)",
          "",
        ].join("\n"),
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
    map: "# MAP\n\n- [docs/specs/README.md](docs/specs/README.md)\n",
  },
  {
    name: "does not let a bucket index MAP.md never links suppress findings",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      [
        "docs/specs/README.md",
        "# Specs\n\n- [new-capability.md](new-capability.md)\n",
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
    map: "# MAP\n",
  },
  {
    name: "does not let an orphan nested index suppress findings",
    files: [
      ["docs/specs/new-set/page.md", "# Page\n"],
      ["docs/specs/new-set/README.md", "# New Set\n\n- [page.md](page.md)\n"],
      ["docs/specs/README.md", "# Specs\n\nNothing links the new set.\n"],
    ],
    expected: ["docs/specs/new-set/page.md"],
    map: "# MAP\n\n- [docs/specs/README.md](docs/specs/README.md)\n",
  },
  {
    name: "follows links through an entry document to a nested index",
    files: [
      ["docs/specs/new-set/page.md", "# Page\n"],
      ["docs/specs/new-set/README.md", "# New Set\n\n- [page.md](page.md)\n"],
      [
        "docs/specs/new-set.md",
        "# New Set Entry\n\n- Index: [new-set/README.md](new-set/README.md)\n",
      ],
      ["docs/specs/README.md", "# Specs\n\n- [new-set.md](new-set.md)\n"],
    ],
    expected: [],
  },
  {
    name: "ignores links inside fenced code blocks when following the chain",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "```md",
          "- [new-capability.md](new-capability.md)",
          "```",
          "",
        ].join("\n"),
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "ignores links inside inline code spans when following the chain",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "Write the entry as `[new-capability.md](new-capability.md)`.",
          "",
          "- Run `make docs`, then read [other.md](other.md) for the `Other` flow.",
          "",
        ].join("\n"),
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "does not treat an image as a navigable link",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      [
        "docs/specs/README.md",
        "# Specs\n\n![rendered inline](new-capability.md)\n",
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "follows reference-style links through their definitions",
    files: [
      ["docs/specs/full.md", "# Full\n"],
      ["docs/specs/collapsed.md", "# Collapsed\n"],
      ["docs/specs/shortcut.md", "# Shortcut\n"],
      [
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
      ],
    ],
    expected: [],
    map: "# MAP\n\n- [Specs][specs]\n\n[specs]: docs/specs/\n",
  },
  {
    name: "ignores links inside tilde fences and shorter nested fences",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      [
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
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "ignores links inside HTML comments",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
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
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
    coverageOnly: true,
  },
  {
    name: "does not treat a reference-style image as a link",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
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
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "parses an inline link that breaks across lines",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "- [New",
          "  capability](",
          "  new-capability.md)",
          "",
        ].join("\n"),
      ],
    ],
    expected: [],
  },
  {
    name: "ignores links inside indented code blocks but not nested lists",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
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
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "ignores links inside code spans of any delimiter length",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "Write ``[new-capability.md](new-capability.md)`` or",
          "`` ` [new-capability.md](new-capability.md) ` `` for the entry;",
          "see [other.md](other.md).",
          "",
        ].join("\n"),
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "treats an indented fence line as code, not as an open fence",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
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
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "resolves destinations with parentheses, spaces, and encoding",
    files: [
      ["docs/specs/page(1).md", "# Page 1\n"],
      ["docs/specs/with space.md", "# With Space\n"],
      ["docs/specs/encoded name.md", "# Encoded\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "- [Page](page(1).md)",
          "- [Space](<with space.md>)",
          "- [Encoded](encoded%20name.md)",
          "",
        ].join("\n"),
      ],
    ],
    expected: [],
    coverageOnly: true,
  },
  {
    name: "ignores query strings and fragments on destinations",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      ["docs/specs/what?.md", "# Literal Question Mark\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "- [Plain view](new-capability.md?plain=1)",
          "- [Section](other.md?plain=1#top)",
          "- [Encoded](what%3F.md)",
          "",
        ].join("\n"),
      ],
    ],
    expected: [],
  },
  {
    name: "does not treat an escaped bracket as a link opener",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
        "docs/specs/README.md",
        [
          "# Specs",
          "",
          "Literal syntax: \\[new-capability.md](new-capability.md)",
          "",
          "Escaped backslash, live link: \\\\[other.md](other.md)",
          "",
        ].join("\n"),
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
  {
    name: "ignores links inside raw HTML blocks",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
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
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
    coverageOnly: true,
  },
  {
    name: "resolves a duplicated reference label to its first definition",
    files: [
      ["docs/specs/new-capability.md", "# New Capability\n"],
      ["docs/specs/other.md", "# Other\n"],
      [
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
      ],
    ],
    expected: ["docs/specs/new-capability.md"],
  },
];
for (const {
  name,
  files,
  expected,
  map = "# MAP\n\n- [docs/specs/](docs/specs/)\n",
  coverageOnly = false,
} of linkCases) {
  test(name, () => {
    for (const [file, content] of files) write(file, content);
    write("MAP.md", map);
    const findings = analyze({ includeMapCoverage: true });
    assert.deepEqual(
      findings
        .filter((item) => !coverageOnly || item.rule === "map_coverage")
        .map((item) => item.file),
      expected,
    );
  });
}

test("does not let an untracked MAP bridge hide a tracked document gap", () => {
  write("MAP.md", "# MAP\n\n[bridge](scratch/bridge.md)\n");
  write("docs/specs/page.md", "# Page\n");
  initializeGit();
  trackAll();
  write("scratch/bridge.md", "# Bridge\n\n[page](../docs/specs/page.md)\n");
  const { result, reads } = observeReads(() =>
    analyze({ includeMapCoverage: true }),
  );
  assert.deepEqual(
    result
      .filter((item) => item.rule === "map_coverage")
      .map((item) => item.file),
    ["docs/specs/page.md"],
  );
  assert.ok(
    !reads.some(
      (item) => item.requested === path.join(tempRoot, "scratch/bridge.md"),
    ),
  );
});

test("follows tracked MAP links through an internal directory symlink", (t) => {
  write("MAP.md", "# MAP\n\n[index](alias/)\n");
  write("docs/specs/README.md", "# Specs\n\n[page](page.md)\n");
  write("docs/specs/page.md", "# Page\n");
  try {
    fs.symlinkSync("docs/specs", path.join(tempRoot, "alias"), "dir");
  } catch (error) {
    if (error.code === "EPERM") return t.skip("symlinks unavailable");
    throw error;
  }
  initializeGit();
  trackAll();
  assert.deepEqual(
    analyze({ includeMapCoverage: true }).filter(
      (item) => item.rule === "map_coverage",
    ),
    [],
  );
});

test("does not read an untracked MAP root as discoverability evidence", () => {
  fs.rmSync(path.join(tempRoot, "MAP.md"));
  write("docs/specs/page.md", "# Page\n");
  initializeGit();
  trackAll();
  write("MAP.md", "# MAP\n\n[page](docs/specs/page.md)\n");
  const { result, reads } = observeReads(() =>
    analyze({ includeMapCoverage: true }),
  );
  assert.deepEqual(
    result
      .filter((item) => item.rule === "map_coverage")
      .map((item) => item.file),
    ["docs/specs/page.md"],
  );
  assert.ok(
    !reads.some((item) => item.requested === path.join(tempRoot, "MAP.md")),
  );
});
