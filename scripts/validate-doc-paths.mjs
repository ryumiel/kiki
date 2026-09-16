/**
 * validate-doc-paths.mjs
 *
 * Scans all .md files in the repo and validates that local file/directory path
 * references actually exist on disk. Catches broken links and stale references.
 *
 * Validates:
 *   - Markdown links: [text](relative/path.md)
 *
 * Inline code paths (`src/some/file.rs`) are intentionally not validated; see the
 * note in the reference extractor below.
 *
 * Usage:
 *   node scripts/validate-doc-paths.mjs [--verbose]
 */
import fs from "node:fs";
import path from "node:path";

const ROOT = path.resolve(import.meta.dirname, "..");
const verbose = process.argv.includes("--verbose");

// Known broken links that are tracked issues, not false positives.
// Format: "relative/file.md:lineNumber" → reason
// Remove entries as they get fixed.
const KNOWN_BROKEN = new Map([]);

// ── Markdown file collection ─────────────────────────────────────────────────

const EXCLUDE_DIRS = new Set([
  "node_modules",
  "third_party",
  "target",
  ".git",
  ".sisyphus",
  ".omc",
  "notes",
  "build",
  "build-ninja",
]);

/** Recursively collect .md files, skipping excluded dirs. */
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

// ── Path extraction helpers ──────────────────────────────────────────────────

