/**
 * validate-mermaid.mjs
 *
 * Validates Mermaid fenced code blocks in Markdown by rendering each block with
 * the locally installed Mermaid CLI renderer. This catches syntax errors that
 * markdown linting and link validation do not.
 *
 * Usage:
 *   node scripts/validate-mermaid.mjs
 *   node scripts/validate-mermaid.mjs docs/arch/overview.md README.md
 *   node scripts/validate-mermaid.mjs --verbose
 */

import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { pathToFileURL } from "node:url";

const ROOT = path.resolve(import.meta.dirname, "..");
const verbose = process.argv.includes("--verbose");
const requestedPaths = process.argv
  .slice(2)
  .filter((arg) => arg !== "--verbose");

const EXCLUDE_DIRS = new Set([
  "node_modules",
  "third_party",
  "target",
  ".git",
  ".sisyphus",
  ".omc",
  "build",
  "build-ninja",
]);

function collectMarkdownFiles(dir) {
  const results = [];
  let entries;
  try {
    entries = fs.readdirSync(dir, { withFileTypes: true });
  } catch {
    return results;
  }

  for (const entry of entries) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      const rel = path.relative(ROOT, full).replace(/\\/g, "/");
      if (rel === "docs/archive") continue;
      if (EXCLUDE_DIRS.has(entry.name)) continue;
      results.push(...collectMarkdownFiles(full));
    } else if (entry.isFile() && entry.name.endsWith(".md")) {
      results.push(full);
    }
  }

  return results;
}

function resolveRequestedFiles(args) {
  const files = [];

  for (const arg of args) {
    const resolved = path.resolve(process.cwd(), arg);
    if (!resolved.startsWith(ROOT)) continue;
    if (!fs.existsSync(resolved)) continue;
    if (!resolved.endsWith(".md")) continue;
    files.push(resolved);
  }

  return [...new Set(files)].sort();
}

function extractMermaidBlocks(content) {
  const lines = content.split(/\r?\n/);
  const blocks = [];

  let inBlock = false;
  let openingLine = 0;
  let buffer = [];

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];

    if (!inBlock && /^\s*```mermaid\s*$/i.test(line)) {
      inBlock = true;
      openingLine = i + 1;
      buffer = [];
      continue;
    }

    if (inBlock && /^\s*```\s*$/.test(line)) {
      blocks.push({
        openingLine,
        text: buffer.join("\n"),
        unclosed: false,
      });
      inBlock = false;
      buffer = [];
      continue;
    }

    if (inBlock) {
      buffer.push(line);
    }
  }

  if (inBlock) {
    blocks.push({
      openingLine,
      text: buffer.join("\n"),
      unclosed: true,
    });
  }

  return blocks;
}

function formatMissingMermaidMessage(details) {
  return [
    "❌ Mermaid validation requires the local Mermaid CLI package and its Puppeteer peer.",
    "",
    "Run `npm ci` from the repository root to restore the locked dependencies.",
    details ? `Details: ${details.replace(/\n/g, "\n         ")}` : null,
  ]
    .filter(Boolean)
    .join("\n");
}

async function loadMermaidRenderer() {
  const mermaidCli = import.meta.resolve("@mermaid-js/mermaid-cli");
  const { renderMermaid } = await import(mermaidCli);
  const { launch } = createRequire(mermaidCli)("puppeteer");
  return { renderMermaid, launch };
}

async function validateBlock(render, relPath, block, blockIndex) {
  const location = `${relPath}:${block.openingLine} Mermaid block ${blockIndex}`;
  if (block.unclosed) {
    console.log(`❌ ${location} is not closed`);
    return false;
  }

  const diagramText = block.text.trim();
  if (!diagramText) {
    console.log(`❌ ${location} is empty`);
    return false;
  }

  try {
    await render(diagramText);
  } catch (error) {
    console.log(`❌ ${location} failed`);
    console.log(`   ${error.message.replace(/\n/g, "\n   ")}`);
    return false;
  }

  if (verbose) {
    const firstLine = diagramText.split(/\r?\n/, 1)[0];
    console.log(`✅ ${location}: ${firstLine}`);
  }
  return true;
}

async function main() {
  const files =
    requestedPaths.length > 0
      ? resolveRequestedFiles(requestedPaths)
      : collectMarkdownFiles(ROOT);

  const filesToValidate = [];
  let blockCount = 0;

  for (const file of files) {
    const blocks = extractMermaidBlocks(fs.readFileSync(file, "utf8"));
    if (blocks.length === 0) continue;

    filesToValidate.push({ file, blocks });
    blockCount += blocks.length;
  }

  if (blockCount === 0) {
    console.log(
      `✅ No Mermaid blocks found in ${files.length} Markdown file(s).`,
    );
    return;
  }

  let renderer;
  try {
    renderer = await loadMermaidRenderer();
  } catch (error) {
    console.error(formatMissingMermaidMessage(error.message));
    process.exitCode = 1;
    return;
  }

  // Match the CLI renderer's defaults and keep the DevTools connection on a
  // pipe. Each render opens and closes its own page in the shared browser.
  const browser = await renderer.launch({
    headless: "shell",
    pipe: true,
    args: ["--no-sandbox", "--disable-setuid-sandbox"],
  });
  const render = (definition) =>
    renderer.renderMermaid(browser, definition, "svg", {
      mermaidConfig: { theme: "default" },
      viewport: { width: 800, height: 600, deviceScaleFactor: 1 },
    });

  const filesWithBlocks = filesToValidate.length;
  let failures = 0;
  try {
    for (const { file, blocks } of filesToValidate) {
      const relPath = path.relative(ROOT, file).replaceAll(path.sep, "/");
      for (const [index, block] of blocks.entries()) {
        if (!(await validateBlock(render, relPath, block, index + 1)))
          failures++;
      }
    }
  } finally {
    await browser.close();
  }

  if (failures > 0) {
    console.error(
      `\n❌ Mermaid validation failed for ${failures} block(s) across ${filesWithBlocks} file(s).`,
    );
    process.exitCode = 1;
    return;
  }

  console.log(
    `✅ All ${blockCount} Mermaid block(s) across ${filesWithBlocks} file(s) rendered successfully.`,
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  await main();
}

export { extractMermaidBlocks, formatMissingMermaidMessage };
