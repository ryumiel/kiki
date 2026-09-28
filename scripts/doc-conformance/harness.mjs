import childProcess from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { markdownText, markdownTree } from "../doc-markdown-utils.mjs";
import {
  finding,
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
      finding(
        "harness_incomplete",
        "docs/harness/external-harness-boundary.md",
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
  return findings;
}
