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
  sourceEligibility,
  sourceIncomplete,
  toRepoPath,
} from "./repository.mjs";
import {
  isReadme,
  isTemplateOrGuidelineExample,
  isUnder,
} from "./structure.mjs";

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
  return {
    written: toRepoPath(realRoot, written),
    real: toRepoPath(realRoot, real),
  };
}

// Repo-relative targets of the navigable links in `rel`, read from its mdast
// tree: inline links, and reference-style links resolved through the
// document's definitions, where the first definition of a label wins. Code,
// raw HTML, and images are distinct node types and so contribute nothing.
function readLinkTargets(realRoot, rel) {
  const source = readRepositorySource(realRoot, rel);
  if (!("content" in source)) return source;
  const { content } = source;
  const dir = path.posix.dirname(rel);

  const targets = new Set();
  for (const node of markdownLinkNodes(content)) {
    const target = resolveLinkTarget(realRoot, dir, node.destination);
    if (target) targets.add(target.real);
  }
  return { targets };
}

// AFDS 5.2: MAP.md links a bucket's index and names at most ten entries per
// bucket, so most durable docs are discoverable only through a chain of links
// that starts at MAP.md. Follow that chain through every Markdown file it
// reaches; an index or entry document that nothing links contributes nothing.
function collectReachableFromMap(root, mapRel, eligibleFiles) {
  const realRoot = fs.realpathSync(root);
  const queue = eligibleFiles.has(mapRel) ? [mapRel] : [];
  const reachable = new Set(queue);
  const findings = [];

  while (queue.length > 0) {
    const current = queue.shift();
    const links = readLinkTargets(realRoot, current);
    if (!links.targets) {
      findings.push(sourceIncomplete(current, links.reason));
      continue;
    }
    for (const target of links.targets) {
      if (!eligibleFiles.has(target) || reachable.has(target)) continue;
      reachable.add(target);
      if (target.endsWith(".md")) queue.push(target);
    }
  }

  return { reachable, findings };
}

export function findMapCoverageFindings(root, files) {
  const mapRel = "MAP.md";
  const map = sourceEligibility(root, mapRel);
  if (map.reason === "source is missing from the working tree") return [];
  if (!map.file) return [sourceIncomplete(mapRel, map.reason)];
  // Reuse the collected, eligible sources: Git-tracked in a repository, or
  // the existing bounded file collection in Gitless fixtures.
  const eligibleFiles = new Set(files.map((file) => toRepoPath(root, file)));
  const { reachable, findings } = collectReachableFromMap(
    root,
    mapRel,
    eligibleFiles,
  );

  for (const file of files) {
    const rel = toRepoPath(root, file);
    if (!isUnder(rel, MAP_COVERAGE_ROOTS)) continue;
    if (isReadme(rel) || isTemplateOrGuidelineExample(rel)) continue;
    if (reachable.has(rel)) continue;

    findings.push({
      rule: "map_coverage",
      severity: "advisory",
      file: rel,
      line: 1,
      message:
        "possible discoverability gap; no chain of Markdown links from MAP.md reaches this durable doc",
      context:
        "Review intent before adding a link; MAP.md caps entries per bucket, so the owning bucket index or its entry document is usually the right place.",
    });
  }

  return findings;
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

export function findIndexFindings(root, files) {
  const findings = [];
  const fileSet = new Set(collectTrackedFiles(root, files));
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
        : resolveLinkTarget(realRoot, bucket, node.destination)?.written;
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
