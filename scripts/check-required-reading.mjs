#!/usr/bin/env node
/** Advisory verification for the bounded, transitive required-reading graph. */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fromMarkdown } from "mdast-util-from-markdown";

const SCRIPT_DIR = path.dirname(fileURLToPath(import.meta.url));
const DEFAULT_ROOT = path.resolve(SCRIPT_DIR, "..");
const UTF8 = new TextDecoder("utf-8", { fatal: true });
const DELIMITERS = new Set([0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x20]);

function relative(root, file) {
  return path.relative(root, file).split(path.sep).join("/");
}

function add(diagnostics, code, file, line, reason, severity = "error") {
  diagnostics.push({ code, file, line, reason, severity });
}

function words(buffer) {
  let count = 0;
  let delimiter = true;
  for (const byte of buffer) {
    const nextDelimiter = DELIMITERS.has(byte);
    if (!nextDelimiter && delimiter) count += 1;
    delimiter = nextDelimiter;
  }
  return count;
}

function itemFrom(text, listItem, link) {
  const prefix = text.slice(
    listItem.position.start.offset,
    link.position.start.offset,
  );
  const suffix = text.slice(
    link.position.end.offset,
    listItem.position.end.offset,
  );
  const matched = /^- (?:(Navigation|Reference): |If ([^:\r\n]+): )?$/.exec(
    prefix,
  );
  if (
    !matched ||
    (matched[2] && !matched[2].trim()) ||
    !/^\.?$/.test(suffix) ||
    listItem.position.start.line !== listItem.position.end.line ||
    link.title !== null ||
    link.children.length === 0 ||
    !sourceFor(text, link).startsWith("[")
  )
    return null;
  return { target: link.url, required: !matched[1] && !matched[2] };
}

function sourceFor(text, node) {
  return text.slice(node.position.start.offset, node.position.end.offset);
}

function walk(node, visitor, parent = null) {
  visitor(node, parent);
  for (const child of node.children ?? []) walk(child, visitor, node);
}

function itemsFrom(block, text, file, diagnostics) {
  if (
    block.nodes.length !== 1 ||
    block.nodes[0].type !== "list" ||
    block.nodes[0].ordered
  ) {
    add(
      diagnostics,
      "READ_SET_ITEM_INVALID",
      file,
      block.start,
      "required-reading block must contain one flat unordered list",
    );
    return null;
  }
  const items = [];
  for (const listItem of block.nodes[0].children) {
    if (
      listItem.children.length !== 1 ||
      listItem.children[0].type !== "paragraph"
    ) {
      add(
        diagnostics,
        "READ_SET_ITEM_INVALID",
        file,
        listItem.position.start.line,
        "list item must contain one paragraph and no nested list",
      );
      return null;
    }
    const inlineLinks = [];
    let referenceLink = false;
    walk(listItem.children[0], (node) => {
      if (node.type === "link") inlineLinks.push(node);
      if (node.type === "linkReference") referenceLink = true;
    });
    if (inlineLinks.length !== 1 || referenceLink) {
      add(
        diagnostics,
        "READ_SET_ITEM_INVALID",
        file,
        listItem.position.start.line,
        "list item must contain exactly one inline Markdown link",
      );
      return null;
    }
    const item = itemFrom(text, listItem, inlineLinks[0]);
    if (!item) {
      add(
        diagnostics,
        "READ_SET_ITEM_INVALID",
        file,
        listItem.position.start.line,
        "expected one supported unordered-list link item",
      );
      return null;
    }
    items.push({ ...item, line: listItem.position.start.line });
  }
  return items;
}

