import path from "node:path";
import {
  markdownText,
  markdownTree,
  walkMarkdownTree,
} from "../doc-markdown-utils.mjs";
import {
  finding,
  isContainedDirectory,
  readRepositorySource,
  sourceEligibility,
  sourceIncomplete,
  toRepoPath,
} from "./repository.mjs";

const PLACEHOLDER_DOC_ROOTS = [
  "docs/adr",
  "docs/arch",
  "docs/harness",
  "docs/ipc",
  "docs/knowledge",
  "docs/roadmap",
  "docs/specs",
  "docs/tech-debt",
];

const REQUIRED_HEADING_SETS = [
  {
    kind: "roadmap item",
    matches: (rel) =>
      rel.startsWith("docs/roadmap/") && rel.endsWith(".md") && !isReadme(rel),
    headings: [
      "Goal",
      "Why This Is A Roadmap Item",
      "Current Status",
      "Pilot-Visible Outcomes",
      "Technical Enablers",
      "Key Risks / Unknowns",
      "Dependencies",
      "Exit Criteria",
      "Non-Goals",
      "Closeout Rule",
    ],
  },
  {
    kind: "tech-debt item",
    matches: (rel) =>
      rel.startsWith("docs/tech-debt/") &&
      rel.endsWith(".md") &&
      !isReadme(rel),
    headings: [
      "Affected Modules",
      "Impact",
      "Why It Exists",
      "Suggested Cleanup Direction",
      "Cleanup Trigger",
      "Priority",
      "Related Docs",
    ],
  },
  {
    kind: "module README",
    matches: (rel) => moduleEntry(rel) === "README.md",
    aliases: {
      "Public API / entry points": [
        "Public API And Entry Points",
        "Public API",
        "Main Entry Points",
        "Public Entry Point",
      ],
      Quickstart: ["Quick Start"],
    },
    headings: [
      "Purpose",
      "Public API / entry points",
      "Dependencies",
      "Quickstart",
    ],
  },
  {
    kind: "module architecture",
    matches: (rel) => moduleEntry(rel) === "architecture.md",
    aliases: {
      Ownership: ["Ownership Boundary"],
      "Key decisions": ["Key Design Decisions"],
      "Failure modes & observability": ["Failure Modes And Observability"],
    },
    headings: [
      "Ownership",
      "Data flow",
      "Key decisions",
      "Non-obvious constraints",
      "Failure modes & observability",
    ],
  },
  {
    kind: "module test README",
    matches: (rel) => moduleEntry(rel) === "tests/README.md",
    aliases: {
      "Scenario notes": ["Coverage Highlights", "What Is Covered"],
    },
    headings: ["How to run", "Fixtures and env vars", "Scenario notes"],
  },
];

export function isReadme(rel) {
  return rel === "README.md" || rel.endsWith("/README.md");
}

export function isUnder(rel, roots) {
  return roots.some((root) => rel === root || rel.startsWith(`${root}/`));
}

// AFDS §5.13 focuses on major module entry documents. Nested guides still
// participate in the independent placeholder and discovery checks.
function moduleEntry(rel) {
  return /^(?:crates\/[^/]+|desktop)\/(?:src\/)?(README\.md|architecture\.md|tests\/README\.md)$/.exec(
    rel,
  )?.[1];
}

function isModuleDoc(rel) {
  return rel.startsWith("crates/") || rel.startsWith("desktop/");
}

export function isTemplateOrGuidelineExample(rel) {
  return (
    rel.startsWith("docs/guidelines/") ||
    rel.endsWith("-template.md") ||
    rel.includes("/examples/")
  );
}

function blankCode(content) {
  const chars = content.split("");
  for (const node of walkMarkdownTree(markdownTree(content))) {
    if (node.type !== "code" && node.type !== "inlineCode") continue;
    const { start, end } = node.position;
    for (let i = start.offset; i < end.offset; i++) {
      if (chars[i] !== "\n" && chars[i] !== "\r") chars[i] = " ";
    }
  }
  return chars.join("");
}

function normalizedHeading(heading) {
  return heading.trim().toLowerCase().replace(/\s+/g, " ");
}

function extractHeadings(content) {
  return new Set(
    markdownTree(content)
      .children.filter((node) => node.type === "heading" && node.depth >= 2)
      .map((node) => normalizedHeading(markdownText(node))),
  );
}

function hasAnglePlaceholder(line) {
  const placeholderPattern = /<([^>\n]+)>/g;
  let match = placeholderPattern.exec(line);

  while (match !== null) {
    const previous = line[match.index - 1] ?? "";
    if (!/[A-Za-z0-9_]/.test(previous)) {
      const text = match[1].trim();
      if (!/^[A-Z0-9_|.-]+$/.test(text) && text.length >= 4) {
        return true;
      }
    }
    match = placeholderPattern.exec(line);
  }

  return false;
}

