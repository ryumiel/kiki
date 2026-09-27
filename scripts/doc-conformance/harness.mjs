import childProcess from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { markdownText, markdownTree } from "../doc-markdown-utils.mjs";
import {
  finding,
  optionalRepositorySourceEligibility,
  readOptionalRepositorySource,
  readRepositorySource,
  sourceIncomplete,
} from "./repository.mjs";

function parseHarnessGlobs(root) {
  const declarationRel = "docs/harness/external-harness-boundary.md";
  if (!fs.existsSync(path.join(root, declarationRel)))
    return { error: "canonical harness declaration is missing" };
  const source = readRepositorySource(root, declarationRel);
  if (!("content" in source))
    return { error: source.reason, sourceError: true };
  let inSection = false;
  for (const node of markdownTree(source.content, { tables: true }).children) {
    if (node.type === "heading") {
      if (node.depth <= 2)
        inSection =
          node.depth === 2 &&
          markdownText(node).trim() === "Declared Harness Working Directories";
      continue;
    }
    if (!inSection || node.type !== "table") continue;
    const headers = node.children[0].children.map((cell) =>
      markdownText(cell).trim(),
    );
    if (
      headers.length !== 2 ||
      headers[0] !== "Glob" ||
      headers[1] !== "What it holds"
    )
      continue;
    const globs = [];
    for (const row of node.children.slice(1)) {
      const children = row.children[0]?.children ?? [];
      if (children.length !== 1 || children[0].type !== "inlineCode")
        return {
          error:
            "canonical harness declaration contains an unsupported glob row",
        };
      globs.push(children[0].value);
    }
    return globs.length
      ? { globs }
      : { error: "canonical harness declaration has no globs" };
  }
  return {
    error: "canonical harness declaration table is missing or malformed",
  };
}

