import { spawnSync } from "node:child_process";
import { appendFileSync, readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

export const LFS_CONSUMERS = [
  "linux-rust",
  "rust",
  "unified-state-fixture",
  "typescript-tests",
  "contract-validation",
];
export const CODE_JOBS = [
  "hydrate-lfs",
  "style",
  "linux-rust",
  "rust",
  "unified-state-fixture",
  "typescript-tests",
  "desktop-tests",
  "contract-validation",
  "desktop-ipc-boundary",
];
export const DOCS_JOBS = ["link-check", "markdown-lint", "validate-docs"];
const AUDITS = ["cargo", "root", "desktop"];
const MAX_PATHS = 10000;
// Deliberately fixed: other frontend inputs still require conservative selection.
const DESKTOP_CSS = new Set([
  "desktop/src/App.css",
  "desktop/src/components/ClientView.css",
  "desktop/src/components/ErrorBoundary.css",
  "desktop/src/components/StateViewerModal.css",
  "desktop/src/components/intents/IntentTestingTab.css",
  "desktop/src/components/toast/Toast.css",
  "desktop/src/styles/overlay.css",
]);
const CSS_JOBS = new Set(["style", "desktop-tests", "desktop-ipc-boundary"]);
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

const CONTEXT_KEYS = [
  "event",
  "repository",
  "base",
  "head",
  "sourceHead",
  "pullRequest",
  "ref",
];

export function validateContext(value) {
  exactKeys(value, CONTEXT_KEYS, "checkout context");
  check(
    ["pull_request", "push", "workflow_dispatch"].includes(value.event),
    "Unsupported checkout event",
  );
  check(
    typeof value.repository === "string" &&
      /^[\w.-]+\/[\w.-]+$/.test(value.repository),
    "Invalid repository",
  );
  check(
    sha(value.base) && sha(value.head) && sha(value.sourceHead),
    "Invalid checkout revisions",
  );
  check(
    typeof value.pullRequest === "string" &&
      /^(?:|[1-9]\d*)$/.test(value.pullRequest),
    "Invalid PR number",
  );
  check(
    typeof value.ref === "string" && value.ref.startsWith("refs/"),
    "Invalid checkout ref",
  );
  return value;
}

export function compareContexts(expected, actual) {
  validateContext(expected);
  validateContext(actual);
  for (const key of CONTEXT_KEYS)
    check(expected[key] === actual[key], `Checkout context differs: ${key}`);
  return actual;
}

// The workflow definition runs at the dispatch branch, while PR code is tested
// at its merge commit. Keep those identities distinct throughout the call graph.
export async function workflowContext(value, proof) {
  const event = value.event;
  check(
    typeof value.repository === "string" &&
      /^[\w.-]+\/[\w.-]+$/.test(value.repository),
    "Invalid repository",
  );
  check(
    event?.repository?.full_name === value.repository,
    "Event repository differs",
  );
  check(
    sha(value.sha) && sha(value.checkout),
    "Missing actual checkout identity",
  );
  let base,
    sourceHead,
    head,
    pullRequest = "";
  if (value.eventName === "pull_request") {
    const pr = event.pull_request;
    pullRequest = String(event.number);
    base = pr?.base?.sha;
    sourceHead = pr?.head?.sha;
    head = value.sha;
    check(
      value.ref === `refs/pull/${pullRequest}/merge`,
      "Expected PR merge ref",
    );
  } else if (value.eventName === "push") {
    base = event.before;
    sourceHead = head = value.sha;
    check(
      event.after === head &&
        event.ref === value.ref &&
        ["refs/heads/main", "refs/heads/master"].includes(value.ref),
      "Push identity differs",
    );
  } else {
    check(
      value.eventName === "workflow_dispatch",
      "Unsupported checkout event",
    );
    check(
      value.actor === value.owner && value.actor,
      "Only the owner may dispatch validation",
    );
    check(
      value.runAttempt === "1",
      "Dispatch reruns cannot allocate validation work",
    );
    base = event.inputs?.base_sha;
    sourceHead = event.inputs?.source_head;
    head = event.inputs?.checkout_sha;
    pullRequest = event.inputs?.pull_request ?? "";
    check(
      sourceHead === value.sha,
      "Dispatch branch head differs from release",
    );
    check(
      typeof pullRequest === "string" && /^(?:|[1-9]\d*)$/.test(pullRequest),
      "Invalid dispatch PR number",
    );
    if (pullRequest) {
      const pr = await proof.pullRequest(pullRequest);
      check(
        pr.state === "open" &&
          pr.head?.repo?.full_name === value.repository &&
          pr.base?.repo?.full_name === value.repository,
        "Dispatch PR repository/state differs",
      );
      check(
        pr.base.sha === base &&
          pr.head.sha === sourceHead &&
          pr.merge_commit_sha === head &&
          value.ref === `refs/heads/${pr.head.ref}`,
        "Dispatch PR revisions/ref differ",
      );
      check(
        proof.workflowsMatch(sourceHead, head),
        "Dispatch and tested workflow definitions differ",
      );
    } else {
      check(
        value.ref === `refs/heads/${event.repository.default_branch}` &&
          head === sourceHead,
        "Dispatch must name the current default branch or a bound PR",
      );
    }
  }
  const context = validateContext({
    event: value.eventName,
    repository: value.repository,
    base,
    head,
    sourceHead,
    pullRequest,
    ref: value.ref,
  });
  check(
    value.checkout === head,
    "Actual checkout differs from tested revision",
  );
  if (pullRequest) {
    const parents = proof.parents(head);
    check(
      parents.length === 2 && parents[0] === base && parents[1] === sourceHead,
      "Test merge parents differ",
    );
  } else {
    check(
      proof.ancestor(base, head),
      "Base is not an ancestor of tested revision",
    );
  }
  return context;
}

function gitText(args) {
  const r = spawnSync("git", args, {
    encoding: "utf8",
    maxBuffer: 2 * 1024 * 1024,
  });
  check(!r.error && r.status === 0, "Checkout identity verification failed");
  return r.stdout.trim();
}

export async function currentContext() {
  return workflowContext(
    {
      eventName: process.env.GITHUB_EVENT_NAME,
      event: JSON.parse(readFileSync(process.env.GITHUB_EVENT_PATH, "utf8")),
      repository: process.env.GITHUB_REPOSITORY,
      sha: process.env.GITHUB_SHA,
      ref: process.env.GITHUB_REF,
      actor: process.env.GITHUB_ACTOR,
      owner: process.env.GITHUB_REPOSITORY_OWNER,
      runAttempt: process.env.GITHUB_RUN_ATTEMPT,
      checkout: gitText(["rev-parse", "HEAD"]),
    },
    {
      parents: (head) =>
        gitText(["show", "-s", "--format=%P", head]).split(" "),
      ancestor: (base, head) =>
        spawnSync("git", ["merge-base", "--is-ancestor", base, head]).status ===
        0,
      workflowsMatch: (source, head) =>
        spawnSync("git", [
          "diff",
          "--quiet",
          source,
          head,
          "--",
          ".github/workflows/ci.yml",
          ".github/workflows/apple-qualification.yml",
          ".github/workflows/windows-qualification.yml",
          ".github/workflows/release-qualification.yml",
          ".github/workflows/linux-portable-collection.yml",
          "scripts/ci-policy.mjs",
          "scripts/platform-qualification.mjs",
          "scripts/apple-build-evidence.cjs",
          "package.json",
          "rust-toolchain.toml",
        ]).status === 0,
      pullRequest: async (number) => {
        check(
          process.env.CI_GITHUB_TOKEN,
          "PR identity lookup requires the read-only GitHub token",
        );
        const response = await fetch(
          `https://api.github.com/repos/${process.env.GITHUB_REPOSITORY}/pulls/${number}`,
          {
            headers: {
              Authorization: `Bearer ${process.env.CI_GITHUB_TOKEN}`,
              Accept: "application/vnd.github+json",
            },
            signal: AbortSignal.timeout(10_000),
          },
        );
        check(response.ok, "Current PR identity lookup failed");
        return response.json();
      },
    },
  );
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

function existingCssInputs(paths, base, head, run) {
  // Both endpoints must be regular tracked CSS files: additions, deletions and
  // unsupported renames/types retain full checks rather than trusting names.
  return [base, head].every((ref) => {
    const result = run("git", ["ls-tree", "-r", "-z", ref, "--", ...paths], {
      encoding: "utf8",
      maxBuffer: 64 * 1024,
    });
    check(!result.error && result.status === 0, "CSS input tree lookup failed");
    const records = result.stdout.split("\0");
    if (records.pop() !== "" || records.length !== paths.length) return false;
    const found = records.map(
      (record) => /^100644 blob [a-f0-9]{40}\t(.+)$/.exec(record)?.[1],
    );
    return (
      new Set(found).size === paths.length &&
      paths.every((p) => found.includes(p))
    );
  });
}

const compilerCacheInputs = new Set([
  ".github/actions/setup-rust-cache/action.yml",
  ".github/workflows/ci.yml",
  ".github/workflows/audits.yml",
  "package.json",
  "scripts/compiler-cache.test.mjs",
  "scripts/observe-linker.mjs",
  "scripts/observe-linker.rs",
  "scripts/ci-policy.mjs",
  "scripts/ci-policy.test.mjs",
]);

export function selectsCompilerCache(paths) {
  return paths.some((path) => compilerCacheInputs.has(path));
}

export function select(paths, base, head, run = spawnSync) {
  check(sha(base) && sha(head), "Invalid selection revisions");
  check(
    Array.isArray(paths) && paths.length > 0 && paths.length <= MAX_PATHS,
    "Empty or excessive path set",
  );
  check(
    paths.every((p) => typeof p === "string" && p.length > 0),
    "Invalid path",
  );
  const code = paths.some((p) => !isDocs(p));
  const cssPaths = [...new Set(paths.filter((p) => DESKTOP_CSS.has(p)))];
  const cssOnly =
    cssPaths.length > 0 &&
    paths.every((p) => isDocs(p) || DESKTOP_CSS.has(p)) &&
    existingCssInputs(cssPaths, base, head, run);
  // Every other non-doc input retains all current consumers, including Windows.
  const reason = cssOnly
    ? "existing desktop CSS-only input: frontend, style and IPC checks"
    : code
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
    version: 3,
    base,
    head,
    pathCount: paths.length,
    lanes: Object.fromEntries(
      CODE_JOBS.map((job) => [
        job,
        { selected: code && (!cssOnly || CSS_JOBS.has(job)), reason },
      ]),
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
    value.version === 3 && sha(value.base) && sha(value.head),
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
  check(
    !(
      value.lanes["typescript-tests"].selected ||
      value.lanes["contract-validation"].selected
    ) || value.lanes["unified-state-fixture"].selected,
    "Selected fixture consumers require the serialization producer",
  );
  check(
    value.lanes["hydrate-lfs"].selected ===
      LFS_CONSUMERS.some((job) => value.lanes[job].selected),
    "Hydration selection must match selected LFS consumers",
  );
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

async function main() {
  const command = process.argv[2];
  if (command === "select") {
    const context = await currentContext();
    const paths = changedPaths(context.base, context.head);
    const selection = validateSelection(
      select(paths, context.base, context.head),
    );
    appendFileSync(
      process.env.GITHUB_OUTPUT,
      `selection=${JSON.stringify(selection)}\ncontext=${JSON.stringify(context)}\ncheckout_sha=${context.head}\ncompiler_cache=${selectsCompilerCache(paths)}\n`,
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
    const needs = JSON.parse(process.env.CI_NEEDS);
    check(needs.select?.result === "success", "Selector did not succeed");
    const context = compareContexts(
      JSON.parse(needs.select.outputs.context),
      await currentContext(),
    );
    codeGate(needs, context.head);
  } else if (command === "verify-context") {
    compareContexts(JSON.parse(process.env.CI_CONTEXT), await currentContext());
  } else if (command === "docs-gate") {
    docsGate(JSON.parse(process.env.CI_NEEDS));
  } else
    throw new Error("Expected select, audit-selection, code-gate or docs-gate");
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  main().catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
