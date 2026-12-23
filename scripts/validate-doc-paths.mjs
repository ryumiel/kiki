/** Blocking legacy Markdown-link validation plus bounded advisory coverage. */
import childProcess from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import GithubSlugger from "github-slugger";
import { markdownTree, walkMarkdownTree } from "./doc-markdown-utils.mjs";

const DEFAULT_ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "..",
);
const KNOWN_BROKEN = new Map([]);
const LEGACY_SKIP_DIRS = new Set([
  ".kiki-dev",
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
      .execFileSync("git", ["ls-files", "-s", "-z"], {
        cwd: root,
        encoding: "utf8",
      })
      .split("\0")
      .filter(Boolean)
      .map((entry) => {
        const separator = entry.indexOf("\t");
        const mode = entry.slice(0, separator).split(" ")[0];
        return mode === "160000" ? null : entry.slice(separator + 1);
      })
      .filter(Boolean);
  } catch (error) {
    return { error: error.message };
  }
}
function legacyMarkdown(root, tracked) {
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
        const relative = path.relative(root, file).replaceAll("\\", "/");
        if (!LEGACY_SKIP_DIRS.has(entry.name) && relative !== "docs/archive")
          visit(file);
      } else if (entry.isFile() && entry.name.endsWith(".md"))
        found.push(path.relative(root, file).replaceAll("\\", "/"));
    }
  }
  visit(root);
  if (!tracked) return found;
  const drafts = found.filter(
    (rel) => rel.split("/").includes(".ephemeral") && !tracked.has(rel),
  );
  if (!drafts.length) return found;

  // Only a successful lookup can exclude inputs. Discard partial output on error.
  const lookup = childProcess.spawnSync(
    "git",
    ["check-ignore", "--stdin", "-z"],
    {
      cwd: root,
      encoding: "utf8",
      input: `${drafts.join("\0")}\0`,
    },
  );
  if (lookup.error || lookup.status !== 0) return found;
  const ignored = new Set(lookup.stdout.split("\0"));
  return found.filter((rel) => !ignored.has(rel));
}
function legacyEligible(ref) {
  if (!ref || ref.trim().length === 0) return false;
  if (
    /^(?:https?|wss?|ftp):\/\//i.test(ref) ||
    /^mailto:/i.test(ref) ||
    ref.startsWith("#") ||
    ref.startsWith("/") ||
    /\.json#/.test(ref)
  )
    return false;
  if (/^\$/.test(ref) || /\{[A-Z_]+\}/.test(ref) || ref.startsWith("~"))
    return false;
  const target = ref.split("#")[0];
  if (
    /\s/.test(target) ||
    /[*?]/.test(target) ||
    /<[^>]+>/.test(target) ||
    /^\d+\.\d+\.\d+/.test(ref)
  )
    return false;
  return target.includes("/") || target.includes("\\") || /\.\w+$/.test(target);
}
const walk = walkMarkdownTree;
function contained(root, candidate) {
  try {
    const resolved = fs.realpathSync(candidate);
    const relative = path.relative(fs.realpathSync(root), resolved);
    return relative === ".." ||
      relative.startsWith(`..${path.sep}`) ||
      path.isAbsolute(relative)
      ? null
      : resolved;
  } catch {
    return null;
  }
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
  const real = contained(root, file);
  if (!real) return { reason: "source escapes repository containment" };
  return { file };
}
function splitDestination(url) {
  const hash = url.indexOf("#");
  const beforeFragment = hash >= 0 ? url.slice(0, hash) : url;
  const query = beforeFragment.indexOf("?");
  const target = query >= 0 ? beforeFragment.slice(0, query) : beforeFragment;
  const fragment = hash >= 0 ? url.slice(hash + 1) : "";
  const decode = (component) => {
    try {
      return decodeURIComponent(component);
    } catch {
      return component;
    }
  };
  return { target: decode(target), fragment: decode(fragment) };
}
function isLocalDestination(value) {
  if (!value || /^(?:[a-z][a-z0-9+.-]*:|#|\/|~|\$)/i.test(value)) return false;
  return !/[*?]|<[^>]+>|\{[A-Z_]+\}/.test(value);
}
function isSingleSlashDestination(value) {
  return value.startsWith("/") && !value.startsWith("//");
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
// Keep the old blocking resolver separate from advisory normalization. The
// existing gate uses platform-native `path.resolve` forms, including its
// root-relative and stripped fallbacks. AST extraction defines its candidates.
function originalLegacyResolve(root, file, target) {
  const existsBelowRoot = (candidate) =>
    fs.existsSync(candidate) && candidate.startsWith(root) ? candidate : null;
  const fromFile = existsBelowRoot(path.resolve(path.dirname(file), target));
  if (fromFile) return fromFile;
  const fromRoot = existsBelowRoot(path.resolve(root, target));
  if (fromRoot) return fromRoot;
  const stripped = target.replace(/^(\.\.\/)+/, "");
  if (stripped !== target) {
    const fromRootStripped = existsBelowRoot(path.resolve(root, stripped));
    if (fromRootStripped) return fromRootStripped;
  }
  if (target.startsWith("../") && !target.startsWith("../../"))
    return existsBelowRoot(path.resolve(path.dirname(file), target.slice(3)));
  return null;
}
function headingSlugs(file) {
  const content = fs.readFileSync(file, "utf8");
  const headings = new Set();
  const slugger = new GithubSlugger();
  let hasRawHtml = false;
  for (const node of walk(markdownTree(content))) {
    if (node.type === "html") hasRawHtml = true;
    if (node.type !== "heading") continue;
    const text = [...walk(node)]
      .filter((child) => child.type === "text" || child.type === "inlineCode")
      .map((child) => child.value)
      .join("");
    headings.add(slugger.slug(text));
  }
  return { headings, hasRawHtml };
}
function advisory(list, rel, line, kind, message) {
  list.push(`${rel}:${line} [${kind}] ${message}`);
}

export function analyzeDocPaths(root = DEFAULT_ROOT) {
  const headingsByFile = new Map();
  const listed = trackedPaths(root);
  const blocking = [];
  const advisories = Array.isArray(listed)
    ? []
    : [`[coverage] Git tracked input unavailable: ${listed.error}`];
  let checked = 0;
  const tracked = new Set(Array.isArray(listed) ? listed : []);
  for (const rel of [...tracked].filter((value) => value.endsWith(".md"))) {
    const source = sourceEligibility(root, rel);
    if (
      !source.file &&
      source.reason === "source is missing from the working tree"
    )
      advisories.push(
        `${rel}:1 [coverage] incomplete coverage: tracked input is missing from the working tree`,
      );
  }
  const legacyFiles = new Set(
    legacyMarkdown(root, Array.isArray(listed) ? tracked : null),
  );
  const markdown = [
    ...new Set([
      ...legacyFiles,
      ...[...tracked].filter((rel) => rel.endsWith(".md")),
    ]),
  ];
  for (const rel of markdown) {
    const source = sourceEligibility(root, rel);
    if (!source.file) {
      if (
        tracked.has(rel) &&
        source.reason !== "source is missing from the working tree"
      )
        advisories.push(
          `${rel}:1 [coverage] incomplete coverage: tracked Markdown input is unreadable (${source.reason})`,
        );
      continue;
    }
    const file = source.file;
    let content;
    try {
      content = fs.readFileSync(file, "utf8");
    } catch {
      if (tracked.has(rel))
        advisories.push(
          `${rel}:1 [coverage] incomplete coverage: tracked Markdown input is unreadable`,
        );
      continue;
    }
    const tree = markdownTree(content);
    const isTracked = tracked.has(rel);
    for (const candidate of legacyFiles.has(rel)
      ? [...walk(tree)]
          .filter((node) => node.type === "link" && legacyEligible(node.url))
          .map((node) => ({ url: node.url, line: node.position.start.line }))
      : []) {
      const target = candidate.url.split("#")[0];
      // The legacy validator skipped Markdown links whose containing-file
      // resolution leaves the repository before considering its fallbacks.
      // Preserve that exclusion independently of advisory containment checks.
      if (!path.resolve(path.dirname(file), target).startsWith(root)) continue;
      if (
        !originalLegacyResolve(root, file, target) &&
        !KNOWN_BROKEN.has(`${rel}:${candidate.line}`)
      )
        blocking.push(
          `${rel}:${candidate.line} [link] ${candidate.url} → not found`,
        );
    }
    const definitions = new Map();
    for (const node of walk(tree))
      if (node.type === "definition" && !definitions.has(node.identifier))
        definitions.set(node.identifier, node.url);
    for (const node of walk(tree)) {
      const line = node.position?.start?.line ?? 1;
      let url;
      let kind;
      if (node.type === "link") {
        url = node.url;
        kind = "link";
      } else if (isTracked && node.type === "linkReference") {
        url = definitions.get(node.identifier);
        kind = "reference";
      } else if (isTracked && ["image", "imageReference"].includes(node.type)) {
        url =
          node.type === "image" ? node.url : definitions.get(node.identifier);
        kind = "image";
      }
      if (!url) continue;
      const { target, fragment } = splitDestination(url);
      if (/^[a-z][a-z0-9+.-]*:/i.test(target)) continue;
      const actualDestination =
        (kind === "link" || kind === "reference" || kind === "image") &&
        (isLocalDestination(target) ||
          isSingleSlashDestination(target) ||
          (!target && Boolean(fragment)));
      if (!actualDestination) continue;
      checked++;
      if (isSingleSlashDestination(target)) {
        advisory(
          advisories,
          rel,
          line,
          kind,
          `${url} does not resolve inside the repository`,
        );
        continue;
      }
      const found = legacyResolve(root, file, target);
      if (!found) {
        advisory(
          advisories,
          rel,
          line,
          kind,
          `${url} does not resolve inside the repository`,
        );
        continue;
      }
      if (kind === "image") {
        let regular = false;
        try {
          regular = fs.statSync(found.resolved).isFile();
        } catch {
          // Unavailable image targets cannot be validated as regular files.
        }
        if (!regular) {
          advisory(
            advisories,
            rel,
            line,
            kind,
            `${url} does not resolve to a regular file`,
          );
          continue;
        }
      }
      if (isTracked && !found.strict)
        advisory(
          advisories,
          rel,
          line,
          kind === "link" ? "fallback" : kind,
          `${url} resolves only through legacy fallback`,
        );
      if (isTracked && fragment && kind !== "image") {
        let fragmentTarget = found.resolved;
        try {
          let fragmentMetadata = fs.statSync(fragmentTarget);
          if (fragmentMetadata.isDirectory()) {
            const readme = contained(
              root,
              path.join(fragmentTarget, "README.md"),
            );
            const readmeMetadata = readme && fs.statSync(readme);
            if (!readmeMetadata?.isFile()) {
              advisory(
                advisories,
                rel,
                line,
                "coverage",
                `#${fragment} directory README target is unavailable and requires manual review`,
              );
              continue;
            }
            fragmentTarget = readme;
            fragmentMetadata = readmeMetadata;
          }
          if (!fragmentMetadata.isFile()) {
            advisory(
              advisories,
              rel,
              line,
              "coverage",
              `#${fragment} target is unreadable and requires manual review`,
            );
            continue;
          }
        } catch {
          advisory(
            advisories,
            rel,
            line,
            "coverage",
            `#${fragment} target is unreadable and requires manual review`,
          );
          continue;
        }
        if (
          fragmentTarget.endsWith(".md") &&
          !(() => {
            try {
              let targetHeadings = headingsByFile.get(fragmentTarget);
              if (!targetHeadings) {
                targetHeadings = headingSlugs(fragmentTarget);
                headingsByFile.set(fragmentTarget, targetHeadings);
              }
              if (targetHeadings.headings.has(fragment)) return true;
              if (targetHeadings.hasRawHtml) {
                advisory(
                  advisories,
                  rel,
                  line,
                  "coverage",
                  `#${fragment} target contains raw HTML and requires manual review`,
                );
                return true;
              }
              return false;
            } catch {
              advisory(
                advisories,
                rel,
                line,
                "coverage",
                `#${fragment} target is unreadable and requires manual review`,
              );
              return true;
            }
          })()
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
  const explicitKinds = new Set([
    "link",
    "reference",
    "image",
    "fragment",
    "fallback",
  ]);
  const ordered = result.advisories
    .map((text) => {
      const kind = text.match(/:\d+ \[([a-z]+)\] /)?.[1] ?? "coverage";
      return {
        text,
        kind,
        tier: explicitKinds.has(kind) ? 0 : 1,
      };
    })
    .sort((a, b) => a.tier - b.tier);
  const displayedAdvisories = options.verbose ? ordered : ordered.slice(0, 100);
  for (const item of displayedAdvisories)
    console.log(`⚠️  ADVISORY ${item.text}`);
  const counts = new Map();
  for (const [index, item] of ordered.entries()) {
    const count = counts.get(item.kind) ?? { total: 0, shown: 0 };
    count.total++;
    if (index < displayedAdvisories.length) count.shown++;
    counts.set(item.kind, count);
  }
  for (const [kind, { total, shown }] of counts)
    console.log(
      `Advisory ${kind}: ${total} total, ${shown} shown, ${total - shown} omitted.`,
    );
  if (ordered.length > displayedAdvisories.length) {
    console.log(
      `⚠️  ADVISORY ${ordered.length - displayedAdvisories.length} additional advisory finding(s) suppressed; rerun with --verbose to inspect all.`,
    );
  }
  console.log();
  console.log(
    `Advisory candidates checked: ${result.checked}; Markdown inputs: ${result.files}; advisory findings: ${result.advisories.length}.`,
  );
  if (result.blocking.length) {
    console.log(`❌ ${result.blocking.length} broken legacy path(s) found.`);
    process.exit(1);
  }
  console.log("✅ Legacy unresolved-link gate passed.");
}
if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
)
  main();
