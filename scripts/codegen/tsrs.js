#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import cargoTimings from "../cargo-timings.cjs";
import { runInjector } from "./inject-tsrs-imports.js";
import { runStaged } from "./staging.js";

const sourceRoot = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../..",
);

export function exportRust(
  staging,
  invocation,
  root,
  run = execFileSync,
  platform = process.platform,
) {
  const parent = path.join(invocation, "rust");
  fs.mkdirSync(parent);
  const args = [
    "test",
    "--locked",
    "-p",
    "kiki-desktop-contracts",
    "--lib",
    "--no-default-features",
    "--features",
    "typegen",
    ...(platform === "darwin" ? ["--target", "aarch64-apple-darwin"] : []),
    "--",
    "--nocapture",
  ];
  run("cargo", cargoTimings(args), {
    cwd: root,
    stdio: "inherit",
    env: { ...process.env, KIKI_TSRS_STAGE_PARENT: parent },
  });
  const children = fs.readdirSync(parent);
  if (children.length !== 1)
    throw new Error("Expected one private Rust export directory");
  const exported = path.join(parent, children[0]);
  const metadata = fs.lstatSync(exported);
  if (!metadata.isDirectory() || metadata.isSymbolicLink())
    throw new Error("Invalid Rust staging directory");
  const contracts = path.join(staging, "desktop/src/contracts");
  fs.mkdirSync(contracts, { recursive: true });
  fs.cpSync(exported, contracts, { recursive: true, dereference: false });
  const result = runInjector({ contractsDir: contracts });
  if (result.exitCode !== 0)
    throw new Error("Staged ts-rs import injection failed");
}

export async function generateTsrs({
  check = false,
  root = sourceRoot,
  ...options
} = {}) {
  return runStaged({
    sourceRoot: root,
    pipeline: "tsrs",
    check,
    regenerateCommand: "npm run generate:tsrs",
    generate: (staging, invocation) => exportRust(staging, invocation, root),
    ...options,
  });
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const args = process.argv.slice(2);
  if (args.length && (args.length !== 1 || args[0] !== "--check")) {
    console.error("usage: node scripts/codegen/tsrs.js [--check]");
    process.exitCode = 1;
  } else {
    generateTsrs({ check: args.includes("--check") }).then(
      () =>
        console.log(
          args.length ? "ts-rs check passed." : "ts-rs generation complete.",
        ),
      (error) => {
        console.error(error);
        process.exitCode = 1;
      },
    );
  }
}
