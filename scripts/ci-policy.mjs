import { spawnSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export const CODE_JOBS = [
  "hydrate-lfs",
  "style",
  "rust",
  "typescript-tests",
  "desktop-tests",
  "contract-validation",
  "desktop-ipc-boundary",
];
export const DOCS_JOBS = ["link-check", "markdown-lint", "validate-docs"];
const AUDITS = ["cargo", "root", "rio", "desktop"];
const MAX_PATHS = 10000;
// kiki-dcs embeds this evidence with include_str!: its location is not doc-only.
const isDocs = (path) =>
  path !== "docs/knowledge/f14-gauge-evidence.json" &&
  (path.startsWith("docs/") || /\.(md|mdx)$/.test(path));
const sha = (value) =>
  typeof value === "string" &&
  /^[a-f0-9]{40}$/.test(value) &&
  !/^0+$/.test(value);

function check(condition, message) {
  if (!condition) throw new Error(message);
}

export function changedPaths(base, head, run = spawnSync) {
  check(sha(base) && sha(head), "Explicit nonzero base/head SHAs are required");
  for (const ref of [base, head]) {
    const result = run("git", ["cat-file", "-e", `${ref}^{commit}`], {
      encoding: "utf8",
    });
    check(result.status === 0, `Unavailable commit: ${ref}`);
  }
  // Disabling rename detection deliberately enumerates BOTH old and new paths.
  const result = run(
    "git",
    ["diff", "--name-only", "--no-renames", "-z", base, head, "--"],
    {
      encoding: "utf8",
      maxBuffer: 2 * 1024 * 1024,
    },
  );
  check(
    !result.error && result.status === 0,
    "Changed-path enumeration failed or exceeded its bound",
  );
  check(
    result.stdout.endsWith("\0"),
    "Empty or incomplete changed-path enumeration",
  );
  const paths = result.stdout.slice(0, -1).split("\0");
  check(
    paths.length <= MAX_PATHS &&
      paths.every(
        (p) => p && !p.startsWith("/") && !p.split("/").includes(".."),
      ),
    "Invalid or excessive changed paths",
  );
  return paths;
}

export function select(paths, base, head) {
  check(sha(base) && sha(head), "Invalid selection revisions");
  check(
    Array.isArray(paths) && paths.length > 0 && paths.length <= MAX_PATHS,
    "Empty or excessive path set",
  );
  check(
    paths.every((p) => typeof p === "string" && p.length > 0),
    "Invalid path",
  );
  // Until the coverage migration splits native lanes, every non-doc input selects
  // all current required consumers. Unknown inputs therefore cannot under-select.
  const code = paths.some((p) => !isDocs(p));
  const reason = code
    ? "code, shared or unknown input: all current correctness lanes"
    : "documentation-only changes";
  const audits = Object.fromEntries(
    AUDITS.map((surface) => [
      surface,
      {
        selected: paths.some((p) => auditRelevant(p, surface)),
        reason:
          "dependency manifest/lockfile or shared audit/toolchain/workflow input",
      },
    ]),
  );
  return {
    version: 1,
    base,
    head,
    pathCount: paths.length,
    lanes: Object.fromEntries(
      CODE_JOBS.map((job) => [job, { selected: code, reason }]),
    ),
    audits,
  };
}

function auditRelevant(path, surface) {
  if (
    path === "package.json" ||
    path.startsWith(".github/") ||
    path.startsWith("scripts/") ||
    /(^|\/)(rust-toolchain[^/]*|\.npmrc|\.nvmrc)$/.test(path)
  )
    return true;
  if (surface === "cargo")
    return /(^|\/)Cargo\.(toml|lock)$/.test(path) || path.startsWith(".cargo/");
  const prefix = surface === "root" ? "" : `${surface}/`;
  return (
    path === `${prefix}package.json` || path === `${prefix}package-lock.json`
  );
}

function exactKeys(object, keys, label) {
  check(
    object && typeof object === "object" && !Array.isArray(object),
    `Invalid ${label}`,
  );
  check(
    Object.keys(object).sort().join(",") === [...keys].sort().join(","),
    `Unknown or missing ${label} keys`,
  );
}

export function validateSelection(value) {
  exactKeys(
    value,
    ["version", "base", "head", "pathCount", "lanes", "audits"],
    "selection",
  );
  check(
    value.version === 1 && sha(value.base) && sha(value.head),
    "Unknown selector version or invalid revisions",
  );
  check(
    Number.isInteger(value.pathCount) &&
      value.pathCount > 0 &&
      value.pathCount <= MAX_PATHS,
    "Invalid path count",
  );
  for (const [field, keys] of [
    ["lanes", CODE_JOBS],
    ["audits", AUDITS],
  ]) {
    exactKeys(value[field], keys, field);
    for (const entry of Object.values(value[field])) {
      exactKeys(entry, ["selected", "reason"], "lane");
      check(
        typeof entry.selected === "boolean" &&
          typeof entry.reason === "string" &&
          entry.reason.trim().length > 0,
        "Invalid selection boolean/reason",
      );
    }
  }
  return value;
}

export function codeGate(needs, expectedHead) {
  check(needs?.select?.result === "success", "Selector did not succeed");
  const selection = validateSelection(
    JSON.parse(needs.select.outputs.selection),
  );
  check(
    sha(expectedHead) && selection.head === expectedHead,
    "Selector head differs from tested checkout",
  );
  for (const job of CODE_JOBS) {
    const result = needs[job]?.result;
    const selected = selection.lanes[job].selected;
    check(
      selected ? result === "success" : result === "skipped",
      `${job}: ${selected ? "required success" : "expected explicit unselected skip"}, got ${result}`,
    );
  }
  return true;
}

export function docsGate(needs) {
  for (const job of DOCS_JOBS)
    check(needs[job]?.result === "success", `${job} did not succeed`);
  return true;
}

function main() {
  const command = process.argv[2];
  if (command === "select") {
    const selection = validateSelection(
      select(
        changedPaths(process.env.CI_BASE, process.env.GITHUB_SHA),
        process.env.CI_BASE,
        process.env.GITHUB_SHA,
      ),
    );
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      `selection=${JSON.stringify(selection)}\n`,
    );
    console.log(JSON.stringify(selection, null, 2));
  } else if (command === "audit-selection") {
    const event = JSON.parse(
      readFileSync(process.env.GITHUB_EVENT_PATH, "utf8"),
    );
    const all = ["schedule", "workflow_dispatch"].includes(
      process.env.GITHUB_EVENT_NAME,
    );
    const base = event.pull_request?.base.sha ?? event.before;
    const audits = all
      ? Object.fromEntries(
          AUDITS.map((surface) => [
            surface,
            { selected: true, reason: process.env.GITHUB_EVENT_NAME },
          ]),
        )
      : select(
          changedPaths(base, process.env.GITHUB_SHA),
          base,
          process.env.GITHUB_SHA,
        ).audits;
    for (const surface of AUDITS)
      appendFileSync(
        process.env.GITHUB_OUTPUT,
        `${surface}=${audits[surface].selected}\n`,
      );
    console.log(JSON.stringify(audits, null, 2));
  } else if (command === "code-gate") {
    codeGate(JSON.parse(process.env.CI_NEEDS), process.env.GITHUB_SHA);
  } else if (command === "docs-gate") {
    docsGate(JSON.parse(process.env.CI_NEEDS));
  } else
    throw new Error("Expected select, audit-selection, code-gate or docs-gate");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  main();