function parseDocument(text, file, root, diagnostics) {
  const tree = fromMarkdown(text);
  const markerNodes = new Map();
  let malformed = false;
  walk(tree, (node, parent) => {
    if (node.type !== "html" || !node.value.includes("required-reading:"))
      return;
    const valid =
      node.value === "<!-- required-reading:start -->" ||
      node.value === "<!-- required-reading:end -->";
    const ownLine = sourceFor(text, node) === node.value;
    if (!valid || parent !== tree || !ownLine) {
      add(
        diagnostics,
        "READ_SET_BLOCK_MALFORMED",
        file,
        node.position.start.line,
        "required-reading marker must be an exact top-level comment on its own line",
      );
      malformed = true;
    } else
      markerNodes.set(node, node.value.endsWith("start -->") ? "start" : "end");
  });
  const blocks = [];
  let block;
  for (const node of tree.children) {
    const marker = markerNodes.get(node);
    if (marker === "start") {
      if (block) {
        add(
          diagnostics,
          "READ_SET_BLOCK_MALFORMED",
          file,
          node.position.start.line,
          "nested required-reading block",
        );
        malformed = true;
      } else block = { start: node.position.start.line, nodes: [] };
    } else if (marker === "end") {
      if (!block) {
        add(
          diagnostics,
          "READ_SET_BLOCK_MALFORMED",
          file,
          node.position.start.line,
          "end marker without a start marker",
        );
        malformed = true;
      } else {
        blocks.push(block);
        block = undefined;
      }
    } else if (block) block.nodes.push(node);
  }
  if (block) {
    add(
      diagnostics,
      "READ_SET_BLOCK_MALFORMED",
      file,
      block.start,
      "missing required-reading end marker",
    );
    malformed = true;
  }
  if (blocks.length > 1) {
    add(
      diagnostics,
      "READ_SET_BLOCK_MALFORMED",
      file,
      blocks[1].start,
      "multiple required-reading blocks",
    );
    malformed = true;
  }
  if (root && blocks.length === 0)
    add(
      diagnostics,
      "READ_SET_BLOCK_MISSING",
      file,
      1,
      "AGENTS.md needs one required-reading block",
    );
  const selected = blocks[0];
  if (selected && selected.nodes.length === 0) {
    add(
      diagnostics,
      "READ_SET_BLOCK_MALFORMED",
      file,
      selected.start,
      "required-reading block is empty",
    );
    return { edges: [], malformed: true };
  }
  const items = selected ? itemsFrom(selected, text, file, diagnostics) : [];
  if (selected && items?.length === 0) {
    add(
      diagnostics,
      "READ_SET_BLOCK_MALFORMED",
      file,
      selected.start,
      "required-reading block is empty",
    );
    malformed = true;
  }
  if (selected && items === null) malformed = true;
  if (root && selected && items && !items.some((item) => item.required)) {
    add(
      diagnostics,
      "READ_SET_BLOCK_MALFORMED",
      file,
      selected.start,
      "root block needs an unconditional document link",
    );
    malformed = true;
  }
  return { edges: items ?? [], malformed };
}

function budgetFrom(text, diagnostics) {
  const declarations = fromMarkdown(text).children.filter(
    (node) =>
      node.type === "paragraph" &&
      sourceFor(text, node).startsWith("Read-set budget:"),
  );
  if (declarations.length !== 1) {
    add(
      diagnostics,
      "READ_SET_BUDGET_INVALID",
      "AGENTS.md",
      1,
      declarations.length
        ? "multiple Read-set budget declarations"
        : "missing Read-set budget declaration",
    );
    return null;
  }
  const declaration = declarations[0];
  const source = sourceFor(text, declaration);
  const matched = /^Read-set budget: ([1-9][0-9]*) words\.$/.exec(source);
  if (!matched || Number(matched[1]) > 20000) {
    add(
      diagnostics,
      "READ_SET_BUDGET_INVALID",
      "AGENTS.md",
      declaration.position.start.line,
      "budget must be a positive integer at most 20000 using the exact declaration grammar",
    );
    return null;
  }
  return Number(matched[1]);
}

