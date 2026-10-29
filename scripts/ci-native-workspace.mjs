import { execFileSync } from "node:child_process";
import { lstatSync, realpathSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export function assertNativeWorkspaceAvailable(root) {
  const data = join(root, ".kiki-dev");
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
  if (process.argv.length !== 3)
    throw new Error("Expected --prepare or --check-only");
  if (process.argv[2] === "--prepare") prepareNativeWorkspace(root);
  else if (process.argv[2] === "--check-only")
    assertNativeWorkspaceAvailable(root);
  else throw new Error("Expected --prepare or --check-only");
}
