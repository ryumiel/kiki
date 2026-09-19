/** Blocking legacy Markdown-link validation plus bounded advisory coverage. */
import childProcess from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { fromMarkdown } from "mdast-util-from-markdown";

const DEFAULT_ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const KNOWN_BROKEN = new Map([]);
const LEGACY_SKIP_DIRS = new Set([
  ".git",
  "node_modules",
  "target",
  "third_party",
  ".sisyphus",
  ".omc",
  "build",
  "build-ninja",
  "notes",
]);

function trackedPaths(root) {
  try {
    return childProcess
      .execFileSync("git", ["ls-files", "-z"], { cwd: root, encoding: "utf8" })
      .split("\0")
      .filter(Boolean);
  } catch (error) {
    return { error: error.message };
  }
}
function legacyMarkdown(root) {
  const found = [];
  function visit(dir) {
    let entries;
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    for (const entry of entries) {
      const file = path.join(dir, entry.name);
      if (entry.isDirectory()) {
        if (
          !LEGACY_SKIP_DIRS.has(entry.name) &&
          path.relative(root, file) !== "docs/archive"
        )
          visit(file);
      } else if (entry.isFile() && entry.name.endsWith(".md"))
        found.push(path.relative(root, file).replaceAll("\\", "/"));
    }
  }
  visit(root);
  return found;
}
function* walk(node) {
  yield node;
  for (const child of node.children ?? []) yield* walk(child);
}
function contained(root, candidate) {
  try {
    const relative = path.relative(
      fs.realpathSync(root),
      fs.realpathSync(candidate),
    );
    return relative === ".." ||
      relative.startsWith(`..${path.sep}`) ||
      path.isAbsolute(relative)
      ? null
      : fs.realpathSync(candidate);
  } catch {
    return null;
  }
}
function splitDestination(url) {
  const hash = url.indexOf("#");
  const query = url.indexOf("?");
  const cut = [hash, query]
    .filter((value) => value >= 0)
    .sort((a, b) => a - b)[0];
  const target = cut === undefined ? url : url.slice(0, cut);
  const fragment =
    hash >= 0 ? url.slice(hash + 1, query > hash ? query : undefined) : "";
  try {
    return {
      target: decodeURIComponent(target),
      fragment: decodeURIComponent(fragment),
    };
  } catch {
    return { target, fragment };
  }
}
function isLocalPath(value) {
  if (!value || /^(?:[a-z][a-z0-9+.-]*:|#|\/|~|\$)/i.test(value)) return false;
  if (/[*?]|<[^>]+>|\{[A-Z_]+\}/.test(value)) return false;
  return (
    value.includes("/") ||
    value.includes("\\") ||
    /\.(?:md|json|rs|ts|tsx|mjs|js|toml|ya?ml|sh|ps1)(?::\d+(?::\d+)?)?$/i.test(
      value,
    )
  );
}
function strictResolve(root, file, target) {
  if (!target) return contained(root, file);
  if (/^[A-Za-z]:[\\/]|^\\\\/.test(target)) return null;
  return contained(
    root,
    path.resolve(path.dirname(file), target.replaceAll("\\", path.sep)),
  );
}
function legacyResolve(root, file, target) {
  const direct = strictResolve(root, file, target);
  if (direct) return { resolved: direct, strict: true };
  const normalized = target.replaceAll("\\", path.sep);
  for (const fallback of [
    path.resolve(root, normalized),
    path.resolve(root, normalized.replace(/^(\.\.\/)+/, "")),
  ]) {
    const resolved = contained(root, fallback);
    if (resolved) return { resolved, strict: false };
  }
  if (
    normalized.startsWith(`..${path.sep}`) &&
    !normalized.startsWith(`..${path.sep}..${path.sep}`)
  ) {
    const resolved = contained(
      root,
      path.resolve(path.dirname(file), normalized.slice(3)),
    );
    if (resolved) return { resolved, strict: false };
  }
  return null;
}
function headingSlugs(file) {
  const headings = new Set();
  for (const line of fs.readFileSync(file, "utf8").split(/\r?\n/)) {
    const match = line.match(/^#{1,6}\s+(.+?)\s*#*\s*$/);
    if (match)
      headings.add(
        match[1]
          .toLowerCase()
          .replace(/[^\w -]/g, "")
          .trim()
          .replace(/\s+/g, "-"),
      );
  }
  return headings;
}
function sentenceException(content, line, column) {
  const source = content.split(/\r?\n/)[line - 1] ?? "";
  const offset = Math.max(0, (column ?? 1) - 1);
  const previous = [...source.slice(0, offset).matchAll(/[.!?](?=\s|$)/g)].at(
    -1,
  );
  const start = previous ? previous.index + 1 : 0;
  const ending = source.slice(offset).match(/[.!?](?=\s|$)/);
  const end = ending ? offset + ending.index : source.length;
  return /\b(?:illustrative|external|absent)\b/i.test(source.slice(start, end));
}
function advisory(list, rel, line, kind, message) {
  list.push(`${rel}:${line} [${kind}] ${message}`);
}

export function analyzeDocPaths(root = DEFAULT_ROOT) {
  const listed = trackedPaths(root);
  if (!Array.isArray(listed))
    return {
      blocking: [],
      advisories: [`[coverage] Git tracked input unavailable: ${listed.error}`],
      checked: 0,
      files: 0,
    };
  const tracked = new Set(listed);
  const markdown = [
    ...new Set([
      ...legacyMarkdown(root),
      ...listed.filter((rel) => rel.endsWith(".md")),
    ]),
  ].filter((rel) => fs.existsSync(path.join(root, rel)));
  const blocking = [];
  const advisories = [];
  let checked = 0;
  for (const rel of markdown) {
    const file = path.join(root, rel);
    const content = fs.readFileSync(file, "utf8");
    const tree = fromMarkdown(content);
    const isTracked = tracked.has(rel);
    const definitions = new Map();
    for (const node of walk(tree))
      if (node.type === "definition" && !definitions.has(node.identifier))
        definitions.set(node.identifier, node.url);
    for (const node of walk(tree)) {
      const line = node.position?.start?.line ?? 1;
      const column = node.position?.start?.column ?? 1;
      let url;
      let kind;
      let legacy = false;
      if (node.type === "link") {
        url = node.url;
        kind = "link";
        legacy = true;
      } else if (isTracked && node.type === "linkReference") {
        url = definitions.get(node.identifier);
        kind = "reference";
      } else if (isTracked && node.type === "inlineCode") {
        url = node.value;
        kind = /docs\/adr\/[\w.-]+\.md(?::\d+(?::\d+)?)?/i.test(url)
          ? "citation"
          : "inline";
      }
      if (!url) continue;
      if (kind === "inline" || kind === "citation")
        url = url.replace(/:\d+(?::\d+)?$/, "");
      const { target, fragment } = splitDestination(url);
      if (/^[a-z][a-z0-9+.-]*:/i.test(target)) continue;
      if (
        !isLocalPath(target) &&
        !(fragment && (kind === "link" || kind === "reference"))
      )
        continue;
      if (
        (kind === "inline" || kind === "citation") &&
        sentenceException(content, line, column)
      )
        continue;
      checked++;
      const found = legacyResolve(root, file, target);
      if (!found) {
        if (legacy && !KNOWN_BROKEN.has(`${rel}:${line}`))
          blocking.push(`${rel}:${line} [link] ${url} → not found`);
        else
          advisory(
            advisories,
            rel,
            line,
            kind,
            `${url} does not resolve inside the repository`,
          );
        continue;
      }
      if (isTracked && !found.strict)
        advisory(
          advisories,
          rel,
          line,
          kind === "link" ? "fallback" : kind,
          `${url} resolves only through legacy fallback`,
        );
      if (!legacy)
        advisory(
          advisories,
          rel,
          line,
          kind,
          `${url} is covered advisory-only`,
        );
      if (
        isTracked &&
        fragment &&
        fs.statSync(found.resolved).isFile() &&
        found.resolved.endsWith(".md") &&
        !headingSlugs(found.resolved).has(fragment.toLowerCase())
      )
        advisory(
          advisories,
          rel,
          line,
          "fragment",
          `#${fragment} does not match a recognizable heading`,
        );
    }
  }
  // Markdown AST nodes cover Markdown files. Other tracked text gets only the
  // bounded inline-path family; binary bytes are intentionally excluded.
  for (const rel of listed.filter((candidate) => !candidate.endsWith(".md"))) {
    const file = path.join(root, rel);
    if (!fs.existsSync(file) || fs.statSync(file).isDirectory()) continue;
    let content;
    try {
      content = fs.readFileSync(file, "utf8");
    } catch {
      continue;
    }
    if (content.includes("\0")) continue;
    for (const match of content.matchAll(/`([^`\n]+)`/g)) {
      let url = match[1].replace(/:\d+(?::\d+)?$/, "");
      if (!isLocalPath(url)) continue;
      const line = content.slice(0, match.index).split(/\r?\n/).length;
      const column =
        match.index -
        Math.max(content.lastIndexOf("\n", match.index - 1), -1) +
        1;
      if (sentenceException(content, line, column)) continue;
      checked++;
      const found = legacyResolve(root, file, url);
      const kind = /docs\/adr\/[\w.-]+\.md/i.test(url) ? "citation" : "inline";
      if (!found)
        advisory(
          advisories,
          rel,
          line,
          kind,
          `${url} does not resolve inside the repository`,
        );
      else {
        if (!found.strict)
          advisory(
            advisories,
            rel,
            line,
            kind,
            `${url} resolves only through legacy fallback`,
          );
        advisory(
          advisories,
          rel,
          line,
          kind,
          `${url} is covered advisory-only`,
        );
      }
    }
  }
  return { blocking, advisories, checked, files: markdown.length };
}
function parseArgs(argv) {
  const options = { root: DEFAULT_ROOT, verbose: false };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === "--root") options.root = argv[++i];
    else if (argv[i] === "--verbose") options.verbose = true;
    else throw new Error(`Unknown argument: ${argv[i]}`);
  }
  return options;
}
function main() {
  let options;
  try {
    options = parseArgs(process.argv.slice(2));
  } catch (error) {
    console.error(error.message);
    process.exit(2);
  }
  const result = analyzeDocPaths(path.resolve(options.root));
  for (const error of result.blocking) console.log(`❌ ${error}`);
  const displayedAdvisories = options.verbose
    ? result.advisories
    : result.advisories.slice(0, 100);
  for (const item of displayedAdvisories) console.log(`⚠️  ADVISORY ${item}`);
  if (result.advisories.length > displayedAdvisories.length) {
    console.log(
      `⚠️  ADVISORY ${result.advisories.length - displayedAdvisories.length} additional advisory finding(s) suppressed; rerun with --verbose to inspect all.`,
    );
  }
  console.log();
  if (result.blocking.length) {
    console.log(
      `❌ ${result.blocking.length} broken legacy path(s) found out of ${result.checked} checked.`,
    );
    process.exit(1);
  }
  console.log(
    `✅ All ${result.checked} legacy path references verified across ${result.files} tracked Markdown files.`,
  );
}
if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
)
  main();
