import assert from "node:assert/strict";
import { mkdtempSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import peer from "../rio/scripts/prepare-core-peer.cjs";
import products from "../rio/scripts/prepare-portable-products.cjs";
import { nativeSmoke } from "./apple-native-smoke.mjs";

// Reuse the existing POSIX lifecycle assertions; no second process manager.
// Callers choose dev or release explicitly and must provide matching receipts.
export async function portableLifecycles({
  root = process.cwd(),
  diagnostics,
  profile = "dev",
  env = process.env,
}) {
  assert(
    ["linux", "darwin"].includes(process.platform),
    "Portable lifecycle requires a POSIX host",
  );
  const workspace = resolve(root);
  const expected = peer.facts(workspace, undefined, env);
  const selected = products.verifyPortableProducts({
    root: workspace,
    env,
    profile,
  });
  const output = mkdtempSync(join(resolve(diagnostics), "portable-lifecycle-"));
  const records = [];
  for (const product of selected)
    records.push(
      await nativeSmoke({
        name: product.name,
        executable: product.executable,
        diagnostics: output,
        workspace,
      }),
    );
  assert.deepEqual(
    peer.facts(workspace, undefined, env),
    expected,
    "Portable lifecycle source/host changed",
  );
  return {
    checkout: expected.checkout,
    profile,
    target: expected.host,
    diagnostics: output,
    records,
  };
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  assert(
    process.argv.length === 3 ||
      (process.argv.length === 4 && process.argv[3] === "--release"),
    "Usage: node scripts/portable-lifecycle.mjs <existing-diagnostics-parent> [--release]",
  );
  console.log(
    JSON.stringify(
      await portableLifecycles({
        diagnostics: process.argv[2],
        profile: process.argv[3] === "--release" ? "release" : "dev",
      }),
    ),
  );
}
