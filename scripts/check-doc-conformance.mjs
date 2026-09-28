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
import path from "node:path";
import { fileURLToPath } from "node:url";
import { findHarnessFindings } from "./doc-conformance/harness.mjs";
import {
  findIndexFindings,
  findMapCoverageFindings,
} from "./doc-conformance/indexes.mjs";
import {
  collectTrackedMarkdownFiles,
  sourceEligibility,
  sourceIncomplete,
  toRepoPath,
} from "./doc-conformance/repository.mjs";
import {
  findPlaceholderFindings,
  findRequiredHeadingFindings,
  findStructureFindings,
} from "./doc-conformance/structure.mjs";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const DEFAULT_ROOT = path.resolve(SCRIPT_DIR, "..");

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
    "Harness coverage samples fixed absent probes in selected scopes; unsampled ignore behavior requires manual review.",
    "",
  ];

  if (findings.length === 0) {
    lines.push(
      "No advisory findings within supported coverage; this does not establish full conformance.",
    );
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
