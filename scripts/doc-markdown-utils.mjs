import { fromMarkdown } from "mdast-util-from-markdown";

export function* walkMarkdownTree(node) {
  yield node;
  for (const child of node.children ?? []) yield* walkMarkdownTree(child);
}

// Links include inline and reference forms; the first definition is the
// Markdown definition that applies when labels are repeated.
export function markdownLinkNodes(content) {
  const tree = fromMarkdown(content);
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

export function markdownTree(content) {
  return fromMarkdown(content);
}
