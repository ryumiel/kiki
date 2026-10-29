/**
 * validate-mermaid.mjs
 *
 * Validates Mermaid fenced code blocks in Markdown by rendering each block with
 * the locally installed Mermaid CLI (`mmdc`). This catches syntax errors that
 * markdown linting and link validation do not.
 *
 * Usage:
 *   node scripts/validate-mermaid.mjs
 *   node scripts/validate-mermaid.mjs docs/arch/overview.md README.md
 *   node scripts/validate-mermaid.mjs --verbose
 */

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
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

function extractMermaidBlocks(filePath) {
  const content = fs.readFileSync(filePath, "utf8");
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

function findNpxBinary() {
  return process.platform === "win32" ? "npx.cmd" : "npx";
}

function buildMmdcInvocation(
  npxPath,
  puppeteerConfigPath,
  inputPath,
  outputPath,
) {
  const cliArgs = [
    "--no-install",
    "mmdc",
    "-q",
    "-p",
    puppeteerConfigPath,
    "-i",
    inputPath,
    "-o",
    outputPath,
  ];

  if (process.platform === "win32") {
    return {
      command: "cmd.exe",
      args: ["/d", "/s", "/c", npxPath, ...cliArgs],
    };
  }

  return {
    command: npxPath,
    args: cliArgs,
  };
}

function buildMmdcVersionInvocation(npxPath) {
  const cliArgs = ["--no-install", "mmdc", "--version"];

  if (process.platform === "win32") {
    return {
      command: "cmd.exe",
      args: ["/d", "/s", "/c", npxPath, ...cliArgs],
    };
  }

  return {
    command: npxPath,
    args: cliArgs,
  };
}

function compactOutput(output) {
  return output
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean)
    .slice(-8)
    .join("\n");
}

function checkMmdcAvailable(npxPath) {
  const invocation = buildMmdcVersionInvocation(npxPath);
  const result = spawnSync(invocation.command, invocation.args, {
    cwd: ROOT,
    encoding: "utf8",
    windowsHide: true,
  });

  if (result.error) {
    return {
      ok: false,
      details: result.error.message,
    };
  }

  if (result.status !== 0) {
    return {
      ok: false,
      details:
        compactOutput(`${result.stdout || ""}\n${result.stderr || ""}`) ||
        "mmdc was not found in local npm dependencies",
    };
  }

  return {
    ok: true,
    details: compactOutput(`${result.stdout || ""}\n${result.stderr || ""}`),
  };
}

function formatMissingMmdcMessage(details) {
  return [
    "❌ Mermaid validation requires the local Mermaid CLI (`mmdc`), but it is not available.",
    "",
    "Run `npm install` from the repository root, or restore `@mermaid-js/mermaid-cli` in devDependencies.",
    "This validator intentionally uses `npx --no-install` and will not download packages during validation.",
    details ? `Details: ${details.replace(/\n/g, "\n         ")}` : null,
  ]
    .filter(Boolean)
    .join("\n");
}

function validateBlock(
  npxPath,
  puppeteerConfigPath,
  filePath,
  relPath,
  block,
  blockIndex,
  tempDir,
) {
  if (block.unclosed) {
    console.log(
      `❌ ${relPath}:${block.openingLine} Mermaid block ${blockIndex} is not closed`,
    );
    return false;
  }

  const diagramText = block.text.trim();
  if (!diagramText) {
    console.log(
      `❌ ${relPath}:${block.openingLine} Mermaid block ${blockIndex} is empty`,
    );
    return false;
  }

  const stem = path.basename(filePath, ".md").replace(/[^a-zA-Z0-9_-]/g, "_");
  const inputPath = path.join(tempDir, `${stem}-${blockIndex}.mmd`);
  const outputPath = path.join(tempDir, `${stem}-${blockIndex}.svg`);
  fs.writeFileSync(inputPath, `${diagramText}\n`, "utf8");

  const invocation = buildMmdcInvocation(
    npxPath,
    puppeteerConfigPath,
    inputPath,
    outputPath,
  );

  const result = spawnSync(invocation.command, invocation.args, {
    cwd: ROOT,
    encoding: "utf8",
    windowsHide: true,
  });

  if (result.error) {
    console.log(
      `❌ ${relPath}:${block.openingLine} Mermaid block ${blockIndex} failed`,
    );
    console.log(`   ${result.error.message}`);
    return false;
  }

  if (result.status !== 0) {
    const details =
      compactOutput(`${result.stdout || ""}\n${result.stderr || ""}`) ||
      "Unknown Mermaid CLI failure";
    console.log(
      `❌ ${relPath}:${block.openingLine} Mermaid block ${blockIndex} failed`,
    );
    console.log(`   ${details.replace(/\n/g, "\n   ")}`);
    return false;
  }

  if (verbose) {
    const firstLine = diagramText.split(/\r?\n/, 1)[0];
    console.log(
      `✅ ${relPath}:${block.openingLine} Mermaid block ${blockIndex}: ${firstLine}`,
    );
  }

  return true;
}

function main() {
  const files =
    requestedPaths.length > 0
      ? resolveRequestedFiles(requestedPaths)
      : collectMarkdownFiles(ROOT);

  const npxPath = findNpxBinary();
  const filesToValidate = [];
  let blockCount = 0;

  for (const file of files) {
    const blocks = extractMermaidBlocks(file);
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

  const mmdcCheck = checkMmdcAvailable(npxPath);
  if (!mmdcCheck.ok) {
    console.error(formatMissingMmdcMessage(mmdcCheck.details));
    process.exit(1);
  }

  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-mermaid-"));
  const puppeteerConfigPath = path.join(tempDir, "puppeteer-config.json");
  fs.writeFileSync(
    puppeteerConfigPath,
    JSON.stringify(
      {
        // Avoid a localhost DevTools socket, which restricted runners may deny.
        pipe: true,
        args: ["--no-sandbox", "--disable-setuid-sandbox"],
      },
      null,
      2,
    ),
    "utf8",
  );

  let filesWithBlocks = 0;
  let failures = 0;

  try {
    for (const { file, blocks } of filesToValidate) {
      const relPath = path.relative(ROOT, file).replace(/\\/g, "/");
      filesWithBlocks++;
      for (let i = 0; i < blocks.length; i++) {
        const ok = validateBlock(
          npxPath,
          puppeteerConfigPath,
          file,
          relPath,
          blocks[i],
          i + 1,
          tempDir,
        );
        if (!ok) failures++;
      }
    }
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }

  if (failures > 0) {
    console.error(
      `\n❌ Mermaid validation failed for ${failures} block(s) across ${filesWithBlocks} file(s).`,
    );
    process.exit(1);
  }

  console.log(
    `✅ All ${blockCount} Mermaid block(s) across ${filesWithBlocks} file(s) rendered successfully.`,
  );
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  main();
}

export {
  buildMmdcInvocation,
  buildMmdcVersionInvocation,
  checkMmdcAvailable,
  compactOutput,
  formatMissingMmdcMessage,
};
