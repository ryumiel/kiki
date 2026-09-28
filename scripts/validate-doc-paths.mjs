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
        const relative = path.relative(root, file).replaceAll("\\", "/");
        if (!LEGACY_SKIP_DIRS.has(entry.name) && relative !== "docs/archive")
          visit(file);
      } else if (entry.isFile() && entry.name.endsWith(".md"))
        found.push(path.relative(root, file).replaceAll("\\", "/"));
    }
  }
  visit(root);
  return found;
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
function legacyLinkCandidates(content) {
  const lines = content.split("\n");
  let fenced = false;
  const candidates = [];
  for (let index = 0; index < lines.length; index++) {
    if (/^\s*```/.test(lines[index])) {
      fenced = !fenced;
      continue;
    }
    if (fenced) continue;
    for (const match of lines[index].matchAll(/\[(?:[^\]]*)\]\(([^)]+)\)/g)) {
      const raw = match[1].trim();
      if (legacyEligible(raw)) candidates.push({ url: raw, line: index + 1 });
    }
  }
  return candidates;
}
const walk = walkMarkdownTree;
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
function isLocalPath(value) {
  if (value.includes("${")) return false;
  if (!value || /^(?:[a-z][a-z0-9+.-]*:|#|\/|~|\$)/i.test(value)) return false;
  if (/[*?]|<[^>]+>|\{[A-Z_]+\}/.test(value)) return false;
  // Inline code is ambiguous: cover standalone filename tokens, not calls,
  // expressions, package selectors, or paths requiring quoting/evaluation.
  const token = value.replace(/:\d+(?::\d+)?$/, "");
  if (!/^[\p{L}\p{M}\p{N}._/\\%#-]+$/u.test(token)) return false;
  const pathname = token.split("#", 1)[0];
  return (
    pathname.includes("/") ||
    pathname.includes("\\") ||
    /\.(?:md|json|rs|ts|tsx|mjs|js|toml|ya?ml|sh|ps1)$/i.test(pathname)
  );
}
function isLocalDestination(value) {
  if (!value || /^(?:[a-z][a-z0-9+.-]*:|#|\/|~|\$)/i.test(value)) return false;
  return !/[*?]|<[^>]+>|\{[A-Z_]+\}/.test(value);
}
function isSingleSlashDestination(value) {
  return value.startsWith("/") && !value.startsWith("//");
}
function isRecognizableCommand(value) {
  const [command, ...arguments_] = value.trim().split(/\s+/);
  return (
    arguments_.length > 0 &&
    new Set([
      "bash",
      "cargo",
      "curl",
      "git",
      "node",
      "npm",
      "npx",
      "powershell",
      "pwsh",
      "sh",
    ]).has(command)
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
// Keep the old blocking resolver separate from advisory normalization. The
// legacy validator deliberately used platform-native `path.resolve` forms,
// including its root-relative and stripped fallbacks; new syntax coverage must
// not make a previously failing legacy candidate pass.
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
// Literal repository-root ADR tokens only; this is not a source-language parser.
function adrCitations(source) {
  return [
    ...source.matchAll(
      /(?<![\p{L}\p{N}\p{M}_/\\.$%:+-])docs\/adr\/[A-Za-z0-9_-]+\.md(?::\d+(?::\d+)?)?(?=$|[\s,;!?"'`)>\]]|\.(?=\s|$))/gu,
    ),
  ];
}
function isAdrCitation(value) {
  const matches = adrCitations(value);
  return matches.length === 1 && matches[0][0] === value;
}
const exceptionWords = new Set(["illustrative", "external", "absent"]);
const wordSegments = new Intl.Segmenter("en", { granularity: "word" });

