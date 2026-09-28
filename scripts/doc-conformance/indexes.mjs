import fs from "node:fs";
import path from "node:path";
import {
  markdownLinkNodes,
  markdownText,
  markdownTree,
} from "../doc-markdown-utils.mjs";
import {
  collectTrackedFiles,
  containedRealPath,
  finding,
  readRepositorySource,
  sourceIncomplete,
  toRepoPath,
} from "./repository.mjs";

const MAP_COVERAGE_ROOTS = [
  "docs/arch",
  "docs/harness",
  "docs/ipc",
  "docs/knowledge",
  "docs/specs",
];

function resolveLinkTarget(realRoot, dir, rawDestination) {
  // Drop the query and fragment first; a percent-encoded `?` or `#` in a
  // filename survives because decoding happens afterwards.
  let destination = rawDestination.split(/[?#]/)[0];
  if (!destination || /^[a-z][a-z0-9+.-]*:/i.test(destination)) return null;
  try {
    destination = decodeURIComponent(destination);
  } catch {
    // Not percent-encoded; use the destination as written.
  }

  let written = path.resolve(realRoot, dir, destination);
  let real = containedRealPath(realRoot, written);
  if (real === null) return null;

  if (fs.statSync(real).isDirectory()) {
    written = path.join(written, "README.md");
    real = containedRealPath(realRoot, path.join(real, "README.md"));
    if (real === null || !fs.statSync(real).isFile()) return null;
  }
  return toRepoPath(realRoot, written);
}

export function findMapCoverageFindings(root, files) {
  const mapRel = "MAP.md";
  const eligible = new Set(files.map((file) => toRepoPath(root, file)));
  if (!eligible.has(mapRel))
    return [
      sourceIncomplete(
        mapRel,
        "MAP input is not an eligible repository source",
      ),
    ];
  const map = readRepositorySource(root, mapRel);
  if (!("content" in map)) return [sourceIncomplete(mapRel, map.reason)];
  const realRoot = fs.realpathSync(root);
  const targets = new Set(
    markdownLinkNodes(map.content).flatMap((node) => {
      const target = resolveLinkTarget(realRoot, ".", node.destination);
      return target ? [target] : [];
    }),
  );
  return MAP_COVERAGE_ROOTS.flatMap((bucket) => {
    const index = `${bucket}/README.md`;
    if (!eligible.has(index) || targets.has(index)) return [];
    return [
      finding(
        "map_coverage",
        index,
        1,
        "MAP.md does not directly link this eligible bucket index",
        "Add a direct Markdown link to the bucket index; deeper discoverability requires manual review.",
      ),
    ];
  });
}

function listingLinkNodes(content) {
  const tree = markdownTree(content, { tables: true });
  const links = markdownLinkNodes(tree);
  const nodes = tree.children.flatMap((node) =>
    node.type === "table" ? [node] : node.type === "list" ? node.children : [],
  );
  const headings = tree.children.filter((node) => node.type === "heading");
  const isInRelatedSection = (node) => {
    const line = node.position.start.line;
    return headings.some(
      (section) =>
        section.position.start.line < line &&
        /\b(?:related|references?)\b/i.test(markdownText(section)) &&
        !headings.some(
          (heading) =>
            heading.position.start.line > section.position.start.line &&
            heading.position.start.line < line &&
            heading.depth <= section.depth,
        ),
    );
  };
  const entries = [];
  let hasInventory = false;
  for (const node of nodes) {
    if (isInRelatedSection(node)) continue;
    if (node.type === "table") {
      const column = node.children[0].children.findIndex((cell) =>
        ["Document", "Doc", "Item", "Record"].includes(
          markdownText(cell).trim(),
        ),
      );
      if (column < 0) continue;
      hasInventory = true;
      for (const row of node.children.slice(1)) {
        if (row.children[column]) entries.push(row.children[column]);
      }
    } else if (node.type === "listItem") {
      if (node.children.length !== 1 || node.children[0].type !== "paragraph")
        continue;
      const children = node.children[0].children.filter(
        (child) => child.type !== "text" || child.value.trim() !== "",
      );
      const label = children[0];
      if (
        label?.type === "strong" &&
        label.children.length === 1 &&
        label.children[0].type === "text" &&
        label.children[0].value.toLowerCase() === "roadmap doc:"
      )
        children.shift();
      let entry = children.length === 1 ? children[0] : null;
      while (entry && ["strong", "emphasis"].includes(entry.type)) {
        const contents = entry.children.filter(
          (child) => child.type !== "text" || child.value.trim() !== "",
        );
        entry = contents.length === 1 ? contents[0] : null;
      }
      if (entry && ["link", "linkReference"].includes(entry.type)) {
        hasInventory = true;
        entries.push(entry);
      }
    }
  }
  return {
    links: links.filter((link) =>
      entries.some(
        (entry) =>
          link.position.start.offset >= entry.position.start.offset &&
          link.position.end.offset <= entry.position.end.offset,
      ),
    ),
    hasInventory,
  };
}

function isDirectoryNavigation(realRoot, dir, rawDestination) {
  let destination = rawDestination.split(/[?#]/)[0];
  if (!destination || /^[a-z][a-z0-9+.-]*:/i.test(destination)) return false;
  try {
    destination = decodeURIComponent(destination);
  } catch {
    // Not percent-encoded; use the destination as written.
  }
  const target = containedRealPath(
    realRoot,
    path.resolve(realRoot, dir, destination),
  );
  return target !== null && fs.statSync(target).isDirectory();
}

export function findIndexFindings(root) {
  const findings = [];
  const tracked = collectTrackedFiles(root);
  if (tracked === null)
    return [
      finding(
        "index_incomplete",
        "docs",
        1,
        "Git tracked input unavailable for bucket inventory coverage",
        "Restore Git input before comparing bucket membership.",
      ),
    ];
  const fileSet = new Set(tracked);
  const buckets = new Map();
  const bucketRoots = [
    "docs/arch",
    "docs/adr",
    "docs/harness",
    "docs/ipc",
    "docs/knowledge",
    "docs/roadmap",
    "docs/specs",
    "docs/tech-debt",
    "docs/guidelines",
    "docs/tools",
    "docs/ci",
  ];
  for (const bucket of bucketRoots) {
    const index = `${bucket}/README.md`;
    if (fs.existsSync(path.join(root, bucket)) && !fileSet.has(index))
      findings.push(
        finding(
          "index_missing_index",
          index,
          1,
          "tracked docs bucket has no README.md index",
          "Add the hand-maintained bucket index; generated indices are not a substitute.",
        ),
      );
    if (fileSet.has(index)) buckets.set(bucket, index);
  }
  for (const [bucket, index] of buckets) {
    if (bucket === "contracts") continue;
    const immediate = [...fileSet].filter(
      (rel) =>
        path.posix.dirname(rel) === bucket &&
        rel !== index &&
        !rel.endsWith("/README.md"),
    );
    const source = readRepositorySource(root, index);
    if (!("content" in source)) {
      findings.push(sourceIncomplete(index, source.reason));
      continue;
    }
    const { content } = source;
    const realRoot = fs.realpathSync(root);
    const links = [];
    const listing = listingLinkNodes(content);
    if (!listing.hasInventory && immediate.length > 0) {
      findings.push(
        finding(
          "index_incomplete",
          index,
          1,
          "no supported inventory format; bucket completeness requires manual review",
          "Use canonical table columns, link-only list items, or explicit Roadmap doc entries.",
        ),
      );
      continue;
    }
    for (const node of listing.links) {
      const external =
        /^[a-z][a-z0-9+.-]*:/i.test(node.destination) ||
        node.destination.startsWith("//");
      if (
        !external &&
        isDirectoryNavigation(realRoot, bucket, node.destination)
      )
        continue;
      const target = external
        ? null
        : resolveLinkTarget(realRoot, bucket, node.destination);
      if (target && immediate.includes(target))
        links.push({ target, line: node.position?.start?.line ?? 1 });
      else if (target || external)
        findings.push(
          finding(
            "index_non_member",
            index,
            node.position?.start?.line ?? 1,
            `index entry is not an immediate tracked bucket member: ${node.destination}`,
            "Remove this listing entry or move the reference to explanatory prose.",
          ),
        );
      if (!target && !external && !node.destination.startsWith("#"))
        findings.push(
          finding(
            "index_unresolved",
            index,
            node.position?.start?.line ?? 1,
            `index entry does not resolve: ${node.destination}`,
            "Repair the bucket entry or remove the stale listing.",
          ),
        );
    }
    const counts = new Map();
    for (const link of links)
      counts.set(link.target, (counts.get(link.target) ?? 0) + 1);
    for (const [target, count] of counts)
      if (count > 1)
        findings.push(
          finding(
            "index_duplicate",
            index,
            1,
            `index lists ${target} ${count} times`,
            "Keep one navigable entry for each immediate bucket file.",
          ),
        );
    for (const rel of immediate)
      if (!counts.has(rel))
        findings.push(
          finding(
            "index_missing",
            index,
            1,
            `index does not list immediate tracked file ${rel}`,
            "Add the file to this bucket index if it is a durable bucket member.",
          ),
        );
  }
  return findings;
}
