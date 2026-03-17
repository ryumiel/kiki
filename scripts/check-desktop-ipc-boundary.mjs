/**
 * check-desktop-ipc-boundary.mjs
 *
 * CI lint rule: ensure no raw invoke() calls exist in .tsx/.ts files outside
 * desktop/src/core/. Prevents regressions where Tauri invoke() calls bypass
 * the typed desktop IPC modules.
 *
 * Usage:
 *   node scripts/check-desktop-ipc-boundary.mjs [--verbose]
 */
import fs from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");
const LAUNCHER_SRC = path.join(ROOT, "desktop", "src");
const verbose = process.argv.includes("--verbose");

/** Recursively collect files matching extensions under a directory. */
function collectFiles(dir, extensions) {
  const results = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir.toString(), entry.name);
    if (entry.isDirectory()) {
      results.push(...collectFiles(full, extensions));
    } else if (extensions.some((ext) => entry.name.endsWith(ext))) {
      results.push(full);
    }
  }
  return results;
}

/** Check if a path segment should be skipped. */
function shouldSkip(relPath) {
  const normalized = relPath.replace(/\\/g, "/");
  if (normalized.startsWith("core/") || normalized.includes("/core/"))
    return true;
  if (normalized.includes("__tests__")) return true;
  return false;
}

// ── Main ────────────────────────────────────────────────────────────────────

const files = collectFiles(LAUNCHER_SRC, [".ts", ".tsx"]);
let violations = 0;

for (const file of files) {
  const relPath = path.relative(LAUNCHER_SRC, file);
  if (shouldSkip(relPath)) continue;

  const lines = fs.readFileSync(file, "utf-8").split("\n");
  const hits = [];

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    // Skip comments
    if (/^\s*\/\//.test(line)) continue;
    if (/^\s*\*/.test(line)) continue;
    // Match invoke( calls (from @tauri-apps/api/core)
    if (/\binvoke\s*[<(]/.test(line)) {
      hits.push({ lineNum: i + 1, text: line.trimStart() });
    }
  }

  if (hits.length > 0) {
    const displayPath = path.relative(ROOT, file).replace(/\\/g, "/");
    console.error(`ERROR: invoke() found in ${displayPath}:`);
    for (const hit of hits) {
      console.error(`  ${hit.lineNum}: ${hit.text}`);
    }
    violations++;
  }
}

if (violations > 0) {
  console.error(
    `\nFAILED: ${violations} file(s) contain invoke() calls outside desktop/src/core/`,
  );
  console.error(
    "Migrate these calls to use the typed API modules in desktop/src/core/",
  );
  process.exit(1);
}

if (verbose) {
  console.log(`Checked ${files.length} files`);
}
console.log("OK: No invoke() calls found outside desktop/src/core/");
process.exit(0);