function targetFrom({ rootReal, from, fromFile, item, diagnostics }) {
  const raw = item.target;
  if (
    raw.includes("?") ||
    /^[a-z][a-z0-9+.-]*:/i.test(raw) ||
    raw.startsWith("/") ||
    raw.includes("\\")
  ) {
    add(
      diagnostics,
      "READ_SET_TARGET_INVALID",
      fromFile,
      item.line,
      `unsupported target ${raw}`,
    );
    return null;
  }
  const source = raw.split("#", 1)[0];
  if (!source) {
    add(
      diagnostics,
      "READ_SET_TARGET_INVALID",
      fromFile,
      item.line,
      "target must name a Markdown file",
    );
    return null;
  }
  let decoded;
  try {
    decoded = decodeURIComponent(source);
  } catch {
    add(
      diagnostics,
      "READ_SET_TARGET_INVALID",
      fromFile,
      item.line,
      `malformed percent escape in ${raw}`,
    );
    return null;
  }
  if (
    decoded.startsWith("/") ||
    decoded.includes("\\") ||
    /^[a-z]:[\\/]/i.test(decoded)
  ) {
    add(
      diagnostics,
      "READ_SET_TARGET_INVALID",
      fromFile,
      item.line,
      `unsupported target ${raw}`,
    );
    return null;
  }
  const normal = path.resolve(path.dirname(from), decoded);
  if (normal !== rootReal && !normal.startsWith(`${rootReal}${path.sep}`)) {
    add(
      diagnostics,
      "READ_SET_TARGET_INVALID",
      fromFile,
      item.line,
      `target escapes repository: ${raw}`,
    );
    return null;
  }
  if (!decoded.endsWith(".md")) {
    add(
      diagnostics,
      "READ_SET_TARGET_INVALID",
      fromFile,
      item.line,
      "target must be a repository-local .md file",
    );
    return null;
  }
  if (!item.required) return null;
  let real;
  try {
    let componentPath = path.dirname(from);
    for (const component of decoded.split(path.sep).join("/").split("/")) {
      componentPath = path.resolve(componentPath, component);
      if (fs.lstatSync(componentPath).isSymbolicLink()) {
        add(
          diagnostics,
          "READ_SET_TARGET_INVALID",
          fromFile,
          item.line,
          `symlinks are not supported in required-reading paths: ${raw}`,
        );
        return null;
      }
    }
    real = fs.realpathSync(normal);
  } catch {
    add(
      diagnostics,
      "READ_SET_TARGET_UNREADABLE",
      fromFile,
      item.line,
      `cannot read target ${raw}`,
    );
    return null;
  }
  if (real !== rootReal && !real.startsWith(`${rootReal}${path.sep}`)) {
    add(
      diagnostics,
      "READ_SET_TARGET_INVALID",
      fromFile,
      item.line,
      `target resolves outside repository: ${raw}`,
    );
    return null;
  }
  try {
    if (!fs.statSync(real).isFile() || !real.endsWith(".md")) {
      add(
        diagnostics,
        "READ_SET_TARGET_UNREADABLE",
        fromFile,
        item.line,
        `target is not a regular Markdown file: ${raw}`,
      );
      return null;
    }
  } catch {
    add(
      diagnostics,
      "READ_SET_TARGET_UNREADABLE",
      fromFile,
      item.line,
      `cannot read target ${raw}`,
    );
    return null;
  }
  return real;
}