/** Track fenced code block regions. */
function buildCodeBlockMap(lines) {
  const inBlock = new Array(lines.length).fill(false);
  let inside = false;
  for (let i = 0; i < lines.length; i++) {
    if (/^\s*```/.test(lines[i])) {
      if (inside) {
        inBlock[i] = true;
        inside = false;
      } else {
        inside = true;
        inBlock[i] = true;
      }
      continue;
    }
    inBlock[i] = inside;
  }
  return inBlock;
}

/** Should this reference be skipped entirely? */
function shouldSkip(ref) {
  if (!ref || ref.trim().length === 0) return true;

  // URLs and protocols
  if (/^https?:\/\//i.test(ref)) return true;
  if (/^wss?:\/\//i.test(ref)) return true;
  if (/^ftp:\/\//i.test(ref)) return true;
  if (/^mailto:/i.test(ref)) return true;

  // Pure anchors
  if (ref.startsWith("#")) return true;

  // Absolute paths
  if (ref.startsWith("/")) return true;

  // JSON schema $refs
  if (/\.json#/.test(ref)) return true;

  // Shell variables, env refs, tilde paths
  if (/^\$/.test(ref)) return true;
  if (/\{[A-Z_]+\}/.test(ref)) return true;
  if (ref.startsWith("~")) return true;

  // Spaces in the path part = likely a command, not a path
  const pathPart = ref.split("#")[0];
  if (/\s/.test(pathPart)) return true;

  // Glob/wildcard patterns
  if (/[*?]/.test(pathPart)) return true;

  // Template placeholders like <module>/README.md
  if (/<[^>]+>/.test(pathPart)) return true;

  // Version strings or IP addresses
  if (/^\d+\.\d+\.\d+/.test(ref)) return true;

  // Must contain a slash or file extension to be a path
  if (
    !pathPart.includes("/") &&
    !pathPart.includes("\\") &&
    !/\.\w+$/.test(pathPart)
  ) {
    return true;
  }

  return false;
}

/**
 * Extract path references from a markdown file.
 * Returns [{ ref, rawRef, line, type }]
 */
function extractPathRefs(filePath) {
  const content = fs.readFileSync(filePath, "utf8");
  const lines = content.split("\n");
  const inCodeBlock = buildCodeBlockMap(lines);
  const refs = [];

  for (let i = 0; i < lines.length; i++) {
    if (inCodeBlock[i]) continue;

    const line = lines[i];

    // Markdown links: [text](path)
    const linkRe = /\[(?:[^\]]*)\]\(([^)]+)\)/g;
    let m;
    m = linkRe.exec(line);
    while (m !== null) {
      const rawRef = m[1].trim();
      const ref = rawRef.split("#")[0];
      if (ref && !shouldSkip(rawRef)) {
        refs.push({ ref, rawRef, line: i + 1, type: "link" });
      }
      m = linkRe.exec(line);
    }

    // NOTE: Inline code (`backtick`) path references are intentionally NOT
    // validated here. Many design docs and planning documents reference
    // file paths that are aspirational, external (OpenKneeboard), or use
    // short contextual paths. Validating them produces too many false
    // positives. URL validators like lychee handle external links; this
    // script focuses on navigable markdown links.
  }

  return refs;
}

// ── Resolution ───────────────────────────────────────────────────────────────

/**
 * Try to resolve a path reference with multiple strategies:
 *   1. Standard: resolve relative to the file's directory.
 *   2. Root-relative: resolve relative to the repo root.
 *   3. Stripped: strip leading `../` segments and try from root.
 *      Catches links like `../../docs/foo.md` from deeply nested dirs
 *      where the relative depth is wrong but the target path is correct.
 */
function resolvePath(ref, fileDir) {
  // Strategy 1: relative to file directory
  const fromFile = path.resolve(fileDir, ref);
  if (fs.existsSync(fromFile) && fromFile.startsWith(ROOT)) {
    return fromFile;
  }

  // Strategy 2: relative to repo root
  const fromRoot = path.resolve(ROOT, ref);
  if (fs.existsSync(fromRoot) && fromRoot.startsWith(ROOT)) {
    return fromRoot;
  }

  // Strategy 3: strip leading ../ and try from root
  // e.g. "../../docs/ipc/core-rio.md" → "docs/ipc/core-rio.md"
  const stripped = ref.replace(/^(\.\.\/)+/, "");
  if (stripped !== ref) {
    const fromRootStripped = path.resolve(ROOT, stripped);
    if (fs.existsSync(fromRootStripped) && fromRootStripped.startsWith(ROOT)) {
      return fromRootStripped;
    }
  }

  // Strategy 4: for ../sibling/ patterns, try sibling relative to file dir
  // e.g. from docs/foo.md, "../ipc/bar.md" might mean "ipc/bar.md" (same parent)
  if (ref.startsWith("../") && !ref.startsWith("../../")) {
    const siblingRef = ref.slice(3); // strip single ../
    const fromSameDir = path.resolve(fileDir, siblingRef);
    if (fs.existsSync(fromSameDir) && fromSameDir.startsWith(ROOT)) {
      return fromSameDir;
    }
  }

  return null;
}

// ── Main ─────────────────────────────────────────────────────────────────────

function main() {
  const mdFiles = collectMarkdownFiles(ROOT);

  let errors = 0;
  let checked = 0;
  let skipped = 0;

  for (const file of mdFiles) {
    const rel = path.relative(ROOT, file).replace(/\\/g, "/");
    const fileDir = path.dirname(file);
    const refs = extractPathRefs(file);

    for (const { ref, rawRef, line, type } of refs) {
      // Safety: skip refs that would resolve outside repo
      const tentative = path.resolve(fileDir, ref);
      if (!tentative.startsWith(ROOT)) {
        // Also check root-relative for code refs
        if (type === "code") {
          const fromRoot = path.resolve(ROOT, ref);
          if (!fromRoot.startsWith(ROOT)) {
            skipped++;
            continue;
          }
        } else {
          skipped++;
          continue;
        }
      }

      checked++;
      const resolved = resolvePath(ref, fileDir);

      const knownKey = `${rel}:${line}`;
      if (resolved) {
        if (verbose) {
          console.log(`  ✅ ${rel}:${line} [${type}] ${rawRef}`);
        }
      } else if (KNOWN_BROKEN.has(knownKey)) {
        if (verbose) {
          console.log(
            `  ⚠️  ${rel}:${line} [${type}] ${rawRef} → known issue: ${KNOWN_BROKEN.get(knownKey)}`,
          );
        }
      } else {
        errors++;
        console.log(`❌ ${rel}:${line} [${type}] ${rawRef} → not found`);
        if (verbose) {
          const tried = path.relative(ROOT, tentative).replace(/\\/g, "/");
          console.log(
            `   tried: ${tried}` +
              (type === "code" ? `, ${ref} (from root)` : ""),
          );
        }
      }
    }
  }

  console.log();
  if (errors > 0) {
    console.log(`❌ ${errors} broken path(s) found out of ${checked} checked.`);
    process.exit(1);
  } else {
    console.log(
      `✅ All ${checked} path references verified across ${mdFiles.length} files.${
        skipped ? ` (${skipped} external paths skipped)` : ""
      }`,
    );
    process.exit(0);
  }
}

main();
