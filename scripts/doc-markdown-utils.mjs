import { fromMarkdown } from "mdast-util-from-markdown";
import { gfmTableFromMarkdown } from "mdast-util-gfm-table";
import { gfmTable } from "micromark-extension-gfm-table";

export function* walkMarkdownTree(node) {
  yield node;
  for (const child of node.children ?? []) yield* walkMarkdownTree(child);
}

// Links include inline and reference forms; the first definition is the
// Markdown definition that applies when labels are repeated.
export function markdownLinkNodes(contentOrTree) {
  const tree =
    typeof contentOrTree === "string"
      ? markdownTree(contentOrTree)
      : contentOrTree;
  const definitions = new Map();
  for (const node of walkMarkdownTree(tree)) {
    if (node.type === "definition" && !definitions.has(node.identifier))
      definitions.set(node.identifier, node.url);
  }
  return [...walkMarkdownTree(tree)].flatMap((node) => {
    if (node.type === "link") return [{ ...node, destination: node.url }];
    if (node.type === "linkReference") {
      const destination = definitions.get(node.identifier);
      return destination ? [{ ...node, destination }] : [];
    }
    return [];
  });
}

// CommonMark remains the default for existing links-and-paths coverage.
// Conformance opts into tables where table cells own policy declarations.
export function markdownTree(content, { tables = false } = {}) {
  return fromMarkdown(
    content,
    tables
      ? {
          extensions: [gfmTable()],
          mdastExtensions: [gfmTableFromMarkdown()],
        }
      : undefined,
  );
}

export function markdownText(node) {
  return [...walkMarkdownTree(node)]
    .filter((child) => child.type === "text" || child.type === "inlineCode")
    .map((child) => child.value)
    .join("");
}