export function analyzeRequiredReading({ root = DEFAULT_ROOT } = {}) {
  const diagnostics = [];
  let rootReal;
  try {
    rootReal = fs.realpathSync(root);
  } catch (error) {
    throw new Error(`Unable to use repository root: ${error.message}`);
  }
  if (!fs.statSync(rootReal).isDirectory())
    throw new Error("Repository root is not a directory");
  const agents = path.join(rootReal, "AGENTS.md");
  let agentsBuffer;
  try {
    if (fs.lstatSync(agents).isSymbolicLink())
      throw new Error("AGENTS.md must not be a symlink");
    agentsBuffer = fs.readFileSync(agents);
  } catch (error) {
    throw new Error(`Unable to read AGENTS.md: ${error.message}`);
  }
  let agentsText;
  try {
    agentsText = UTF8.decode(agentsBuffer);
  } catch {
    throw new Error("Unable to read AGENTS.md: invalid UTF-8");
  }

  const budget = budgetFrom(agentsText, diagnostics);
  const rootDocument = parseDocument(
    agentsText,
    "AGENTS.md",
    true,
    diagnostics,
  );
  const queue = rootDocument.malformed
    ? []
    : rootDocument.edges.map((item) => ({
        from: agents,
        fromFile: "AGENTS.md",
        item,
        trail: ["AGENTS.md"],
      }));
  const seen = new Map();
  while (queue.length) {
    const next = queue.shift();
    const real = targetFrom({
      rootReal,
      from: next.from,
      fromFile: next.fromFile,
      item: next.item,
      diagnostics,
    });
    if (!real) continue;
    const file = relative(rootReal, real);
    const firstReturnToEntry = file === "AGENTS.md" && !seen.has(real);
    if (next.trail.includes(file) && !firstReturnToEntry) {
      add(
        diagnostics,
        "READ_SET_CYCLE",
        next.fromFile,
        next.item.line,
        `${[...next.trail, file].join(" -> ")}`,
        "info",
      );
      continue;
    }
    if (seen.has(real)) {
      add(
        diagnostics,
        "READ_SET_DUPLICATE",
        next.fromFile,
        next.item.line,
        `already counted ${file}`,
        "info",
      );
      continue;
    }
    let buffer;
    try {
      buffer = fs.readFileSync(real);
    } catch {
      add(
        diagnostics,
        "READ_SET_TARGET_UNREADABLE",
        next.fromFile,
        next.item.line,
        `cannot read target ${next.item.target}`,
      );
      continue;
    }
    let text;
    try {
      text = UTF8.decode(buffer);
    } catch {
      add(
        diagnostics,
        "READ_SET_ENCODING_INVALID",
        file,
        1,
        "document is not valid UTF-8",
      );
      continue;
    }
    seen.set(real, { path: file, words: words(buffer) });
    const document = parseDocument(text, file, false, diagnostics);
    if (!document.malformed)
      queue.push(
        ...document.edges.map((item) => ({
          from: real,
          fromFile: file,
          item,
          trail: [...next.trail, file],
        })),
      );
  }
  const inventory = [...seen.values()].sort((a, b) =>
    a.path.localeCompare(b.path),
  );
  const totalWords = inventory.reduce((total, entry) => total + entry.words, 0);
  const failed = diagnostics.some((entry) => entry.severity === "error");
  let status = "INCOMPLETE";
  if (!failed && budget !== null) {
    status = totalWords > budget ? "OVER_BUDGET" : "PASS";
    if (status === "OVER_BUDGET")
      add(
        diagnostics,
        "READ_SET_OVER_BUDGET",
        "AGENTS.md",
        1,
        `${totalWords - budget} words over budget; largest contributors: ${[
          ...inventory,
        ]
          .sort((a, b) => b.words - a.words)
          .slice(0, 3)
          .map((entry) => `${entry.path} (${entry.words})`)
          .join(", ")}`,
      );
  }
  return {
    root: rootReal,
    budget,
    inventory,
    totalWords,
    diagnostics,
    status,
    agentsWords: words(agentsBuffer),
  };
}

export function formatRequiredReadingReport(report) {
  const lines = [
    "Advisory required-reading report",
    "Metric: raw bytes; delimiters are 09-0D and 20 (LC_ALL=C POSIXLY_CORRECT=1 wc -w reference).",
    "Findings are advisory and do not enforce hook or CI policy.",
    "",
    "Inventory:",
    ...report.inventory.map((entry) => `- ${entry.path}: ${entry.words}`),
    `Total: ${report.totalWords} words`,
    `Declared budget: ${report.budget ?? "invalid"} words`,
    `AGENTS.md (excluded unless linked): ${report.agentsWords} words`,
    `Status: ${report.status}`,
  ];
  for (const entry of report.diagnostics.sort(
    (a, b) =>
      a.file.localeCompare(b.file) ||
      a.line - b.line ||
      a.code.localeCompare(b.code),
  ))
    lines.push(`${entry.file}:${entry.line} [${entry.code}] ${entry.reason}`);
  return `${lines.join("\n")}\n`;
}

function parseArgs(argv) {
  const options = { root: DEFAULT_ROOT };
  let seenRoot = false;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--help" || arg === "-h") options.help = true;
    else if (arg === "--root") {
      if (seenRoot || index + 1 === argv.length || !argv[index + 1])
        throw new Error(
          "--root requires one non-empty value and may appear once",
        );
      seenRoot = true;
      options.root = path.resolve(process.cwd(), argv[++index]);
    } else throw new Error(`Unknown argument: ${arg}`);
  }
  return options;
}

function main() {
  try {
    const options = parseArgs(process.argv.slice(2));
    if (options.help)
      process.stdout.write(
        "Usage: node scripts/check-required-reading.mjs [--root <repo-root>] [--help]\n\nRuns the advisory required-reading check. Findings exit zero; operational failures exit two.\n",
      );
    else
      process.stdout.write(
        formatRequiredReadingReport(analyzeRequiredReading(options)),
      );
  } catch (error) {
    process.stderr.write(
      `Required-reading operational failure: ${error.message}\n`,
    );
    process.exitCode = 2;
  }
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
)
  main();
