import { execFileSync } from "node:child_process";
import { appendFileSync, lstatSync, mkdtempSync, realpathSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

export function assertNativeWorkspaceAvailable(root) {
  assertDataAbsent(join(root, ".kiki-dev"));
}

function assertDataAbsent(data) {
  try {
    lstatSync(data);
  } catch (error) {
    if (error.code === "ENOENT") return;
    throw new Error(`Cannot establish native workspace availability: ${data}`, {
      cause: error,
    });
  }
  throw new Error(
    `Native execution unavailable: existing ${data}; preserve it and request an isolated runner workspace.`,
  );
}

function inside(parent, path) {
  const suffix = relative(parent, path);
  return !suffix || (!isAbsolute(suffix) && suffix.split(/[\\/]/)[0] !== "..");
}

function isolatedParent(root, parent) {
  const canonical = realpathSync(parent);
  if (/[\r\n]/.test(canonical) || inside(realpathSync(root), canonical))
    throw new Error(
      "Private data must be outside the checkout in a literal path",
    );
  // Do not resolve an unknown data link to establish isolation by assumption.
  try {
    if (lstatSync(join(root, ".kiki-dev")).isSymbolicLink())
      throw new Error("Cannot establish isolation from linked default data");
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  if (
    process.env.RUNNER_TEMP &&
    inside(realpathSync(process.env.RUNNER_TEMP), canonical)
  )
    throw new Error(
      "Private data must survive runner temporary-directory cleanup",
    );
  return canonical;
}

export function allocateJobData(root, kind, parent = tmpdir()) {
  if (!["rust", "e2e"].includes(kind))
    throw new Error("Unknown native data kind");
  const base = isolatedParent(root, parent);
  // Atomic exclusive allocation is the ownership proof; ambient KIKI_DATA_DIR
  // never supplies a path or permits adoption of an existing directory.
  const allocationRoot = mkdtempSync(join(base, `kiki-ci-${kind}-`));
  const dataPath =
    kind === "rust" ? allocationRoot : join(allocationRoot, "data");
  if (kind === "e2e") assertDataAbsent(dataPath);
  return { allocationRoot, dataPath };
}

export function assertSelectedDataAvailable(root, data) {
  if (!isAbsolute(data)) throw new Error("Selected data must be absolute");
  isolatedParent(root, dirname(data));
  assertDataAbsent(data);
}

function prepareJob(root, kind) {
  const files = ["GITHUB_ENV", "GITHUB_OUTPUT", "GITHUB_STEP_SUMMARY"];
  if (files.some((key) => !process.env[key]))
    throw new Error("CI job environment/output/summary files are required");
  cleanNativeWorkspace(root);
  const { allocationRoot, dataPath } = allocateJobData(root, kind);
  console.log(`Retained job-owned native data allocation: ${allocationRoot}`);
  appendFileSync(process.env.GITHUB_ENV, `KIKI_DATA_DIR=${dataPath}\n`);
  appendFileSync(process.env.GITHUB_OUTPUT, `data_path=${dataPath}\n`);
  appendFileSync(
    process.env.GITHUB_STEP_SUMMARY,
    `Native ${kind} data: ${dataPath}\nRetained allocation: ${allocationRoot}\nNo automatic deletion; runner owner must verify quiescence before retirement.\n`,
  );
}

export function cleanNativeWorkspace(root) {
  const top = execFileSync("git", ["rev-parse", "--show-toplevel"], {
    cwd: root,
    encoding: "utf8",
  }).trim();
  if (realpathSync(root) !== realpathSync(top))
    throw new Error("Native cleanup requires the exact Git workspace root");
  // Defense in depth: never remove data even if it appears after preflight.
  execFileSync("git", ["clean", "-ffdx", "-e", "target", "-e", ".kiki-dev"], {
    cwd: root,
    stdio: "inherit",
  });
}

export function prepareNativeWorkspace(root) {
  assertNativeWorkspaceAvailable(root);
  cleanNativeWorkspace(root);
  assertNativeWorkspaceAvailable(root);
}

if (
  process.argv[1] &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
) {
  const root = dirname(dirname(fileURLToPath(import.meta.url)));
  if (![3, 4].includes(process.argv.length))
    throw new Error("Expected --prepare or --check-only");
  if (process.argv[2] !== "--check-only" && process.argv.length !== 3)
    throw new Error("Unexpected native workspace arguments");
  if (process.argv[2] === "--prepare") prepareNativeWorkspace(root);
  else if (process.argv[2] === "--prepare-rust") prepareJob(root, "rust");
  else if (process.argv[2] === "--prepare-e2e") prepareJob(root, "e2e");
  else if (process.argv[2] === "--check-only")
    if (process.argv[3]) assertSelectedDataAvailable(root, process.argv[3]);
    else assertNativeWorkspaceAvailable(root);
  else throw new Error("Expected --prepare or --check-only");
}
