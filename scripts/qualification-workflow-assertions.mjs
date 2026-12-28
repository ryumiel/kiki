import assert from "node:assert/strict";

// The selector runs before npm ci. Follow the workflows' two-space block
// mappings, stopping at the next sibling even when its job ID has a hyphen.
function block(lines, key) {
  const start = lines.indexOf(`${key}:`);
  assert.notEqual(start, -1, `Missing ${key} mapping`);
  const children = [];
  for (const line of lines.slice(start + 1)) {
    if (!line.startsWith("  ")) break;
    children.push(line.slice(2));
  }
  return children;
}

export function assertWorkerAuthorization(workflow, worker) {
  const lines = workflow
    .split(/\r?\n/)
    .map((line) => line.replace(/(?:^|\s+)#.*$/, "").trimEnd())
    .filter(Boolean);
  const job = block(block(lines, "jobs"), worker);
  const needs = job.filter((line) => /^needs:/.test(line));
  const message = `jobs.${worker}.needs must specify authorize`;
  assert.equal(needs.length, 1, message);
  let value = needs[0].slice("needs:".length).trim();
  if (!value) {
    const items = block(job, "needs");
    assert.equal(items.length, 1, message);
    value = items[0].match(/^- +(.+)$/)?.[1] ?? "";
  } else if (value.startsWith("[") && value.endsWith("]")) {
    value = value.slice(1, -1).trim();
  }
  assert.match(value, /^(?:authorize|'authorize'|"authorize")$/, message);
}