export function findPlaceholderFindings(root, files) {
  const findings = [];

  for (const file of files) {
    const rel = toRepoPath(root, file);
    if (!isUnder(rel, PLACEHOLDER_DOC_ROOTS) && !isModuleDoc(rel)) continue;
    if (isTemplateOrGuidelineExample(rel)) continue;

    const source = readRepositorySource(root, rel);
    if (!("content" in source)) {
      findings.push(sourceIncomplete(rel, source.reason));
      continue;
    }
    const { content } = source;
    const lines = content.split(/\r?\n/);
    const proseLines = blankCode(content).split(/\r?\n/);

    for (let i = 0; i < lines.length; i++) {
      const context = lines[i].trim();
      const searchable = proseLines[i].trim();
      const markerMatch = searchable.match(/\b(TODO|TBD|FIXME)\b:?/i);
      const angleMatch = hasAnglePlaceholder(searchable);

      if (!markerMatch && !angleMatch) continue;

      findings.push({
        rule: "placeholder",
        severity: "advisory",
        file: rel,
        line: i + 1,
        message: "possible unresolved template placeholder or task marker",
        context,
      });
    }
  }

  return findings;
}

export function findRequiredHeadingFindings(root, files) {
  const findings = [];

  for (const file of files) {
    const rel = toRepoPath(root, file);
    const rule = REQUIRED_HEADING_SETS.find((candidate) =>
      candidate.matches(rel),
    );
    if (!rule) continue;

    const source = readRepositorySource(root, rel);
    if (!("content" in source)) {
      findings.push(sourceIncomplete(rel, source.reason));
      continue;
    }
    const { content } = source;
    const present = extractHeadings(content);
    const missing = rule.headings.filter(
      (heading) =>
        ![heading, ...(rule.aliases?.[heading] ?? [])].some((name) =>
          present.has(normalizedHeading(name)),
        ),
    );

    if (missing.length === 0) continue;

    findings.push({
      rule: "required_heading",
      severity: "advisory",
      file: rel,
      line: 1,
      message: `${rule.kind} is missing required heading(s): ${missing.join(", ")}`,
      context: rule.aliases
        ? "Check section coverage against AFDS §5.13. An unmatched title alone does not establish missing content."
        : "Compare against docs/guidelines/*-template.md before changing content.",
    });
  }

  return findings;
}

