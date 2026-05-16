#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { generateEnums } from "./generate-enums.js";
import { generateTypes } from "./generate-types.js";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const rootDir = path.resolve(__dirname, "../..");

const isCheck = process.argv.includes("--check");

/**
 * Files that codegen writes to. Each entry is checked for drift in --check mode.
 *
 * The three ts-rs payload files are produced by `cargo test` (ts-rs export
 * tests) and then mutated by `injectTsRsImports()`. Including them here lets
 * --check guard against hand-edits or stale committed state diverging from
 * what the injector's static map produces.
 */
const outputFiles = [
  path.join(rootDir, "rio", "src", "contracts", "index.ts"),
  path.join(rootDir, "crates", "kiki-core", "src", "contracts", "mod.rs"),
  path.join(rootDir, "rio", "src", "contracts", "generated-types.ts"),
  path.join(rootDir, "desktop", "src", "contracts", "generated-types.ts"),
  path.join(rootDir, "desktop", "src", "contracts", "CommsChangedPayload.ts"),
  path.join(
    rootDir,
    "desktop",
    "src",
    "contracts",
    "ConnectivityChangedPayload.ts",
  ),
  path.join(
    rootDir,
    "desktop",
    "src",
    "contracts",
    "FlightContextChangedPayload.ts",
  ),
];

async function main() {
  if (isCheck) {
    // Save current committed content for comparison.
    const before = new Map();
    for (const file of outputFiles) {
      if (fs.existsSync(file)) {
        before.set(file, fs.readFileSync(file, "utf8"));
      }
    }

    /** Restore all saved files to their original content. */
    function restoreFiles() {
      for (const [file, content] of before) {
        fs.writeFileSync(file, content, "utf8");
      }
      // Remove files that were created but didn't exist before.
      for (const file of outputFiles) {
        if (!before.has(file) && fs.existsSync(file)) {
          fs.unlinkSync(file);
        }
      }
    }

    let driftDetected = false;
    try {
      // Run codegen in place. Inject runs before format so Biome can
      // reformat the prepended `import type` line into the committed
      // multi-line shape, keeping ts-rs payload files stable across
      // `cargo test` regeneration.
      generateEnums(rootDir);
      await generateTypes(rootDir);
      formatRustOutputs(rootDir);
      injectTsRsImports();
      formatTsOutputs(rootDir);

      // Compare outputs.
      for (const file of outputFiles) {
        const hadBefore = before.has(file);
        const existsNow = fs.existsSync(file);

        if (!hadBefore && !existsNow) continue;

        if (hadBefore && !existsNow) {
          console.error(
            `Codegen drift: ${path.relative(rootDir, file)} was removed by codegen.`,
          );
          driftDetected = true;
          continue;
        }

        if (!hadBefore && existsNow) {
          console.error(
            `Codegen drift: ${path.relative(rootDir, file)} was created by codegen but is not committed.`,
          );
          driftDetected = true;
          continue;
        }

        const beforeContent = before.get(file);
        const afterContent = fs.readFileSync(file, "utf8");
        if (beforeContent !== afterContent) {
          console.error(
            `Codegen drift detected in ${path.relative(rootDir, file)}. Run 'npm run generate:contracts' to update.`,
          );
          driftDetected = true;
        }
      }
    } finally {
      restoreFiles();
    }

    if (driftDetected) {
      process.exit(1);
    }

    console.log("Codegen check passed: all outputs up to date.");
    process.exit(0);
  }

  // Normal mode: generate in place. Inject runs before format so
  // Biome can reformat the prepended `import type` line.
  generateEnums(rootDir);
  await generateTypes(rootDir);
  formatRustOutputs(rootDir);
  injectTsRsImports();
  formatTsOutputs(rootDir);
  console.log("Codegen complete.");
}

/**
 * Run Biome format on the TypeScript output files so committed output is
 * always Biome-formatted and `npm run format:web:check` never flags drift.
 *
 * The ts-rs payload files are included because `cargo test` regenerates
 * them with single-line imports while the committed shape is multi-line
 * (Biome organize-imports + line-width). Without this step, a fresh
 * `cargo test` run followed by codegen would produce committed-vs-output
 * drift even when the contract is identical.
 */
function formatTsOutputs(rootDir) {
  const tsFiles = [
    path.join(rootDir, "rio", "src", "contracts", "index.ts"),
    path.join(rootDir, "rio", "src", "contracts", "generated-types.ts"),
    path.join(rootDir, "desktop", "src", "contracts", "generated-types.ts"),
    // ts-rs payload files (cargo test regenerates them as single-line;
    // the committed shape is Biome-formatted multi-line).
    path.join(rootDir, "desktop", "src", "contracts", "DesktopErrorCode.ts"),
    path.join(rootDir, "desktop", "src", "contracts", "DesktopErrorKind.ts"),
    path.join(rootDir, "desktop", "src", "contracts", "CommsChangedPayload.ts"),
    path.join(
      rootDir,
      "desktop",
      "src",
      "contracts",
      "ConnectivityChangedPayload.ts",
    ),
    path.join(
      rootDir,
      "desktop",
      "src",
      "contracts",
      "FlightContextChangedPayload.ts",
    ),
  ].filter((f) => fs.existsSync(f));
  if (tsFiles.length === 0) return;
  const biomeCli = fileURLToPath(
    import.meta.resolve("@biomejs/biome/bin/biome"),
  );
  execFileSync(process.execPath, [biomeCli, "format", "--write", ...tsFiles], {
    cwd: rootDir,
    stdio: "ignore",
  });
}

/**
 * Run cargo fmt on the Rust output file so committed output is always
 * rustfmt-formatted and `cargo fmt --check` never flags drift.
 */
function formatRustOutputs(rootDir) {
  const rsFile = path.join(
    rootDir,
    "crates",
    "kiki-core",
    "src",
    "contracts",
    "mod.rs",
  );
  if (!fs.existsSync(rsFile)) return;
  try {
    execFileSync("cargo", ["fmt", "--", rsFile], {
      cwd: rootDir,
      stdio: "pipe",
    });
  } catch (err) {
    if (err.code === "ENOENT") {
      console.warn(
        "Warning: cargo fmt not found — Rust output may not be formatted",
      );
    } else {
      throw new Error(
        `cargo fmt failed on ${path.relative(rootDir, rsFile)}: ${err.stderr?.toString().trim() || err.message}`,
      );
    }
  }
}

/**
 * Run the post-codegen ts-rs import injector. ts-rs emits
 * `#[ts(type = "...")]` override strings verbatim with no import; this
 * step prepends `import type { ... } from './generated-types';` lines
 * based on the static map in inject-tsrs-imports.js. Idempotent.
 */
function injectTsRsImports() {
  const script = path.join(__dirname, "inject-tsrs-imports.js");
  if (!fs.existsSync(script)) return;
  execFileSync(process.execPath, [script], { cwd: rootDir, stdio: "inherit" });
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
