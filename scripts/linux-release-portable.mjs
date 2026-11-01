import assert from "node:assert/strict";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import products from "../rio/scripts/prepare-portable-products.cjs";
import { portableLifecycles } from "./portable-lifecycle.mjs";

// Run inside the Release controller's owned command. The shared producer owns
// Cargo selection and receipts; the shared lifecycle owns native assertions.
assert.equal(process.platform, "linux");
assert.equal(process.argv.length, 3);
const diagnostics = resolve(process.argv[2]);
mkdirSync(diagnostics);
assert.equal(
  process.env.KIKI_PORTABLE_PRODUCTS_MANIFEST,
  join(dirname(diagnostics), "portable-products.json"),
);
assert(
  !existsSync(process.env.KIKI_PORTABLE_PRODUCTS_MANIFEST),
  "Release refuses an existing portable receipt",
);
products.preparePortableProducts({
  profile: "release",
  onBuildOutput(result) {
    writeFileSync(
      join(diagnostics, "cargo.stdout.jsonl"),
      result.stdout ?? "",
      {
        flag: "wx",
      },
    );
    writeFileSync(join(diagnostics, "cargo.stderr.log"), result.stderr ?? "", {
      flag: "wx",
    });
    writeFileSync(
      join(diagnostics, "outcome.json"),
      JSON.stringify({
        status: result.status,
        signal: result.signal,
        error: result.error?.message ?? null,
      }),
      { flag: "wx" },
    );
  },
});
console.log(
  JSON.stringify(await portableLifecycles({ diagnostics, profile: "release" })),
);
