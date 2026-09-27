#!/usr/bin/env node
/**
 * check-doc-conformance.mjs
 *
 * Advisory semantic documentation checks. Reports likely governance drift such
 * as unresolved placeholders, missing template headings, and possible MAP.md
 * coverage gaps. Findings are intentionally non-blocking.
 *
 * Usage:
 *   node scripts/check-doc-conformance.mjs [--root <repo-root>] [--no-map]
 */
import childProcess from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  markdownLinkNodes,
  markdownTree,
  walkMarkdownTree,
} from "./doc-markdown-utils.mjs";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const DEFAULT_ROOT = path.resolve(SCRIPT_DIR, "..");

const SKIP_DIRS = new Set([
  ".kiki-dev",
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

function sourceEligibility(root, rel) {
  const file = path.resolve(root, rel);
  const relative = path.relative(root, file);
  if (
    relative === ".." ||
    relative.startsWith(`..${path.sep}`) ||
    path.isAbsolute(relative)
  )
    return { reason: "source path is outside the repository" };
  let metadata;
  try {
    metadata = fs.lstatSync(file);
  } catch (error) {
    return {
      reason:
        error.code === "ENOENT"
          ? "source is missing from the working tree"
          : "source metadata is unreadable",
    };
  }
  if (metadata.isSymbolicLink()) return { reason: "source is a symbolic link" };
  if (!metadata.isFile()) return { reason: "source is not a regular file" };
  let realRoot;
  let real;
  try {
    realRoot = fs.realpathSync(root);
    real = fs.realpathSync(file);
  } catch {
    return { reason: "source metadata is unreadable" };
  }
  const canonicalRelative = path.relative(realRoot, real);
  if (
    canonicalRelative === ".." ||
    canonicalRelative.startsWith(`..${path.sep}`) ||
    path.isAbsolute(canonicalRelative)
  )
    return { reason: "source escapes repository containment" };
  return { file };
}

function readRepositorySource(root, rel) {
  const source = sourceEligibility(root, rel);
  if (!source.file) return source;
  try {
    return { file: source.file, content: fs.readFileSync(source.file, "utf8") };
  } catch {
    return { reason: "source is unreadable" };
  }
}

function optionalRepositorySourceEligibility(root, rel) {
  const source = sourceEligibility(root, rel);
  if (!source.file) {
    if (source.reason === "source is missing from the working tree")
      return { absent: true };
    return source;
  }
  return source;
}

function readOptionalRepositorySource(root, rel) {
  const source = optionalRepositorySourceEligibility(root, rel);
  if (!source.file) return source;
  try {
    return { file: source.file, content: fs.readFileSync(source.file, "utf8") };
  } catch {
    return { reason: "source is unreadable" };
  }
}

function sourceIncomplete(rel, reason) {
  return finding(
    "source_incomplete",
    rel,
    1,
    `repository source coverage is incomplete: ${reason}`,
    "Restore a contained regular source before relying on this check.",
  );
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

function collectTrackedMarkdownFiles(root) {
  try {
    return childProcess
      .execFileSync("git", ["ls-files", "-z"], {
        cwd: root,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      })
      .split("\0")
      .filter((rel) => rel.endsWith(".md"))
      .map((rel) => path.join(root, rel));
  } catch {
    // Focused fixtures without a Git repository still exercise the parser. The
    // CLI reports an explicit harness coverage gap if Git is unavailable.
    return collectMarkdownFiles(root);
  }
}

function collectTrackedFiles(root, fallbackFiles) {
  try {
    return childProcess
      .execFileSync("git", ["ls-files", "-z"], {
        cwd: root,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      })
      .split("\0")
      .filter(Boolean);
  } catch {
    return fallbackFiles.map((file) => toRepoPath(root, file));
  }
}

// Every node of an mdast tree, depth first.
const walkTree = walkMarkdownTree;

// `content` with every code block and code span replaced by spaces. Line
// breaks are kept, so the result splits into the same lines as the original.
function blankCode(content) {
  const chars = content.split("");
  for (const node of walkTree(markdownTree(content))) {
    if (node.type !== "code" && node.type !== "inlineCode") continue;
    const { start, end } = node.position;
    for (let i = start.offset; i < end.offset; i++) {
      if (chars[i] !== "\n" && chars[i] !== "\r") chars[i] = " ";
    }
  }
  return chars.join("");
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

function findRequiredHeadingFindings(root, files) {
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
  const source = readRepositorySource(realRoot, rel);
  if (!("content" in source)) return source;
  const { content } = source;
  const dir = path.posix.dirname(rel);

  const targets = new Set();
  for (const node of markdownLinkNodes(content)) {
    const target = resolveLinkTarget(realRoot, dir, node.destination);
    if (target) targets.add(target);
  }
  return { targets };
}

// AFDS 5.2: MAP.md links a bucket's index and names at most ten entries per
// bucket, so most durable docs are discoverable only through a chain of links
// that starts at MAP.md. Follow that chain through every Markdown file it
// reaches; an index or entry document that nothing links contributes nothing.
function collectReachableFromMap(root, mapRel) {
  const realRoot = fs.realpathSync(root);
  const reachable = new Set([mapRel]);
  const findings = [];
  const queue = [mapRel];

  while (queue.length > 0) {
    const current = queue.shift();
    const links = readLinkTargets(realRoot, current);
    if (!links.targets) {
      findings.push(sourceIncomplete(current, links.reason));
      continue;
    }
    for (const target of links.targets) {
      if (reachable.has(target)) continue;
      reachable.add(target);
      if (target.endsWith(".md")) queue.push(target);
    }
  }

  return { reachable, findings };
}

function findMapCoverageFindings(root, files) {
  const mapRel = "MAP.md";
  const map = sourceEligibility(root, mapRel);
  if (map.reason === "source is missing from the working tree") return [];
  if (!map.file) return [sourceIncomplete(mapRel, map.reason)];
  const { reachable, findings } = collectReachableFromMap(root, mapRel);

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

function finding(rule, file, line, message, context) {
  return { rule, severity: "advisory", file, line, message, context };
}

function listingLinkNodes(content) {
  const tree = markdownTree(content);
  const links = markdownLinkNodes(content);
  const headings = [...walkMarkdownTree(tree)]
    .filter((node) => node.type === "heading")
    .map((node) => ({
      line: node.position?.start?.line ?? 1,
      depth: node.depth,
      text: [...walkMarkdownTree(node)]
        .filter((child) => child.type === "text" || child.type === "inlineCode")
        .map((child) => child.value)
        .join(""),
    }));
  const isInRelatedSection = (line) =>
    headings.some(
      (section) =>
        section.line < line &&
        /\b(?:related|references?)\b/i.test(section.text) &&
        !headings.some(
          (heading) =>
            heading.line > section.line &&
            heading.line < line &&
            heading.depth <= section.depth,
        ),
    );
  const listRanges = [...walkMarkdownTree(tree)]
    .filter((node) => node.type === "listItem")
    .filter((node) => {
      const start = node.position?.start?.line ?? 1;
      if (isInRelatedSection(start)) return false;
      if (node.children.length !== 1 || node.children[0].type !== "paragraph")
        return false;
      const children = node.children[0].children.filter(
        (child) => child.type !== "text" || child.value.trim() !== "",
      );
      const label = children[0];
      if (
        label?.type === "strong" &&
        label.children.length === 1 &&
        label.children[0].type === "text" &&
        label.children[0].value.toLowerCase() === "roadmap doc:"
      )
        children.shift();
      return (
        children.length === 1 &&
        ["link", "linkReference"].includes(children[0].type)
      );
    })
    .map((node) => ({
      start: node.position?.start?.line ?? 1,
      end: node.position?.end?.line ?? 1,
    }));
  const tableLines = new Set();
  const lines = content.split(/\r?\n/);
  const codeLines = new Set(
    [...walkMarkdownTree(tree)]
      .filter((node) => node.type === "code")
      .flatMap((node) => {
        const start = node.position?.start?.line ?? 1;
        const end = node.position?.end?.line ?? start;
        return Array.from(
          { length: end - start + 1 },
          (_, index) => start + index,
        );
      }),
  );
  const paragraphRanges = [...walkMarkdownTree(tree)]
    .filter((node) => node.type === "paragraph" && node.position)
    .map((node) => ({
      start: node.position.start.line,
      end: node.position.end.line,
    }));
  const tableCells = (value) => {
    const trimmed = value.trim();
    if (!trimmed.includes("|")) return null;
    let source = trimmed.replace(/^\|/, "");
    let escapes = 0;
    for (
      let index = source.length - 2;
      index >= 0 && source[index] === "\\";
      index--
    )
      escapes++;
    if (source.endsWith("|") && escapes % 2 === 0) source = source.slice(0, -1);
    const cells = [];
    let cell = "";
    escapes = 0;
    for (const character of source) {
      if (character === "|" && escapes % 2 === 0) {
        cells.push(cell.trim());
        cell = "";
        escapes = 0;
        continue;
      }
      cell += character;
      escapes = character === "\\" ? escapes + 1 : 0;
    }
    cells.push(cell.trim());
    return cells;
  };
  const separatorCells = (value) =>
    value?.every((cell) => /^:?-{3,}:?$/.test(cell));
  const tableCellSpans = (value) => {
    const leading = value.search(/\S/);
    if (leading < 0) return null;
    let source = value.trim();
    let offset = leading;
    if (source.startsWith("|")) {
      source = source.slice(1);
      offset++;
    }
    let escapes = 0;
    for (
      let index = source.length - 2;
      index >= 0 && source[index] === "\\";
      index--
    )
      escapes++;
    if (source.endsWith("|") && escapes % 2 === 0) source = source.slice(0, -1);
    const cells = [];
    let cell = "";
    let cellStart = offset;
    escapes = 0;
    const addCell = () => {
      const trimmed = cell.trim();
      const whitespace = cell.length - cell.trimStart().length;
      cells.push({
        value: trimmed,
        start: cellStart + whitespace,
        end: cellStart + whitespace + trimmed.length,
      });
    };
    for (const character of source) {
      if (character === "|" && escapes % 2 === 0) {
        addCell();
        cellStart += cell.length + 1;
        cell = "";
        escapes = 0;
        continue;
      }
      cell += character;
      escapes = character === "\\" ? escapes + 1 : 0;
    }
    addCell();
    return cells;
  };
  const canonicalTableRow = (
    cells,
    documentColumn,
    line,
    requiresLeadingLink,
  ) => {
    const cell = cells[documentColumn];
    return (
      cell &&
      links.some((link) => {
        const linkStart = link.position?.start.column - 1;
        return (
          link.position?.start.line === line &&
          linkStart >= cell.start &&
          linkStart < cell.end &&
          (!requiresLeadingLink ||
            /^[*_~\s]*$/.test(cell.value.slice(0, linkStart - cell.start)))
        );
      })
    );
  };
  const tableMembers = [];
  let hasInventory = listRanges.length > 0;
  for (let index = 0; index < lines.length - 1; index++) {
    if (codeLines.has(index + 1) || codeLines.has(index + 2)) continue;
    const headers = tableCells(lines[index])?.map((cell) =>
      cell.replace(/^\*\*|\*\*$/g, ""),
    );
    const documentColumn = headers?.findIndex((header) =>
      ["Document", "Doc", "Item", "Record"].includes(header),
    );
    if (
      documentColumn === undefined ||
      documentColumn < 0 ||
      !separatorCells(tableCells(lines[index + 1]))
    )
      continue;
    const tableParagraph = paragraphRanges.find(
      (range) => range.start <= index + 1 && range.end >= index + 2,
    );
    if (!tableParagraph) continue;
    if (!isInRelatedSection(index + 1)) hasInventory = true;
    for (let row = index + 2; row < lines.length; row++) {
      if (row + 1 > tableParagraph.end) break;
      if (codeLines.has(row + 1)) break;
      if (/^\s{0,3}#{1,6}(?:\s|$)/.test(lines[row])) break;
      const cells = tableCells(lines[row]) ?? [lines[row].trim()];
      const spans = tableCellSpans(lines[row]);
      const canonicalMember =
        spans &&
        canonicalTableRow(
          spans,
          documentColumn,
          row + 1,
          !lines[row].includes("|"),
        );
      const completeTableRow =
        lines[row].includes("|") && cells.length === headers.length && spans;
      if (
        !cells ||
        cells.length > headers.length ||
        !spans ||
        (!canonicalMember && !completeTableRow)
      )
        break;
      if (canonicalMember && !isInRelatedSection(row + 1)) {
        tableLines.add(row + 1);
        tableMembers.push({
          line: row + 1,
          start: spans[documentColumn].start,
          end: spans[documentColumn].end,
        });
      }
    }
  }
  const members = links.filter((node) => {
    const line = node.position?.start?.line ?? 1;
    const column = node.position?.start?.column ?? 1;
    return (
      (tableLines.has(line) &&
        tableMembers.some(
          (member) =>
            member.line === line &&
            column - 1 >= member.start &&
            column - 1 < member.end,
        )) ||
      listRanges.some((range) => line >= range.start && line <= range.end)
    );
  });
  return { links: members, hasInventory };
}

function isDirectoryNavigation(realRoot, dir, rawDestination) {
  let destination = rawDestination.split(/[?#]/)[0];
  if (!destination || /^[a-z][a-z0-9+.-]*:/i.test(destination)) return false;
  try {
    destination = decodeURIComponent(destination);
  } catch {
    // Not percent-encoded; use the destination as written.
  }
  const target = containedRealPath(
    realRoot,
    path.resolve(realRoot, dir, destination),
  );
  return target !== null && fs.statSync(target).isDirectory();
}

function isContainedDirectory(root, relPath) {
  const absolute = path.resolve(root, relPath);
  let metadata;
  try {
    metadata = fs.lstatSync(absolute);
  } catch {
    return false;
  }
  if (!metadata.isDirectory() && !metadata.isSymbolicLink()) return false;

  let realRoot;
  let real;
  try {
    realRoot = fs.realpathSync(root);
    real = fs.realpathSync(absolute);
  } catch {
    return false;
  }
  const relative = path.relative(realRoot, real);
  if (
    relative === ".." ||
    relative.startsWith(`..${path.sep}`) ||
    path.isAbsolute(relative)
  )
    return false;
  try {
    return fs.statSync(real).isDirectory();
  } catch {
    return false;
  }
}

function findIndexFindings(root, files) {
  const findings = [];
  const fileSet = new Set(collectTrackedFiles(root, files));
  const buckets = new Map();
  const bucketRoots = [
    "docs/arch",
    "docs/adr",
    "docs/harness",
    "docs/ipc",
    "docs/knowledge",
    "docs/roadmap",
    "docs/specs",
    "docs/tech-debt",
    "docs/guidelines",
    "docs/tools",
    "docs/ci",
  ];
  for (const bucket of bucketRoots) {
    const index = `${bucket}/README.md`;
    if (fs.existsSync(path.join(root, bucket)) && !fileSet.has(index))
      findings.push(
        finding(
          "index_missing_index",
          index,
          1,
          "tracked docs bucket has no README.md index",
          "Add the hand-maintained bucket index; generated indices are not a substitute.",
        ),
      );
    if (fileSet.has(index)) buckets.set(bucket, index);
  }
  for (const [bucket, index] of buckets) {
    if (bucket === "contracts") continue;
    const immediate = [...fileSet].filter(
      (rel) =>
        path.posix.dirname(rel) === bucket &&
        rel !== index &&
        !rel.endsWith("/README.md"),
    );
    const source = readRepositorySource(root, index);
    if (!("content" in source)) {
      findings.push(sourceIncomplete(index, source.reason));
      continue;
    }
    const { content } = source;
    const realRoot = fs.realpathSync(root);
    const links = [];
    const listing = listingLinkNodes(content);
    if (!listing.hasInventory && immediate.length > 0) {
      findings.push(
        finding(
          "index_incomplete",
          index,
          1,
          "no supported inventory format; bucket completeness requires manual review",
          "Use canonical table columns, link-only list items, or explicit Roadmap doc entries.",
        ),
      );
      continue;
    }
    for (const node of listing.links) {
      const external =
        /^[a-z][a-z0-9+.-]*:/i.test(node.destination) ||
        node.destination.startsWith("//");
      if (
        !external &&
        isDirectoryNavigation(realRoot, bucket, node.destination)
      )
        continue;
      const target = external
        ? null
        : resolveLinkTarget(realRoot, bucket, node.destination);
      if (target && immediate.includes(target))
        links.push({ target, line: node.position?.start?.line ?? 1 });
      else if (target || external)
        findings.push(
          finding(
            "index_non_member",
            index,
            node.position?.start?.line ?? 1,
            `index entry is not an immediate tracked bucket member: ${node.destination}`,
            "Remove this listing entry or move the reference to explanatory prose.",
          ),
        );
      if (!target && !external && !node.destination.startsWith("#"))
        findings.push(
          finding(
            "index_unresolved",
            index,
            node.position?.start?.line ?? 1,
            `index entry does not resolve: ${node.destination}`,
            "Repair the bucket entry or remove the stale listing.",
          ),
        );
    }
    const counts = new Map();
    for (const link of links)
      counts.set(link.target, (counts.get(link.target) ?? 0) + 1);
    for (const [target, count] of counts)
      if (count > 1)
        findings.push(
          finding(
            "index_duplicate",
            index,
            1,
            `index lists ${target} ${count} times`,
            "Keep one navigable entry for each immediate bucket file.",
          ),
        );
    for (const rel of immediate)
      if (!counts.has(rel))
        findings.push(
          finding(
            "index_missing",
            index,
            1,
            `index does not list immediate tracked file ${rel}`,
            "Add the file to this bucket index if it is a durable bucket member.",
          ),
        );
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
  const plaintextWithBoundaries = (entry) => {
    const fragments = [];
    const append = (node) => {
      if (node.type === "text") {
        fragments.push(node.value);
        return;
      }
      if (node.type === "inlineCode") {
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
    return fragments.join("");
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
        ? node.children.filter((child) => child.type === "listItem")
        : node.type === "paragraph"
          ? [node]
          : [];
    if (
      entries.some((entry) => {
        const text = content.slice(
          entry.position?.start?.offset,
          entry.position?.end?.offset,
        );
        const hasExactInlineCode = [...walkMarkdownTree(entry)].some(
          (child) => child.type === "inlineCode" && child.value === pathName,
        );
        const plainText = plaintextWithBoundaries(entry);
        const hasPlainPathToken = isPlainPathToken(plainText);
        return (
          (hasExactInlineCode || hasPlainPathToken) &&
          /\b(?:because|reason|absent|not needed|not applicable)\b/i.test(
            text,
          ) &&
          /\b(?:revisit|when|trigger)\b/i.test(text)
        );
      })
    )
      return true;
  }
  return false;
}

function findStructureFindings(root, files) {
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
      const lineStart =
        content.lastIndexOf("\n", label.position.start.offset - 1) + 1;
      if (content.slice(lineStart, label.position.start.offset).trim())
        continue;

      // Inspect sibling nodes on this physical line. Autolinks are link nodes,
      // and HTML comments or markup are distinct from the status placeholder.
      const values = [];
      for (const node of paragraph.children.slice(index + 1)) {
        if (node.position.start.line > line) break;
        if (node.type === "text") {
          const value = node.value.split("\n", 1)[0].trim();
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

function parseHarnessGlobs(root) {
  const declarationRel = "docs/harness/external-harness-boundary.md";
  const declaration = path.join(root, declarationRel);
  if (!fs.existsSync(declaration))
    return { error: "canonical harness declaration is missing" };
  const source = readRepositorySource(root, declarationRel);
  if (!("content" in source))
    return { error: source.reason, sourceError: true };
  const afterHeading = source.content.split(
    /^## Declared Harness Working Directories\s*$/m,
  )[1];
  const section = afterHeading?.split(/^##\s/m)[0];
  const table = section?.match(
    /\| Glob \| What it holds \|([\s\S]*?)(?:\n\n|$)/,
  );
  if (!table)
    return {
      error: "canonical harness declaration table is missing or malformed",
    };
  // CommonMark has no table nodes. Keep the canonical physical-row boundary,
  // but require every data row's first cell to be one AST inline-code node.
  const rows = table[1].trim().split(/\r?\n/);
  const separator = rows.shift().split("|").slice(1, -1);
  if (
    separator.length !== 2 ||
    !separator.every((cell) => /^:?-{3,}:?$/.test(cell.trim()))
  )
    return {
      error: "canonical harness declaration table separator is malformed",
    };
  const globs = [];
  for (const row of rows) {
    const paragraph = markdownTree(row).children[0];
    const code =
      paragraph?.type === "paragraph"
        ? paragraph.children.find((node) => node.type === "inlineCode")
        : null;
    if (
      !code ||
      row.slice(0, code.position.start.offset).trim() !== "|" ||
      !row.slice(code.position.end.offset).trimStart().startsWith("|")
    )
      return {
        error: "canonical harness declaration contains an unsupported glob row",
      };
    globs.push(code.value);
  }
  return globs.length
    ? { globs }
    : { error: "canonical harness declaration has no globs" };
}

function findHarnessFindings(root) {
  const parsed = parseHarnessGlobs(root);
  if (parsed.error)
    return [
      ...(parsed.sourceError
        ? [
            sourceIncomplete(
              "docs/harness/external-harness-boundary.md",
              parsed.error,
            ),
          ]
        : []),
      finding(
        "harness_incomplete",
        "docs/harness/external-harness-boundary.md",
        1,
        parsed.error,
        "Manual review is required until the canonical declaration is restored.",
      ),
    ];
  let ignored = "";
  const sourceFindings = [];
  let ignoreSourcesComplete = true;
  const rootIgnoreSource = readOptionalRepositorySource(root, ".gitignore");
  if ("content" in rootIgnoreSource) ignored = rootIgnoreSource.content;
  else if (!("absent" in rootIgnoreSource)) {
    sourceFindings.push(
      sourceIncomplete(".gitignore", rootIgnoreSource.reason),
    );
    ignoreSourcesComplete = false;
  }
  let tracked = [];
  try {
    tracked = childProcess
      .execFileSync("git", ["ls-files", "-z"], {
        cwd: root,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      })
      .split("\0")
      .filter(Boolean);
  } catch {
    return [
      ...sourceFindings,
      finding(
        "harness_incomplete",
        ".gitignore",
        1,
        "Git tracked input unavailable for harness coverage",
        "Manual review is required until Git input is available.",
      ),
    ];
  }
  const findings = [];
  for (const glob of parsed.globs) {
    const prefix = glob.replace(/\/$/, "");
    // A trailing slash makes a pattern directory-only. It does not anchor it:
    // a simple directory name still applies at every repository depth.
    const unanchored = !prefix.includes("/");
    if (!/^(?:\.?[A-Za-z0-9_-]+)(?:\/[A-Za-z0-9_.-]+)*$/.test(prefix)) {
      findings.push(
        finding(
          "harness_incomplete",
          "docs/harness/external-harness-boundary.md",
          1,
          `unsupported harness glob requires manual review: ${glob}`,
          "Only simple root directory declarations receive mechanical coverage.",
        ),
      );
      continue;
    }
    const scopes = new Set([""]);
    if (unanchored)
      for (const rel of tracked) {
        const parts = rel.split("/");
        parts.pop();
        while (parts.length) {
          if (!parts.includes(prefix)) scopes.add(parts.join("/"));
          parts.pop();
        }
      }
    const probes = [...scopes].flatMap((scope) => {
      const declared = scope ? `${scope}/${prefix}` : prefix;
      return [
        `${declared}/__kiki_harness_probe__`,
        `${declared}/nested/__kiki_harness_probe__`,
      ];
    });
    const repositoryIgnoreSources = new Set(
      [...scopes].map((scope) =>
        scope ? `${scope}/.gitignore` : ".gitignore",
      ),
    );
    // Git owns pattern interpretation; admit repository-owned ancestors of
    // each fixed declaration without walking its ignored data tree.
    for (const scope of scopes) {
      const declared = scope ? `${scope}/${prefix}` : prefix;
      let ancestor = path.posix.dirname(declared);
      while (ancestor !== ".") {
        repositoryIgnoreSources.add(`${ancestor}/.gitignore`);
        ancestor = path.posix.dirname(ancestor);
      }
    }
    const nestedIgnoreSources = new Set(
      [...scopes]
        .filter(Boolean)
        .map((scope) => `${scope}/.gitignore`)
        .concat(`${prefix}/.gitignore`),
    );
    for (const rel of repositoryIgnoreSources)
      if (rel !== ".gitignore") nestedIgnoreSources.add(rel);
    const invalidIgnoreSources = [...nestedIgnoreSources].filter((rel) => {
      const source = optionalRepositorySourceEligibility(root, rel);
      if (source.file || "absent" in source) return false;
      sourceFindings.push(sourceIncomplete(rel, source.reason));
      return true;
    });
    const canCheckIgnore =
      ignoreSourcesComplete && invalidIgnoreSources.length === 0;
    const rootRules = ignored.split(/\r?\n/).map((line) => line.trim());
    const ignoresFromRoot =
      canCheckIgnore &&
      probes.every((probe) => {
        try {
          const output = childProcess.execFileSync(
            "git",
            [
              "-c",
              "core.excludesFile=",
              "check-ignore",
              "-v",
              "--no-index",
              probe,
            ],
            {
              cwd: root,
              encoding: "utf8",
              stdio: ["ignore", "pipe", "ignore"],
            },
          );
          // A nested .gitignore can re-include a child of the declaration, while
          // The empty command configuration suppresses global excludes; Git's
          // .git/info/exclude source is also not repository policy.
          // Git reports repository-owned ignore sources relative to the worktree;
          // an absolute source is a global excludes file even when it ends in
          // .gitignore or happens to point inside the repository.
          const match = output.match(/^([^:\n]+):\d+:(.+?)\t/);
          return Boolean(
            match &&
              repositoryIgnoreSources.has(match[1]) &&
              !match[2].startsWith("!"),
          );
        } catch {
          return false;
        }
      });
    if (canCheckIgnore && !ignoresFromRoot)
      findings.push(
        finding(
          "harness_ignore",
          ".gitignore",
          1,
          `declared harness glob does not ignore a Git-backed absent probe: ${glob}`,
          "Add the declared repository ignore rule.",
        ),
      );
    const relevantNegation = (line, declaration = prefix) => {
      const negation = line
        .trim()
        .slice(1)
        .replace(/^\//, "")
        .replace(/\/$/, "");
      return (
        line.trim().startsWith("!") &&
        (negation === "*" ||
          negation === "**" ||
          negation === "**/*" ||
          negation === declaration ||
          negation.startsWith(`${declaration}/`) ||
          (unanchored &&
            (negation === `**/${declaration}` ||
              negation.includes(`/${declaration}/`))))
      );
    };
    if (
      canCheckIgnore &&
      (rootRules.some((line) => relevantNegation(line)) ||
        [...repositoryIgnoreSources].some((rel) => {
          if (rel === ".gitignore") return false;
          const source = readOptionalRepositorySource(root, rel);
          if ("absent" in source) return false;
          if (!("content" in source)) {
            sourceFindings.push(sourceIncomplete(rel, source.reason));
            return false;
          }
          const declaration = unanchored
            ? prefix
            : path.posix.relative(path.posix.dirname(rel), prefix);
          return source.content
            .split(/\r?\n/)
            .some((line) => relevantNegation(line, declaration));
        }) ||
        (() => {
          const rel = `${prefix}/.gitignore`;
          const source = readOptionalRepositorySource(root, rel);
          if ("absent" in source) return false;
          if (!("content" in source)) {
            sourceFindings.push(sourceIncomplete(rel, source.reason));
            return false;
          }
          return source.content
            .split(/\r?\n/)
            .some((line) => line.trim().startsWith("!"));
        })())
    )
      findings.push(
        finding(
          "harness_negation",
          ".gitignore",
          1,
          `declared harness glob has a negated ignore exception: ${glob}`,
          "Remove the exception or review the declaration manually.",
        ),
      );
    if (!canCheckIgnore)
      findings.push(
        finding(
          "harness_incomplete",
          ".gitignore",
          1,
          "repository ignore source is unavailable for harness coverage",
          "Manual review is required until the contained regular ignore source is restored.",
        ),
      );
    if (
      tracked.some(
        (rel) =>
          rel === prefix ||
          rel.startsWith(`${prefix}/`) ||
          (unanchored && rel.split("/").includes(prefix)),
      )
    )
      findings.push(
        finding(
          "harness_tracked",
          glob,
          1,
          `tracked file is under declared harness path ${glob}`,
          "Remove the tracked harness artifact while retaining local state.",
        ),
      );
  }
  return [...findings, ...sourceFindings];
}

export function analyzeRepository({
  root = DEFAULT_ROOT,
  includeMapCoverage = false,
  includeMechanicalCoverage = false,
} = {}) {
  const repoRoot = path.resolve(root);
  const sourceFindings = [];
  const files = collectTrackedMarkdownFiles(repoRoot).flatMap((file) => {
    const rel = toRepoPath(repoRoot, file);
    const source = sourceEligibility(repoRoot, rel);
    if (source.file) return [source.file];
    sourceFindings.push(sourceIncomplete(rel, source.reason));
    return [];
  });
  const findings = [
    ...sourceFindings,
    ...findPlaceholderFindings(repoRoot, files),
    ...findRequiredHeadingFindings(repoRoot, files),
  ];

  if (includeMechanicalCoverage) {
    findings.push(
      ...findIndexFindings(repoRoot, files),
      ...findStructureFindings(repoRoot, files),
      ...findHarnessFindings(repoRoot),
    );
  }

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
  const options = {
    root: DEFAULT_ROOT,
    includeMapCoverage: true,
    includeMechanicalCoverage: true,
  };

  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--root") {
      options.root = argv[++i];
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
      "Usage: node scripts/check-doc-conformance.mjs [--root <repo-root>] [--no-map]",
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
