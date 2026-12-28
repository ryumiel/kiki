import { execFileSync } from "node:child_process";

const stageIds = {
  "Cargo clippy": "cargo-clippy",
  "Cargo test": "cargo-workspace-test",
  "Check ts-rs binding drift": "tsrs-drift",
  "Test codegen suites": "codegen-tests",
  "Check desktop IPC boundary": "desktop-ipc-boundary",
  "Check codegen drift": "rio-codegen-drift",
  "Validate contracts": "rio-contract-validation",
  "Validate intent contract drift": "intent-contract-drift",
  "Cargo fmt": "format-check",
};

function stageId(job, step) {
  if (job === "Shared Rio Checks") {
    if (step === "Build and test Rio") return "rio-validate";
    if (step === "Type check") return "rio-typecheck";
    if (step === "Run tests") return "rio-tests";
  }
  if (job === "Shared Desktop Checks") {
    if (step === "Run tests") return "desktop-tests";
    if (step === "Build frontend") return "desktop-build";
  }
  return stageIds[step] ?? null;
}

const between = (start, end) =>
  start && end ? (Date.parse(end) - Date.parse(start)) / 1000 : null;
const api = (path, args = []) =>
  JSON.parse(
    execFileSync("gh", ["api", ...args, path], {
      encoding: "utf8",
      maxBuffer: 16 * 1024 * 1024,
    }),
  );

const [runId, repo = "ryumiel/kiki", ...extra] = process.argv.slice(2);
if (
  !/^\d+$/.test(runId ?? "") ||
  !/^[\w.-]+\/[\w.-]+$/.test(repo) ||
  extra.length
) {
  console.error("Usage: node scripts/ci-timings.mjs RUN_ID [OWNER/REPO]");
  process.exit(2);
}
const resource = `repos/${repo}/actions/runs/${runId}`;
const run = api(resource);
const latest = api(`${resource}/jobs?filter=latest&per_page=100`, [
  "--paginate",
  "--slurp",
]).flatMap((page) => page.jobs);
const gate = latest.find((job) => job.name === "Code Gate");
if (run.path?.split("@")[0] !== ".github/workflows/ci.yml") {
  throw new Error("Expected a run of the ordinary CI workflow");
}
const names = new Set(latest.map((job) => job.name));
const prerequisites = [
  "Select Correctness Jobs",
  "Hydrate LFS",
  "Shared Style Checks",
  "Linux Rust Checks",
  "Windows Checks",
  "Linux Fixture",
  // Preserve reports for runs before the shared fixture job was renamed.
  names.has("Shared Rio Checks") && !names.has("Shared Fixture Checks")
    ? "Shared Rio Checks"
    : "Shared Fixture Checks",
  "Shared Desktop Checks",
  "Shared Contract Checks",
  "Shared IPC Boundary",
];
const dependencyJobs = latest.filter((job) => prerequisites.includes(job.name));
const expected = dependencyJobs.filter((job) => job.conclusion !== "skipped");
const pending = expected.filter((job) => !job.completed_at);
const missing = prerequisites.filter((name) => !names.has(name));
const completed = expected.filter((job) => job.completed_at);
const lastAt = completed
  .map((job) => job.completed_at)
  .sort()
  .at(-1);
const last =
  pending.length || missing.length
    ? null
    : completed
        .filter((job) => job.completed_at === lastAt)
        .map(({ name, id, run_attempt }) => ({
          name,
          id,
          attempt: run_attempt,
        }));
const jobs = latest.map((job) => ({
  id: job.id,
  name: job.name,
  status: job.status,
  conclusion: job.conclusion,
  runner: job.runner_name,
  runnerLabels: job.labels,
  attempt: job.run_attempt,
  createdAt: job.created_at,
  startedAt: job.started_at,
  completedAt: job.completed_at,
  queuedSeconds:
    job.conclusion === "skipped"
      ? null
      : between(job.created_at, job.started_at),
  executionSeconds:
    job.conclusion === "skipped"
      ? null
      : between(job.started_at, job.completed_at),
  steps: job.steps.map((step) => ({
    id: stageId(job.name, step.name),
    name: step.name,
    number: step.number,
    startedAt: step.started_at,
    completedAt: step.completed_at,
    conclusion: step.conclusion,
    executionSeconds:
      step.conclusion === "skipped"
        ? null
        : between(step.started_at, step.completed_at),
  })),
}));
console.log(
  JSON.stringify(
    {
      runId,
      commit: run.head_sha,
      attempt: run.run_attempt,
      runCreatedAt: run.created_at,
      jobs,
      codeGate: {
        lastPrerequisites: last,
        pending: pending.map((job) => job.name),
        missing,
        elapsedToCompletionSeconds: between(run.created_at, gate?.completed_at),
        prerequisiteToGateStartSeconds: last?.length
          ? between(lastAt, gate?.started_at)
          : null,
      },
    },
    null,
    2,
  ),
);