export function findHarnessFindings(root) {
  const parsed = parseHarnessGlobs(root);
  if (parsed.error)
    return [
      ...(parsed.sourceError
        ? [
            sourceIncomplete(
              "docs/harness/external-harness-boundary.md",
              parsed.error,
            ),
          ]
        : []),
      finding(
        "harness_incomplete",
        "docs/harness/external-harness-boundary.md",
        1,
        parsed.error,
        "Manual review is required until the canonical declaration is restored.",
      ),
    ];
  let ignored = "";
  const sourceFindings = [];
  let ignoreSourcesComplete = true;
  const rootIgnoreSource = readOptionalRepositorySource(root, ".gitignore");
  if ("content" in rootIgnoreSource) ignored = rootIgnoreSource.content;
  else if (!("absent" in rootIgnoreSource)) {
    sourceFindings.push(
      sourceIncomplete(".gitignore", rootIgnoreSource.reason),
    );
    ignoreSourcesComplete = false;
  }
  let tracked = [];
  try {
    tracked = childProcess
      .execFileSync("git", ["ls-files", "-z"], {
        cwd: root,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "ignore"],
      })
      .split("\0")
      .filter(Boolean);
  } catch {
    return [
      ...sourceFindings,
      finding(
        "harness_incomplete",
        ".gitignore",
        1,
        "Git tracked input unavailable for harness coverage",
        "Manual review is required until Git input is available.",
      ),
    ];
  }
  const findings = [];
  for (const glob of parsed.globs) {
    const prefix = glob.replace(/\/$/, "");
    // A trailing slash makes a pattern directory-only. It does not anchor it:
    // a simple directory name still applies at every repository depth.
    const unanchored = !prefix.includes("/");
    if (!/^(?:\.?[A-Za-z0-9_-]+)(?:\/[A-Za-z0-9_.-]+)*$/.test(prefix)) {
      findings.push(
        finding(
          "harness_incomplete",
          "docs/harness/external-harness-boundary.md",
          1,
          `unsupported harness glob requires manual review: ${glob}`,
          "Only simple root directory declarations receive mechanical coverage.",
        ),
      );
      continue;
    }
    const scopes = new Set([""]);
    if (unanchored)
      for (const rel of tracked) {
        const parts = rel.split("/");
        parts.pop();
        while (parts.length) {
          if (!parts.includes(prefix)) scopes.add(parts.join("/"));
          parts.pop();
        }
      }
    const probes = [...scopes].flatMap((scope) => {
      const declared = scope ? `${scope}/${prefix}` : prefix;
      return [
        `${declared}/__kiki_harness_probe__`,
        `${declared}/nested/__kiki_harness_probe__`,
      ];
    });
    const repositoryIgnoreSources = new Set(
      [...scopes].map((scope) =>
        scope ? `${scope}/.gitignore` : ".gitignore",
      ),
    );
    // Git owns pattern interpretation; admit repository-owned ancestors of
    // each fixed declaration without walking its ignored data tree.
    for (const scope of scopes) {
      const declared = scope ? `${scope}/${prefix}` : prefix;
      let ancestor = path.posix.dirname(declared);
      while (ancestor !== ".") {
        repositoryIgnoreSources.add(`${ancestor}/.gitignore`);
        ancestor = path.posix.dirname(ancestor);
      }
    }
    const nestedIgnoreSources = new Set(
      [...scopes]
        .filter(Boolean)
        .map((scope) => `${scope}/.gitignore`)
        .concat(`${prefix}/.gitignore`),
    );
    for (const rel of repositoryIgnoreSources)
      if (rel !== ".gitignore") nestedIgnoreSources.add(rel);
    const invalidIgnoreSources = [...nestedIgnoreSources].filter((rel) => {
      const source = optionalRepositorySourceEligibility(root, rel);
      if (source.file || "absent" in source) return false;
      sourceFindings.push(sourceIncomplete(rel, source.reason));
      return true;
    });
    const canCheckIgnore =
      ignoreSourcesComplete && invalidIgnoreSources.length === 0;
    const ignoresFromRoot =
      canCheckIgnore &&
      probes.every((probe) => {
        try {
          const output = childProcess.execFileSync(
            "git",
            [
              "-c",
              "core.excludesFile=",
              "check-ignore",
              "-v",
              "--no-index",
              probe,
            ],
            {
              cwd: root,
              encoding: "utf8",
              stdio: ["ignore", "pipe", "ignore"],
            },
          );
          // A nested .gitignore can re-include a child of the declaration, while
          // The empty command configuration suppresses global excludes; Git's
          // .git/info/exclude source is also not repository policy.
          // Git reports repository-owned ignore sources relative to the worktree;
          // an absolute source is a global excludes file even when it ends in
          // .gitignore or happens to point inside the repository.
          const match = output.match(/^([^:\n]+):\d+:(.+?)\t/);
          return Boolean(
            match &&
              repositoryIgnoreSources.has(match[1]) &&
              !match[2].startsWith("!"),
          );
        } catch {
          return false;
        }
      });
    if (canCheckIgnore && !ignoresFromRoot)
      findings.push(
        finding(
          "harness_ignore",
          ".gitignore",
          1,
          `declared harness glob does not ignore a Git-backed absent probe: ${glob}`,
          "Add the declared repository ignore rule.",
        ),
      );
    const relevantNegation = (line, declaration = prefix) => {
      const negation = line
        .trim()
        .slice(1)
        .replace(/^\//, "")
        .replace(/\/$/, "");
      return (
        line.trim().startsWith("!") &&
        (negation === "*" ||
          negation === "**" ||
          negation === "**/*" ||
          negation === declaration ||
          negation.startsWith(`${declaration}/`) ||
          (unanchored &&
            (negation === `**/${declaration}` ||
              negation.includes(`/${declaration}/`))))
      );
    };
    let knownNegation = false;
    let unsupportedNegation = false;
    if (canCheckIgnore) {
      // Read only the same admitted sources checked above. Scan every source:
      // a known violation must not hide a separate unsupported negation.
      for (const rel of new Set([
        ...repositoryIgnoreSources,
        `${prefix}/.gitignore`,
      ])) {
        const source =
          rel === ".gitignore"
            ? { content: ignored }
            : readOptionalRepositorySource(root, rel);
        if ("absent" in source) continue;
        if (!("content" in source)) {
          sourceFindings.push(sourceIncomplete(rel, source.reason));
          continue;
        }
        const insideDeclaration = rel === `${prefix}/.gitignore`;
        const declaration = unanchored
          ? prefix
          : path.posix.relative(path.posix.dirname(rel), prefix);
        for (const line of source.content.split(/\r?\n/)) {
          if (!line.trim().startsWith("!")) continue;
          if (insideDeclaration || relevantNegation(line, declaration)) {
            knownNegation = true;
            continue;
          }
          const raw = line.trim().slice(1);
          const literal = raw.replace(/^\//, "").replace(/\/$/, "");
          // Only a fixed, disjoint literal path has a known irrelevant scope.
          // Basename negations can affect descendants; wildcard interpretation
          // belongs to Git and is not inferred from the two fixed probes.
          const disjointLiteral =
            !unanchored &&
            (raw.startsWith("/") || literal.includes("/")) &&
            /^(?:[A-Za-z0-9_.-]+)(?:\/[A-Za-z0-9_.-]+)*$/.test(literal) &&
            literal !== declaration &&
            !literal.startsWith(`${declaration}/`) &&
            !declaration.startsWith(`${literal}/`);
          if (!disjointLiteral) unsupportedNegation = true;
        }
      }
    }
    if (knownNegation)
      findings.push(
        finding(
          "harness_negation",
          ".gitignore",
          1,
          `declared harness glob has a negated ignore exception: ${glob}`,
          "Remove the exception or review the declaration manually.",
        ),
      );
    if (unsupportedNegation)
      findings.push(
        finding(
          "harness_incomplete",
          ".gitignore",
          1,
          `ignore negation scope requires manual review for declared harness glob: ${glob}`,
          "The fixed probes do not establish coverage for every negation pattern.",
        ),
      );
    if (!canCheckIgnore)
      findings.push(
        finding(
          "harness_incomplete",
          ".gitignore",
          1,
          "repository ignore source is unavailable for harness coverage",
          "Manual review is required until the contained regular ignore source is restored.",
        ),
      );
    if (
      tracked.some((rel) => {
        const directoryOnly = glob.endsWith("/");
        if (!unanchored)
          return (
            rel.startsWith(`${prefix}/`) || (!directoryOnly && rel === prefix)
          );
        const components = rel.split("/");
        if (directoryOnly) components.pop();
        return components.includes(prefix);
      })
    )
      findings.push(
        finding(
          "harness_tracked",
          glob,
          1,
          `tracked file is under declared harness path ${glob}`,
          "Remove the tracked harness artifact while retaining local state.",
        ),
      );
  }
  return [...findings, ...sourceFindings];
}