function sentenceExceptionIn(source, offset) {
  // AST offsets preserve the surrounding prose while keeping path spelling,
  // code, HTML, and link labels out of exception-marker interpretation.
  const prose = source.split("").map(() => " ");
  const candidates = [];
  function visit(node) {
    const start = node.position?.start.offset;
    const end = node.position?.end.offset;
    if (node.type === "text") {
      for (let index = start; index < end; index++)
        prose[index] = source[index];
      for (const match of adrCitations(source.slice(start, end))) {
        const citationStart = start + match.index;
        candidates.push(citationStart);
        prose.fill(" ", citationStart, citationStart + match[0].length);
      }
    } else if (node.type === "inlineCode") {
      const target = node.value.replace(/:\d+(?::\d+)?$/, "");
      if (isLocalPath(target) && !isRecognizableCommand(target))
        candidates.push(start);
    } else if (
      [
        "link",
        "linkReference",
        "image",
        "imageReference",
        "html",
        "code",
      ].includes(node.type)
    ) {
      // A second reference makes the prose association ambiguous, even when
      // its label or URL contains an exception word.
      if (node.type !== "html" && node.type !== "code") candidates.push(start);
    } else {
      for (const child of node.children ?? []) visit(child);
    }
  }
  visit(markdownTree(source));
  let start = 0;
  let end = prose.length;
  for (let index = 0; index < prose.length; index++) {
    if (
      !".!?".includes(prose[index]) ||
      (index + 1 < prose.length && prose[index + 1].trim() !== "")
    )
      continue;
    if (index < offset) start = index + 1;
    else {
      end = index + 1;
      break;
    }
  }
  const references = candidates.filter(
    (candidate) => start <= candidate && candidate < end,
  );
  if (references.length !== 1 || references[0] !== offset) return false;
  return [...wordSegments.segment(prose.slice(start, end).join(""))].some(
    ({ segment, isWordLike }) =>
      isWordLike && exceptionWords.has(segment.toLowerCase()),
  );
}
function sentenceException(content, position, paragraphRanges) {
  if (paragraphRanges) {
    const offset = position?.start?.offset;
    const paragraph = paragraphRanges.find(
      (range) =>
        offset !== undefined && range.start <= offset && offset <= range.end,
    );
    if (!paragraph) return false;
    return sentenceExceptionIn(
      content.slice(paragraph.start, paragraph.end),
      offset - paragraph.start,
    );
  }
  const { line, column } = position;
  const lines = content.split(/\r?\n/);
  const lineIndex = Math.max(0, line - 1);
  const isListEntry = (value) =>
    /^\s*(?:>\s*)?(?:[-*+]\s+|\d+[.)]\s+)/.test(value);
  const listPrefix = (value) =>
    value.match(/^(\s*(?:>\s*)?)(?:[-*+]\s+|\d+[.)]\s+)/)?.[0];
  const isSectionBoundary = (value) =>
    /^\s{0,3}#{1,6}(?:\s|$)/.test(value) || /^\s{0,3}(?:=+|-+)\s*$/.test(value);
  const isNestedBoundary = (value) =>
    /^\s*(?:#{1,6}(?:\s|$)|```|~~~)/.test(value);
  const isBoundary = (value) =>
    value.trim() === "" ||
    /^(?:\s{0,3}#{1,6}(?:\s|$)|\s{0,3}(?:=+|-+)\s*$|\s*```|\s*~~~|\s*(?:>\s*)?(?:[-*+]\s+|\d+[.)]\s+)| {4,})/.test(
      value,
    );
  if (isSectionBoundary(lines[lineIndex]))
    return sentenceExceptionIn(
      lines[lineIndex],
      Math.max(0, (column ?? 1) - 1),
    );
  const isListContinuation = (value, prefix) =>
    value.trim() !== "" &&
    !isListEntry(value) &&
    !isNestedBoundary(value) &&
    value.startsWith(" ".repeat(prefix.length)) &&
    !value.startsWith(" ".repeat(prefix.length + 4));
  const containingList = () => {
    const currentPrefix = listPrefix(lines[lineIndex]);
    if (currentPrefix) return { line: lineIndex, prefix: currentPrefix };
    for (let start = lineIndex - 1; start >= 0; start--) {
      const prefix = listPrefix(lines[start]);
      if (prefix) {
        for (
          let continuation = start + 1;
          continuation <= lineIndex;
          continuation++
        )
          if (!isListContinuation(lines[continuation], prefix)) return null;
        return { line: start, prefix };
      }
      if (
        lines[start].trim() === "" ||
        isSectionBoundary(lines[start]) ||
        isNestedBoundary(lines[start])
      )
        return null;
    }
    return null;
  };
  const listContext = containingList();
  if (/^ {4,}/.test(lines[lineIndex]) && !listContext)
    return sentenceExceptionIn(
      lines[lineIndex],
      Math.max(0, (column ?? 1) - 1),
    );
  let startLine = listContext?.line ?? lineIndex;
  if (!listContext && !isSectionBoundary(lines[lineIndex])) {
    while (startLine > 0 && !isBoundary(lines[startLine - 1])) startLine--;
    if (startLine > 0 && isListEntry(lines[startLine - 1])) startLine--;
  }
  let endLine = lineIndex + 1;
  while (endLine < lines.length) {
    if (!isBoundary(lines[endLine])) {
      endLine++;
      continue;
    }
    if (listContext && isListContinuation(lines[endLine], listContext.prefix)) {
      endLine++;
      continue;
    }
    break;
  }
  const before = lines.slice(0, startLine).join("\n");
  const paragraphStart = before.length + (startLine > 0 ? 1 : 0);
  const source = lines.slice(startLine, endLine).join("\n");
  const lineStart = lines
    .slice(0, lineIndex)
    .reduce((total, value) => total + value.length + 1, 0);
  const offset = Math.max(0, lineStart + (column ?? 1) - 1 - paragraphStart);
  return sentenceExceptionIn(source, offset);
}
function advisory(list, rel, line, kind, message) {
  list.push(`${rel}:${line} [${kind}] ${message}`);
}

