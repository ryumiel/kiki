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
    kind: "ADR",
    matches: (rel) => /^docs\/adr\/adr-\d+-.+\.md$/.test(rel),
    headings: [
      "Status",
      "Context",
      "Decision",
      "Consequences",
      "Alternatives considered",
    ],
  },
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
} = {}) {
  const repoRoot = path.resolve(root);
  const files = collectMarkdownFiles(repoRoot);
  const findings = [
    ...findPlaceholderFindings(repoRoot, files),
    ...findRequiredHeadingFindings(repoRoot, files),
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
