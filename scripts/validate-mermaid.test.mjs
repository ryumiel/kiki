import assert from "node:assert/strict";
import { test } from "node:test";
import {
  extractMermaidBlocks,
  formatMissingMermaidMessage,
} from "./validate-mermaid.mjs";

test("Mermaid discovery preserves the source line of each diagram", () => {
  const markdown = [
    "# Diagrams",
    "```mermaid",
    "flowchart LR",
    "  A --> B",
    "```",
    "",
    "  ```MERMAID",
    "  sequenceDiagram",
    "  ```",
  ].join("\r\n");

  assert.deepEqual(extractMermaidBlocks(markdown), [
    { openingLine: 2, text: "flowchart LR\n  A --> B", unclosed: false },
    { openingLine: 7, text: "  sequenceDiagram", unclosed: false },
  ]);
});

test("Mermaid discovery keeps empty and unclosed blocks for validation", () => {
  const markdown = ["```mermaid", "```", "```mermaid", "flowchart LR"].join(
    "\n",
  );
  assert.deepEqual(extractMermaidBlocks(markdown), [
    { openingLine: 1, text: "", unclosed: false },
    { openingLine: 3, text: "flowchart LR", unclosed: true },
  ]);
});

test("missing Mermaid renderer message identifies the dependency restore", () => {
  const message = formatMissingMermaidMessage("Cannot find package\nDetails");
  assert.match(message, /local Mermaid CLI package and its Puppeteer peer/);
  assert.match(message, /Run `npm ci` from the repository root/);
  assert.match(message, /Cannot find package\n {9}Details/);
});