export function analyzeDocPaths(root = DEFAULT_ROOT) {
  const listed = trackedPaths(root);
  const blocking = [];
  const advisories = Array.isArray(listed)
    ? []
    : [`[coverage] Git tracked input unavailable: ${listed.error}`];
  let checked = 0;
  const tracked = new Set(Array.isArray(listed) ? listed : []);
  for (const rel of tracked) {
    const source = sourceEligibility(root, rel);
    if (
      !source.file &&
      source.reason === "source is missing from the working tree"
    )
      advisories.push(
        `${rel}:1 [coverage] incomplete coverage: tracked input is missing from the working tree`,
      );
  }
  const legacyFiles = new Set(legacyMarkdown(root));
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
    const paragraphRanges = [...walk(tree)]
      .filter(
        (node) =>
          (node.type === "paragraph" || node.type === "heading") &&
          node.position,
      )
      .map((node) => ({
        start: node.position.start.offset,
        end: node.position.end.offset,
      }));
    const isTracked = tracked.has(rel);
    for (const candidate of legacyFiles.has(rel)
      ? legacyLinkCandidates(content)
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
      } else if (isTracked && node.type === "inlineCode") {
        url = node.value;
        kind = isAdrCitation(url) ? "citation" : "inline";
      }
      if (!url) continue;
      const inline = kind === "inline" || kind === "citation";
      if (inline) {
        // Classify the original token before decoding or removing URL parts.
        if (!isLocalPath(url) || isRecognizableCommand(url)) continue;
        url = url.replace(/:\d+(?::\d+)?$/, "");
      }
      const { target, fragment } = splitDestination(url);
      if (/^[a-z][a-z0-9+.-]*:/i.test(target)) continue;
      const actualDestination =
        (kind === "link" || kind === "reference" || kind === "image") &&
        (isLocalDestination(target) ||
          isSingleSlashDestination(target) ||
          (!target && Boolean(fragment)));
      if (!inline && !actualDestination && !isLocalPath(target)) continue;
      if (
        (kind === "inline" || kind === "citation") &&
        sentenceException(content, node.position, paragraphRanges)
      )
        continue;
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
      const found =
        kind === "citation"
          ? sourceEligibility(root, target).file && { strict: true }
          : legacyResolve(root, file, target);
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
              const targetHeadings = headingSlugs(fragmentTarget);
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
  // Markdown AST nodes cover Markdown files. Other tracked text gets only the
  // bounded inline paths and literal ADR citations; binary bytes are excluded.
  for (const rel of [...tracked].filter(
    (candidate) => !candidate.endsWith(".md"),
  )) {
    const source = sourceEligibility(root, rel);
    if (!source.file) {
      if (source.reason === "source is missing from the working tree") continue;
      advisories.push(
        `${rel}:1 [coverage] incomplete coverage: tracked text input is unreadable (${source.reason})`,
      );
      continue;
    }
    const file = source.file;
    let content;
    try {
      content = fs.readFileSync(file, "utf8");
    } catch {
      advisories.push(
        `${rel}:1 [coverage] incomplete coverage: tracked text input is unreadable`,
      );
      continue;
    }
    if (content.includes("\0")) continue;
    const inlineMatches = [...content.matchAll(/`([^`\n]+)`/g)];
    const references = inlineMatches.map((match) => ({
      value: match[1],
      index: match.index,
    }));
    for (const match of adrCitations(content)) {
      if (
        inlineMatches.some(
          (inline) =>
            inline.index <= match.index &&
            match.index < inline.index + inline[0].length,
        )
      )
        continue;
      references.push({ value: match[0], index: match.index });
    }
    for (const match of references) {
      const url = match.value.replace(/:\d+(?::\d+)?$/, "");
      if (!isLocalPath(url) || isRecognizableCommand(url)) continue;
      const line = content.slice(0, match.index).split(/\r?\n/).length;
      const column =
        match.index - Math.max(content.lastIndexOf("\n", match.index - 1), -1);
      if (sentenceException(content, { line, column })) continue;
      checked++;
      const citation = isAdrCitation(url);
      const found = citation
        ? sourceEligibility(root, url).file && { strict: true }
        : legacyResolve(root, file, splitDestination(url).target);
      const kind = citation ? "citation" : "inline";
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
        tier: explicitKinds.has(kind) ? 0 : kind === "inline" ? 2 : 1,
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