function acceptedDeviation(content, pathName) {
  const isPlainPathToken = (text) =>
    text.split(/\s+/).some((token) => {
      const unwrapped = token
        .replace(/^[([{"']+/, "")
        .replace(/[)\]}"',;:!?]+$/, "");
      return unwrapped === pathName;
    });
  const ownEntryContent = (entry) => {
    const fragments = [];
    let hasExactInlineCode = false;
    const append = (node) => {
      if (node.type === "list") return;
      if (node.type === "inlineCode" && node.value === pathName)
        hasExactInlineCode = true;
      if (node.type === "text") {
        fragments.push(node.value);
        return;
      }
      if (
        ["inlineCode", "code", "html", "image", "imageReference"].includes(
          node.type,
        )
      ) {
        fragments.push("\uFFFC");
        return;
      }
      if (node.type === "break") {
        fragments.push("\n");
        return;
      }
      for (const child of node.children ?? []) append(child);
      if (node.type === "paragraph") fragments.push("\n");
    };
    append(entry);
    return { plainText: fragments.join(""), hasExactInlineCode };
  };
  let acceptedDeviationDepth = null;
  for (const node of markdownTree(content).children ?? []) {
    if (node.type === "heading") {
      const heading = [...walkMarkdownTree(node)]
        .filter((child) => child.type === "text" || child.type === "inlineCode")
        .map((child) => child.value)
        .join("")
        .trim()
        .toLowerCase();
      if (
        acceptedDeviationDepth !== null &&
        node.depth <= acceptedDeviationDepth
      )
        acceptedDeviationDepth = null;
      if (node.depth === 2 && heading === "accepted deviations")
        acceptedDeviationDepth = node.depth;
      continue;
    }
    if (acceptedDeviationDepth === null) continue;
    const entries =
      node.type === "list"
        ? [...walkMarkdownTree(node)].filter(
            (child) => child.type === "listItem",
          )
        : node.type === "paragraph"
          ? [node]
          : [];
    if (
      entries.some((entry) => {
        const { plainText, hasExactInlineCode } = ownEntryContent(entry);
        const hasPlainPathToken = isPlainPathToken(plainText);
        return (
          (hasExactInlineCode || hasPlainPathToken) &&
          /\b(?:because|reason|absent|not needed|not applicable)\b/i.test(
            plainText,
          ) &&
          /\b(?:revisit|when|trigger)\b/i.test(plainText)
        );
      })
    )
      return true;
  }
  return false;
}

export function findStructureFindings(root, files) {
  const findings = [];
  let mapContent = "";
  const mapSource = readRepositorySource(root, "MAP.md");
  if ("content" in mapSource) mapContent = mapSource.content;
  else if (mapSource.reason !== "source is missing from the working tree")
    findings.push(sourceIncomplete("MAP.md", mapSource.reason));
  const required = [
    "AGENTS.md",
    "MAP.md",
    "docs/arch/",
    "docs/ipc/",
    "contracts/",
    "contracts/README.md",
  ];
  const should = [
    "docs/specs/",
    "docs/guidelines/",
    "docs/roadmap/",
    "docs/tech-debt/",
    "WORKFLOW.md",
  ];
  const nonDeviable = ["docs/adr/", "docs/harness/", "CONTRIBUTING.md"];
  for (const requiredPath of required) {
    if (
      requiredPath.endsWith("/")
        ? isContainedDirectory(root, requiredPath)
        : Boolean(sourceEligibility(root, requiredPath).file)
    )
      continue;
    findings.push(
      finding(
        "structure_missing",
        requiredPath,
        1,
        "required documentation structure path is absent",
        "Create the required path; must paths cannot be accepted deviations.",
      ),
    );
  }
  for (const shouldPath of should) {
    if (
      (shouldPath.endsWith("/")
        ? isContainedDirectory(root, shouldPath)
        : Boolean(sourceEligibility(root, shouldPath).file)) ||
      acceptedDeviation(mapContent, shouldPath)
    )
      continue;
    findings.push(
      finding(
        "structure_should",
        shouldPath,
        1,
        "recommended documentation structure path is absent without an accepted deviation",
        "Declare a reason and revisit trigger under MAP.md Accepted deviations.",
      ),
    );
  }
  for (const requiredPath of nonDeviable) {
    if (
      requiredPath.endsWith("/")
        ? isContainedDirectory(root, requiredPath)
        : Boolean(sourceEligibility(root, requiredPath).file)
    )
      continue;
    findings.push(
      finding(
        "structure_non_deviable",
        requiredPath,
        1,
        "AFDS-required should path is absent",
        "Restore this path; it cannot be listed as an accepted deviation.",
      ),
    );
  }
  for (const file of files) {
    const rel = toRepoPath(root, file);
    if (path.posix.basename(rel) === "MAP.md" && rel !== "MAP.md")
      findings.push(
        finding(
          "structure_map",
          rel,
          1,
          "MAP.md is only permitted at the repository root",
          "Move its navigational content to the owning bucket README.",
        ),
      );
    if (rel.startsWith("docs/guidelines/")) {
      const source = readRepositorySource(root, rel);
      if (!("content" in source)) {
        findings.push(sourceIncomplete(rel, source.reason));
        continue;
      }
      const { content } = source;
      for (const line of liveGuidelineStatusLines(content)) {
        findings.push(
          finding(
            "structure_lifecycle",
            rel,
            line,
            "guideline lifecycle status line is not a template placeholder",
            "Remove lifecycle status metadata; retain change history in Git and pull requests.",
          ),
        );
      }
    }
    if (
      ["final.md", "new-plan.md", "notes-v2.md", "misc.md", "temp.md"].includes(
        path.posix.basename(rel),
      )
    )
      findings.push(
        finding(
          "structure_filename",
          rel,
          1,
          "filename is in the AFDS §8.1 avoid list",
          "Use a stable descriptive filename and keep history in Git.",
        ),
      );
  }
  return findings;
}

function* liveGuidelineStatusLines(content) {
  for (const paragraph of walkMarkdownTree(markdownTree(content))) {
    if (paragraph.type !== "paragraph") continue;
    for (const [index, label] of paragraph.children.entries()) {
      if (
        label.type !== "strong" ||
        content
          .slice(label.position.start.offset, label.position.end.offset)
          .toLowerCase() !== "**status:**"
      )
        continue;
      const line = label.position.start.line;
      // Soft wraps remain in the paragraph; only an AST hard break starts
      // another rendered line. Container markers are outside the paragraph.
      const preceding = paragraph.children.slice(0, index);
      const boundary = preceding.findLastIndex((node) => node.type === "break");
      if (
        preceding
          .slice(boundary + 1)
          .some((node) => node.type !== "text" || node.value.trim())
      )
        continue;

      const values = [];
      for (const node of paragraph.children.slice(index + 1)) {
        if (node.type === "break") break;
        if (node.type === "text") {
          const value = node.value.trim();
          if (value) values.push({ type: node.type, value });
        } else {
          values.push(node);
        }
      }
      if (
        values.length === 1 &&
        values[0].type === "html" &&
        values[0].value.toLowerCase() === "<status>"
      )
        continue;
      yield line;
    }
  }
}
