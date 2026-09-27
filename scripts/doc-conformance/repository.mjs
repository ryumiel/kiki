import childProcess from "node:child_process";
import fs from "node:fs";
import path from "node:path";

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

export function toRepoPath(root, fullPath) {
  return path.relative(root, fullPath).replace(/\\/g, "/");
}

export function sourceEligibility(root, rel) {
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

export function readRepositorySource(root, rel) {
  const source = sourceEligibility(root, rel);
  if (!source.file) return source;
  try {
    return { file: source.file, content: fs.readFileSync(source.file, "utf8") };
  } catch {
    return { reason: "source is unreadable" };
  }
}

export function optionalRepositorySourceEligibility(root, rel) {
  const source = sourceEligibility(root, rel);
  if (!source.file) {
    if (source.reason === "source is missing from the working tree")
      return { absent: true };
    return source;
  }
  return source;
}

export function readOptionalRepositorySource(root, rel) {
  const source = optionalRepositorySourceEligibility(root, rel);
  if (!source.file) return source;
  try {
    return { file: source.file, content: fs.readFileSync(source.file, "utf8") };
  } catch {
    return { reason: "source is unreadable" };
  }
}

export function sourceIncomplete(rel, reason) {
  return finding(
    "source_incomplete",
    rel,
    1,
    `repository source coverage is incomplete: ${reason}`,
    "Restore a contained regular source before relying on this check.",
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

export function collectTrackedMarkdownFiles(root) {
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

export function collectTrackedFiles(root, fallbackFiles) {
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

// Resolve an existing physical target only when it remains inside the repository.
export function containedRealPath(realRoot, absolute) {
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

export function isContainedDirectory(root, relPath) {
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

export function finding(rule, file, line, message, context) {
  return { rule, severity: "advisory", file, line, message, context };
}
