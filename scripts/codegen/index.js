#!/usr/bin/env node
import path from "node:path";
import { fileURLToPath } from "node:url";
import { generateEnums } from "./generate-enums.js";
import { generateTypes } from "./generate-types.js";
import { runStaged } from "./staging.js";

const sourceRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);

export function generateContracts({
  check = false,
  root = sourceRoot,
  ...options
} = {}) {
  return runStaged({
    sourceRoot: root,
    pipeline: "json",
    check,
    regenerateCommand: "npm --prefix rio run generate:contracts",
    async generate(staging) {
      generateEnums(root, staging);
      await generateTypes(root, staging);
    },
    ...options,
  });
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const args = process.argv.slice(2);
  if (args.length && (args.length !== 1 || args[0] !== "--check")) {
    console.error("usage: node scripts/codegen/index.js [--check]");
    process.exitCode = 1;
  } else {
    generateContracts({ check: args.includes("--check") }).then(
      () =>
        console.log(
          args.length ? "JSON codegen check passed." : "JSON codegen complete.",
        ),
      (error) => {
        console.error(error);
        process.exitCode = 1;
      },
    );
  }
}
