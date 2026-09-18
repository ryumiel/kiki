#!/usr/bin/env node
import { spawnSync } from "node:child_process";
/**
 * check-doc-conformance.mjs
 *
 * Advisory semantic documentation checks. Reports likely governance drift such
 * as unresolved placeholders, missing template headings, and possible MAP.md
 * coverage gaps. Findings are intentionally non-blocking.
 *
 * Usage:
 *   node scripts/check-doc-conformance.mjs [--root <repo-root>] [--base <local-ref>] [--no-map]
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fromMarkdown } from "mdast-util-from-markdown";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const DEFAULT_ROOT = path.resolve(SCRIPT_DIR, "..");

const SKIP_DIRS = new Set([
  ".git",
  ".sisyphus",
  ".omc",
  "build",
  "build-ninja",
  "dist",
  "node_modules",
  "target",
  "third_party",
]);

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

const MAP_COVERAGE_ROOTS = [
  "docs/arch",
  "docs/harness",
  "docs/ipc",
  "docs/knowledge",
  "docs/specs",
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
    matches: (rel) =>
      isModuleDoc(rel) && isReadme(rel) && !rel.endsWith("/tests/README.md"),
    headings: [
      "Purpose",
      "Public API / entry points",
      "Dependencies",
      "Quickstart",
    ],
  },
  {
    kind: "module architecture",
    matches: (rel) => isModuleDoc(rel) && rel.endsWith("/architecture.md"),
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
    matches: (rel) => isModuleDoc(rel) && rel.endsWith("/tests/README.md"),
    headings: ["How to run", "Fixtures and env vars", "Scenario notes"],
  },
];

function isReadme(rel) {
  return rel === "README.md" || rel.endsWith("/README.md");
}

function toRepoPath(root, fullPath) {
  return path.relative(root, fullPath).replace(/\\/g, "/");
}

function isUnder(rel, roots) {
  return roots.some((root) => rel === root || rel.startsWith(`${root}/`));
}

function isModuleDoc(rel) {
  return (
    rel.startsWith("crates/") ||
    rel.startsWith("rio/") ||
    rel.startsWith("desktop/")
  );
}

function isTemplateOrGuidelineExample(rel) {
  return (
    rel.startsWith("docs/guidelines/") ||
    rel.endsWith("-template.md") ||
    rel.includes("/examples/")
  );
}

function collectMarkdownFiles(root) {
  const files = [];

  function visit(dir) {
    let entries;
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }

    for (const entry of entries) {
      const fullPath = path.join(dir, entry.name);
      const rel = toRepoPath(root, fullPath);

      if (entry.isDirectory()) {
        if (SKIP_DIRS.has(entry.name) || rel === "docs/archive") continue;
        visit(fullPath);
      } else if (entry.isFile() && entry.name.endsWith(".md")) {
        files.push(fullPath);
      }
    }
  }

  visit(root);
  return files.sort((a, b) =>
    toRepoPath(root, a).localeCompare(toRepoPath(root, b)),
  );
}

// Every node of an mdast tree, depth first.
function* walkTree(node) {
  yield node;
  for (const child of node.children ?? []) yield* walkTree(child);
}

// `content` with every code block and code span replaced by spaces. Line
// breaks are kept, so the result splits into the same lines as the original.
function blankCode(content) {
  const chars = content.split("");
  for (const node of walkTree(fromMarkdown(content))) {
    if (node.type !== "code" && node.type !== "inlineCode") continue;
    const { start, end } = node.position;
    for (let i = start.offset; i < end.offset; i++) {
      if (chars[i] !== "\n" && chars[i] !== "\r") chars[i] = " ";
    }
  }
  return chars.join("");
}

const ADR_SECTIONS = [
  "context",
  "decision",
  "rationale",
  "rejected alternatives",
  "consequences",
  "decision history",
];

function isAdr(rel) {
  return (
    rel.startsWith("docs/adr/") &&
    !rel.slice("docs/adr/".length).includes("/") &&
    rel.endsWith(".md") &&
    path.posix.basename(rel) !== "README.md"
  );
}

function nodeText(node) {
  if (typeof node.value === "string") return node.value;
  return (node.children ?? []).map(nodeText).join("");
}

function blankFencedCode(content) {
  const chars = content.split("");
  for (const node of walkTree(fromMarkdown(content))) {
    if (node.type !== "code") continue;
    const { start, end } = node.position;
    for (let i = start.offset; i < end.offset; i++) {
      if (chars[i] !== "\n" && chars[i] !== "\r") chars[i] = " ";
    }
  }
  return chars.join("");
}

function displayedText(node) {
  if (typeof node.value === "string") return node.value;
  return `${node.type === "listItem" ? "\u0001" : ""}${(node.children ?? []).map(displayedText).join("")}`;
}

function compactMarkdown(content) {
  return fromMarkdown(content)
    .children.map(displayedText)
    .join("\n")
    .replace(/\s+/g, " ")
    .trim();
}

function historyKind(line) {
  const link =
    "(?:#\\d+|https?:\\/\\/[^\\s)]+\\/(?:pull|commit)\\/[^\\s)]+|\\[[^\\]]+\\]\\(https?:\\/\\/[^)]+\\/(?:pull|commit)\\/[^)]+\\))";
  const date = "\\d{4}-\\d{2}-\\d{2}";
  if (new RegExp(`^- ${date} — created — ${link}$`).test(line)) {
    return "created";
  }
  if (
    new RegExp(
      `^- ${date} — (?:absorbed|renamed from) [a-z0-9][a-z0-9-]* — ${link}$`,
    ).test(line)
  ) {
    return "provenance";
  }
  if (
    new RegExp(`^- ${date} — \\S(?:.*\\S)? — \\S(?:.*\\S)? — ${link}$`).test(
      line,
    )
  ) {
    return "summary";
  }
  return null;
}

function parseAdr(content) {
  const tree = fromMarkdown(content);
  const headings = [];
  for (const node of tree.children) {
    if (node.type !== "heading") continue;
    headings.push({
      depth: node.depth,
      title: nodeText(node).trim(),
      normalized: normalizedHeading(nodeText(node)),
      line: node.position.start.line,
      start: node.position.start.offset,
      end: node.position.end.offset,
    });
  }
  const h2s = headings.filter((heading) => heading.depth === 2);
  const sections = new Map();
  for (let i = 0; i < h2s.length; i++) {
    const heading = h2s[i];
    sections.set(
      heading.normalized,
      content.slice(heading.end, h2s[i + 1]?.start ?? content.length),
    );
  }
  const history = sections.get("decision history") ?? "";
  const historyLines = blankFencedCode(history)
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  return { content, headings, h2s, sections, historyLines };
}

function adrFinding(file, line, rule, message, context) {
  return {
    rule,
    severity: "advisory",
    file,
    line,
    message,
    context,
  };
}

function findAdrSnapshotFindings(root, adrFiles) {
  const findings = [];
  for (const file of adrFiles) {
    const rel = toRepoPath(root, file);
    const content = fs.readFileSync(file, "utf8");
    const record = parseAdr(content);
    const h1s = record.headings.filter((heading) => heading.depth === 1);
    const actual = record.h2s.map((heading) => heading.normalized);
    const expected = [...ADR_SECTIONS];
    const relatedIndex = actual.indexOf("related");
    const expectedWithRelated =
      relatedIndex === -1 ? expected : [...expected, "related"];
    if (
      h1s.length !== 1 ||
      !h1s[0]?.title ||
      h1s[0]?.start >= record.h2s[0]?.start ||
      actual.length !== expectedWithRelated.length ||
      actual.some((heading, index) => heading !== expectedWithRelated[index])
    ) {
      findings.push(
        adrFinding(
          rel,
          1,
          "decision_record_structure",
          "decision record must have one topic H1 and the six ordered H2 sections; Related is optional and last",
          "Compare against docs/guidelines/decision-record-template.md before changing content.",
        ),
      );
    }

    const prohibitedHeading = record.headings.find((heading) =>
      /^(status|amendment)\b/.test(heading.normalized),
    );
    const lifecycleField = blankCode(content)
      .split(/\r?\n/)
      .findIndex((line) =>
        /^\s*(?:\*{1,2}|_{1,2})?\s*(?:status|lifecycle status)\s*(?:\*{1,2}|_{1,2})?\s*:/i.test(
          line,
        ),
      );
    if (prohibitedHeading || lifecycleField !== -1) {
      findings.push(
        adrFinding(
          rel,
          prohibitedHeading?.line ?? lifecycleField + 1,
          "decision_record_lifecycle",
          "decision record must not use a lifecycle status field or amendment heading",
          "The current body is the record; record changes belong in Decision history.",
        ),
      );
    }

    if (
      record.historyLines.length === 0 ||
      record.historyLines.some((line) => historyKind(line) === null)
    ) {
      findings.push(
        adrFinding(
          rel,
          record.h2s.find(
            (heading) => heading.normalized === "decision history",
          )?.line ?? 1,
          "decision_record_history",
          "Decision history must be non-empty and use dated summary, created, or provenance entries with a PR or commit reference",
          "Syntax checks do not establish that the cited evidence or date is historically true.",
        ),
      );
    }
  }
  return findings;
}

function git(root, args) {
  return spawnSync("git", ["-C", root, ...args], { encoding: "utf8" });
}

function resolveBase(root, baseRef) {
  if (typeof baseRef !== "string" || !baseRef.trim()) return null;
  const result = git(root, ["rev-parse", "--verify", `${baseRef}^{commit}`]);
  return result.status === 0 ? result.stdout.trim() : null;
}

function readBaseFile(root, commit, rel) {
  const result = git(root, ["show", `${commit}:${rel}`]);
  return result.status === 0 ? result.stdout : null;
}

function isCanonical(record) {
  const headings = record.h2s.map((heading) => heading.normalized);
  return (
    record.headings.filter((heading) => heading.depth === 1).length === 1 &&
    (headings.join("\u0000") === ADR_SECTIONS.join("\u0000") ||
      headings.join("\u0000") === [...ADR_SECTIONS, "related"].join("\u0000"))
  );
}

function sectionText(record, section) {
  return compactMarkdown(record.sections.get(section) ?? "");
}

function markdownDestinations(content, definitionContent = content) {
  const tree = fromMarkdown(content);
  const definitionTree = fromMarkdown(definitionContent);
  const definitions = new Map();
  for (const node of walkTree(definitionTree)) {
    if (node.type === "definition" && !definitions.has(node.identifier)) {
      definitions.set(node.identifier, node.url);
    }
  }
  const destinations = [];
  for (const node of walkTree(tree)) {
    if (node.type === "link") destinations.push(node.url);
    if (node.type === "linkReference") {
      const destination = definitions.get(node.identifier);
      if (destination) destinations.push(destination);
    }
  }
  for (const match of content.matchAll(/!?\[[^\]]+\]\[([^\]]+)\]/g)) {
    const destination = definitions.get(match[1].trim().toLowerCase());
    if (destination && !destinations.includes(destination)) {
      destinations.push(destination);
    }
  }
  return destinations;
}

function rejectedEntries(record) {
  const content = record.sections.get("rejected alternatives") ?? "";
  const entries = [];
  for (const node of fromMarkdown(content).children) {
    if (node.type !== "list") continue;
    for (const item of node.children) {
      entries.push(
        content.slice(item.position.start.offset, item.position.end.offset),
      );
    }
  }
  return entries;
}

function resolveAdrDestination(rel, destination) {
  if (/^[a-z][a-z0-9+.-]*:/i.test(destination)) return null;
  const plain = destination.split(/[?#]/)[0];
  if (!plain) return null;
  const resolved = path.posix.normalize(
    path.posix.join(path.posix.dirname(rel), plain),
  );
  return resolved.startsWith("docs/adr/") ? resolved : null;
}

function registryNamesSuccessor(registry, oldSlug, newSlug) {
  return registry.split(/\r?\n/).some((line) => {
    if (!line.includes(oldSlug) || /successor\s*[:|]\s*none\b/i.test(line)) {
      return false;
    }
    if (line.includes("|")) {
      const cells = line
        .split("|")
        .map((cell) => compactMarkdown(cell).replace(/[[\]]/g, ""))
        .filter(Boolean);
      return (
        cells[0] === oldSlug &&
        cells.at(-1) === newSlug &&
        cells.at(-1) !== "none"
      );
    }
    return new RegExp(
      `\\b${oldSlug.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b.*\\b(?:successor|→|->)\\s*${newSlug.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`,
      "i",
    ).test(line);
  });
}

function hasRejectedRepairEvidence(root, base, rel, previous, current) {
  const oldEntries = rejectedEntries(previous);
  const newEntries = rejectedEntries(current);
  if (newEntries.length < oldEntries.length) return false;
  const diff = git(root, [
    "diff",
    "--name-status",
    "-M",
    base,
    "--",
    "docs/adr",
  ]);
  if (diff.status !== 0) return false;
  const changes = diff.stdout.split(/\r?\n/).map((line) => line.split("\t"));
  return oldEntries.every((oldEntry, index) => {
    const newEntry = newEntries[index];
    if (compactMarkdown(oldEntry) !== compactMarkdown(newEntry)) return false;
    const oldDestinations = markdownDestinations(oldEntry, previous.content);
    const newDestinations = markdownDestinations(newEntry, current.content);
    if (oldDestinations.join("\u0000") === newDestinations.join("\u0000")) {
      return true;
    }
    if (oldDestinations.length !== newDestinations.length) return false;
    return oldDestinations.every((oldDestination, destinationIndex) => {
      if (oldDestination === newDestinations[destinationIndex]) return true;
      const oldTarget = resolveAdrDestination(rel, oldDestination);
      const newTarget = resolveAdrDestination(
        rel,
        newDestinations[destinationIndex],
      );
      if (
        !oldTarget ||
        !newTarget ||
        !fs.existsSync(path.join(root, newTarget))
      ) {
        return false;
      }
      if (
        changes.some(
          (parts) =>
            parts[0].startsWith("R") &&
            parts[1] === oldTarget &&
            parts[2] === newTarget,
        )
      ) {
        return true;
      }
      if (!changes.some((parts) => parts[0] === "D" && parts[1] === oldTarget))
        return false;
      const registry = fs.existsSync(path.join(root, "docs/adr/README.md"))
        ? fs.readFileSync(path.join(root, "docs/adr/README.md"), "utf8")
        : "";
      return registryNamesSuccessor(
        registry,
        path.posix.basename(oldTarget, ".md"),
        path.posix.basename(newTarget, ".md"),
      );
    });
  });
}

function findHistorySequence(entries, expected, start) {
  for (let index = start; index <= entries.length - expected.length; index++) {
    if (expected.every((entry, offset) => entries[index + offset] === entry)) {
      return index;
    }
  }
  return -1;
}

function validateProvenance(root, base, rel, current, previous, basePaths) {
  const added = current.historyLines.slice(previous.historyLines.length);
  const copiedSummaryIndexes = new Set();
  const changes = git(root, [
    "diff",
    "--name-status",
    "-M",
    base,
    "--",
    "docs/adr",
  ])
    .stdout.split(/\r?\n/)
    .map((entry) => entry.split("\t"));
  const copiedRanges = [];
  for (const line of added) {
    const claim = line.match(/— absorbed ([a-z0-9][a-z0-9-]*) —/);
    if (!claim) continue;
    const sources = basePaths.filter(
      (candidate) => path.posix.basename(candidate, ".md") === claim[1],
    );
    if (sources.length !== 1) continue;
    const sourceContent = readBaseFile(root, base, sources[0]);
    if (sourceContent === null) continue;
    const copied = parseAdr(sourceContent).historyLines;
    const copiedAt = findHistorySequence(
      current.historyLines,
      copied,
      previous.historyLines.length,
    );
    if (copiedAt !== -1)
      copiedRanges.push([copiedAt, copiedAt + copied.length]);
  }
  for (let addedIndex = 0; addedIndex < added.length; addedIndex++) {
    const absoluteIndex = previous.historyLines.length + addedIndex;
    if (
      copiedRanges.some(
        ([start, end]) => absoluteIndex >= start && absoluteIndex < end,
      )
    ) {
      continue;
    }
    const line = added[addedIndex];
    if (historyKind(line) !== "provenance") continue;
    const match = line.match(
      /— (absorbed|renamed from) ([a-z0-9][a-z0-9-]*) —/,
    );
    if (!match) return { problem: "provenance entry is malformed" };
    const [, kind, slug] = match;
    const sources = basePaths.filter(
      (candidate) => path.posix.basename(candidate, ".md") === slug,
    );
    if (sources.length !== 1) {
      return {
        problem: `provenance entry names no unique base record: ${slug}`,
      };
    }
    const [source] = sources;
    if (kind === "renamed from") {
      if (
        !changes.some(
          (parts) =>
            parts[0].startsWith("R") && parts[1] === source && parts[2] === rel,
        )
      ) {
        return {
          problem: `renamed provenance lacks local rename evidence for ${slug}`,
        };
      }
      continue;
    }
    if (!changes.some((parts) => parts[0] === "D" && parts[1] === source)) {
      return {
        problem: `absorbed provenance lacks local deletion evidence for ${slug}`,
      };
    }
    const sourceContent = readBaseFile(root, base, source);
    if (sourceContent === null) {
      return {
        problem: `absorbed provenance cannot read source history for ${slug}`,
      };
    }
    const copied = parseAdr(sourceContent).historyLines;
    const copiedAt = findHistorySequence(
      current.historyLines,
      copied,
      previous.historyLines.length,
    );
    if (copiedAt === -1) {
      return {
        problem: `absorbed provenance does not preserve copied history order for ${slug}`,
      };
    }
    for (let index = 0; index < copied.length; index++) {
      if (historyKind(copied[index]) === "summary") {
        copiedSummaryIndexes.add(copiedAt + index);
      }
    }
  }
  return { copiedSummaryIndexes };
}

function findTemporalFindings(root, adrFiles, baseRef) {
  if (adrFiles.length === 0) return [];
  const findings = [];
  if (baseRef === undefined) {
    return [
      adrFinding(
        "docs/adr",
        1,
        "temporal_coverage",
        "temporal decision-record comparison was not run; supply --base <local-ref> to compare history",
        "Snapshot checks ran against the current filesystem only.",
      ),
    ];
  }
  const base = resolveBase(root, baseRef);
  if (!base) {
    return [
      adrFinding(
        "docs/adr",
        1,
        "temporal_coverage",
        "temporal decision-record comparison is unavailable because the supplied local base could not be resolved",
        "Snapshot checks ran; no remote fetch or implicit base was attempted.",
      ),
    ];
  }
  const baseTree = git(root, [
    "ls-tree",
    "-r",
    "--name-only",
    base,
    "--",
    "docs/adr",
  ]);
  if (baseTree.status !== 0) {
    return [
      adrFinding(
        "docs/adr",
        1,
        "temporal_coverage",
        "temporal decision-record comparison is unavailable because the baseline inventory could not be read",
        "Snapshot checks ran; no baseline records were treated as new.",
      ),
    ];
  }
  const basePaths = baseTree.stdout.split(/\r?\n/).filter(isAdr);
  const changes = git(root, [
    "diff",
    "--name-status",
    "-M",
    base,
    "--",
    "docs/adr",
  ])
    .stdout.split(/\r?\n/)
    .map((entry) => entry.split("\t"));

  for (const file of adrFiles) {
    const rel = toRepoPath(root, file);
    const current = parseAdr(fs.readFileSync(file, "utf8"));
    let baseRel = rel;
    let baseContent = readBaseFile(root, base, baseRel);
    if (baseContent === null && !basePaths.includes(rel)) {
      const rename = changes.find(
        (parts) => parts[0].startsWith("R") && parts[2] === rel,
      );
      if (rename) {
        baseRel = rename[1];
        baseContent = readBaseFile(root, base, baseRel);
      }
    }
    if (baseContent === null) {
      if (basePaths.includes(baseRel)) {
        findings.push(
          adrFinding(
            rel,
            1,
            "temporal_coverage",
            "temporal decision-record comparison is unavailable because the baseline record could not be read",
            "Snapshot checks ran; the unavailable baseline was not treated as a new record.",
          ),
        );
      } else {
        const provenance = validateProvenance(
          root,
          base,
          rel,
          current,
          { historyLines: [] },
          basePaths,
        );
        if (provenance.problem) {
          findings.push(
            adrFinding(
              rel,
              1,
              "temporal_provenance",
              provenance.problem,
              "Provenance-shaped history lines require matching local base evidence.",
            ),
          );
        }
      }
      continue;
    }
    const previous = parseAdr(baseContent);
    if (!isCanonical(previous)) {
      findings.push(
        adrFinding(
          rel,
          1,
          "temporal_legacy_coverage",
          "base record predates canonical rejected alternatives; history migration is checked, but alternative preservation needs human review",
          "This comparison does not label unavailable legacy alternatives append-only.",
        ),
      );
      const preservedHistory = previous.historyLines.every(
        (line, index) => current.historyLines[index] === line,
      );
      if (!preservedHistory) {
        findings.push(
          adrFinding(
            rel,
            1,
            "temporal_history",
            "available legacy Decision history entries must remain ordered and append-only",
            "Legacy alternatives remain explicitly unavailable for automated comparison.",
          ),
        );
      }
      const summaries = current.historyLines
        .slice(previous.historyLines.length)
        .filter((line) => historyKind(line) === "summary");
      if (summaries.length !== 1) {
        findings.push(
          adrFinding(
            rel,
            1,
            "temporal_summary",
            "a legacy record migration requires exactly one ordinary Decision history summary",
            "Created and provenance entries do not count as the migration summary.",
          ),
        );
      }
      const provenance = validateProvenance(
        root,
        base,
        rel,
        current,
        previous,
        basePaths,
      );
      if (provenance.problem) {
        findings.push(
          adrFinding(
            rel,
            1,
            "temporal_provenance",
            provenance.problem,
            "Provenance-shaped history lines require matching local base evidence.",
          ),
        );
      }
      continue;
    }

    const preservedHistory = previous.historyLines.every(
      (line, index) => current.historyLines[index] === line,
    );
    if (!preservedHistory) {
      findings.push(
        adrFinding(
          rel,
          1,
          "temporal_history",
          "canonical Decision history entries must remain ordered and append-only",
          "Copied absorbed history requires separate provenance evidence.",
        ),
      );
    }
    const previousRejected = rejectedEntries(previous);
    const currentRejected = rejectedEntries(current);
    if (
      currentRejected.length < previousRejected.length ||
      previousRejected.some(
        (entry, index) =>
          compactMarkdown(entry) !== compactMarkdown(currentRejected[index]),
      ) ||
      !hasRejectedRepairEvidence(root, base, rel, previous, current)
    ) {
      findings.push(
        adrFinding(
          rel,
          1,
          "temporal_rejected_alternatives",
          "canonical Rejected alternatives entries must remain ordered and append-only",
          "A link-destination repair needs local rename or deletion evidence for review.",
        ),
      );
    }
    const provenance = validateProvenance(
      root,
      base,
      rel,
      current,
      previous,
      basePaths,
    );
    if (provenance.problem) {
      findings.push(
        adrFinding(
          rel,
          1,
          "temporal_provenance",
          provenance.problem,
          "Provenance-shaped history lines require matching local base evidence.",
        ),
      );
    }
    const protectedChanged = [
      "decision",
      "rationale",
      "rejected alternatives",
    ].some(
      (section) =>
        sectionText(previous, section) !== sectionText(current, section),
    );
    if (protectedChanged) {
      const appended = current.historyLines.slice(previous.historyLines.length);
      const summaries = appended.filter(
        (line, index) =>
          historyKind(line) === "summary" &&
          !provenance.copiedSummaryIndexes?.has(
            previous.historyLines.length + index,
          ),
      );
      if (summaries.length !== 1) {
        findings.push(
          adrFinding(
            rel,
            1,
            "temporal_summary",
            "a Decision, Rationale, or Rejected alternatives change requires exactly one new ordinary Decision history summary",
            "Created and provenance entries are exempt from the summary count.",
          ),
        );
      }
    }
  }
  return findings;
}

function normalizedHeading(heading) {
  return heading.replace(/#+$/, "").trim().toLowerCase().replace(/\s+/g, " ");
}

function extractHeadings(content) {
  const headings = new Set();
  for (const line of content.split(/\r?\n/)) {
    const match = line.match(/^#{2,6}\s+(.+?)\s*$/);
    if (match) headings.add(normalizedHeading(match[1]));
  }
  return headings;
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

function findPlaceholderFindings(root, files) {
  const findings = [];

  for (const file of files) {
    const rel = toRepoPath(root, file);
    if (!isUnder(rel, PLACEHOLDER_DOC_ROOTS) && !isModuleDoc(rel)) continue;
    if (isTemplateOrGuidelineExample(rel)) continue;

    const content = fs.readFileSync(file, "utf8");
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

function findRequiredHeadingFindings(root, files) {
  const findings = [];

  for (const file of files) {
    const rel = toRepoPath(root, file);
    const rule = REQUIRED_HEADING_SETS.find((candidate) =>
      candidate.matches(rel),
    );
    if (!rule) continue;

    const content = fs.readFileSync(file, "utf8");
    const present = extractHeadings(content);
    const missing = rule.headings.filter(
      (heading) => !present.has(normalizedHeading(heading)),
    );

    if (missing.length === 0) continue;

    findings.push({
      rule: "required_heading",
      severity: "advisory",
      file: rel,
      line: 1,
      message: `${rule.kind} is missing required heading(s): ${missing.join(", ")}`,
      context:
        "Compare against docs/guidelines/*-template.md before changing content.",
    });
  }

  return findings;
}

// Physical path of `absolute` when it exists and lies below `realRoot`, so
// neither a Windows-style `..\` traversal nor a symlink escapes containment.
function containedRealPath(realRoot, absolute) {
  let real;
  try {
    real = fs.realpathSync(absolute);
  } catch {
    return null;
  }

  const relative = path.relative(realRoot, real);
  if (
    relative === ".." ||
    relative.startsWith(`..${path.sep}`) ||
    path.isAbsolute(relative)
  ) {
    return null;
  }
  return real;
}

// Repo-relative path a link destination in directory `dir` reaches, or null
// when it points at nothing inside the repository. A link to a directory
// reaches that directory's README.md, as a browser does.
function resolveLinkTarget(realRoot, dir, rawDestination) {
  // Drop the query and fragment first; a percent-encoded `?` or `#` in a
  // filename survives because decoding happens afterwards.
  let destination = rawDestination.split(/[?#]/)[0];
  if (!destination || /^[a-z][a-z0-9+.-]*:/i.test(destination)) return null;
  try {
    destination = decodeURIComponent(destination);
  } catch {
    // Not percent-encoded; use the destination as written.
  }

  let real = containedRealPath(
    realRoot,
    path.resolve(realRoot, dir, destination),
  );
  if (real === null) return null;

  if (fs.statSync(real).isDirectory()) {
    real = containedRealPath(realRoot, path.join(real, "README.md"));
    if (real === null || !fs.statSync(real).isFile()) return null;
  }
  return toRepoPath(realRoot, real);
}

// Repo-relative targets of the navigable links in `rel`, read from its mdast
// tree: inline links, and reference-style links resolved through the
// document's definitions, where the first definition of a label wins. Code,
// raw HTML, and images are distinct node types and so contribute nothing.
function readLinkTargets(realRoot, rel) {
  const tree = fromMarkdown(fs.readFileSync(path.join(realRoot, rel), "utf8"));
  const dir = path.posix.dirname(rel);

  const definitions = new Map();
  for (const node of walkTree(tree)) {
    if (node.type === "definition" && !definitions.has(node.identifier)) {
      definitions.set(node.identifier, node.url);
    }
  }

  const targets = new Set();
  for (const node of walkTree(tree)) {
    let destination = null;
    if (node.type === "link") destination = node.url;
    if (node.type === "linkReference") {
      destination = definitions.get(node.identifier) ?? null;
    }
    if (destination === null) continue;

    const target = resolveLinkTarget(realRoot, dir, destination);
    if (target) targets.add(target);
  }
  return targets;
}

// AFDS 5.2: MAP.md links a bucket's index and names at most ten entries per
// bucket, so most durable docs are discoverable only through a chain of links
// that starts at MAP.md. Follow that chain through every Markdown file it
// reaches; an index or entry document that nothing links contributes nothing.
function collectReachableFromMap(root, mapRel) {
  const realRoot = fs.realpathSync(root);
  const reachable = new Set([mapRel]);
  const queue = [mapRel];

  while (queue.length > 0) {
    const current = queue.shift();
    for (const target of readLinkTargets(realRoot, current)) {
      if (reachable.has(target)) continue;
      reachable.add(target);
      if (target.endsWith(".md")) queue.push(target);
    }
  }

  return reachable;
}

function findMapCoverageFindings(root, files) {
  const mapRel = "MAP.md";
  if (!fs.existsSync(path.join(root, mapRel))) return [];

  const reachable = collectReachableFromMap(root, mapRel);
  const findings = [];

  for (const file of files) {
    const rel = toRepoPath(root, file);
    if (!isUnder(rel, MAP_COVERAGE_ROOTS)) continue;
    if (isReadme(rel) || isTemplateOrGuidelineExample(rel)) continue;
    if (reachable.has(rel)) continue;

    findings.push({
      rule: "map_coverage",
      severity: "advisory",
      file: rel,
      line: 1,
      message:
        "possible discoverability gap; no chain of Markdown links from MAP.md reaches this durable doc",
      context:
        "Review intent before adding a link; MAP.md caps entries per bucket, so the owning bucket index or its entry document is usually the right place.",
    });
  }

  return findings;
}

export function analyzeRepository({
  root = DEFAULT_ROOT,
  includeMapCoverage = false,
  baseRef,
} = {}) {
  const repoRoot = path.resolve(root);
  const files = collectMarkdownFiles(repoRoot);
  const adrFiles = files.filter((file) => isAdr(toRepoPath(repoRoot, file)));
  const findings = [
    ...findPlaceholderFindings(repoRoot, files),
    ...findRequiredHeadingFindings(repoRoot, files),
    ...findAdrSnapshotFindings(repoRoot, adrFiles),
    ...findTemporalFindings(repoRoot, adrFiles, baseRef),
  ];

  if (includeMapCoverage) {
    findings.push(...findMapCoverageFindings(repoRoot, files));
  }

  return findings.sort((a, b) => {
    const fileOrder = a.file.localeCompare(b.file);
    if (fileOrder !== 0) return fileOrder;
    return a.line - b.line;
  });
}

export function formatReport(findings) {
  const lines = [
    "Advisory documentation conformance report",
    "These checks are informational only and do not enforce CI or hook policy.",
    "",
  ];

  if (findings.length === 0) {
    lines.push("No advisory findings.");
    return `${lines.join("\n")}\n`;
  }

  lines.push(`Advisory findings: ${findings.length}`);
  for (const finding of findings) {
    lines.push(
      `- ${finding.file}:${finding.line} [${finding.rule}] ${finding.message}`,
    );
    if (finding.context) {
      lines.push(`  context: ${finding.context}`);
    }
  }
  lines.push("");
  lines.push(
    "Interpretation: review each finding for intent before editing docs; false positives are expected while this command is advisory.",
  );
  return `${lines.join("\n")}\n`;
}

function parseArgs(argv) {
  const options = { root: DEFAULT_ROOT, includeMapCoverage: true };

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--root") {
      const root = argv[++i];
      if (!root || root.startsWith("--"))
        throw new Error("Missing value for --root");
      options.root = root;
    } else if (arg === "--base") {
      const base = argv[++i];
      if (!base || base.startsWith("--"))
        throw new Error("Missing value for --base");
      options.baseRef = base;
    } else if (arg === "--no-map") {
      options.includeMapCoverage = false;
    } else if (arg === "--help" || arg === "-h") {
      options.help = true;
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return options;
}

function printHelp() {
  console.log(
    [
      "Usage: node scripts/check-doc-conformance.mjs [--root <repo-root>] [--base <local-ref>] [--no-map]",
      "",
      "Runs advisory semantic documentation checks.",
      "Findings are reported with exit code 0 unless argument parsing fails.",
    ].join("\n"),
  );
}

function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(2);
  }

  if (options.help) {
    printHelp();
    process.exit(0);
  }

  const findings = analyzeRepository(options);
  process.stdout.write(formatReport(findings));
  process.exit(0);
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  main();
}
