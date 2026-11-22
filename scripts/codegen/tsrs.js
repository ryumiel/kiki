#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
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
  {
    run = execFileSync,
    platform = process.platform,
    windowsWorkspace = false,
  } = {},
) {
  if (windowsWorkspace && platform !== "win32")
    throw new Error("The Windows workspace exporter requires a Windows host");
  const parent = path.join(invocation, "rust");
  fs.mkdirSync(parent);
  // Match the package selection of the preceding Windows workspace tests so
  // Cargo can reuse their linked desktop test binary.
  const packages = windowsWorkspace
    ? [
        "--workspace",
        "--exclude",
        "kiki-api",
        "--exclude",
        "kiki-dcs",
        "--exclude",
        "kiki-test-util",
        "--exclude",
        "kiki-core",
      ]
    : ["-p", "kiki-desktop"];
  const args = ["test", "--locked", ...packages, "--bin", "kiki-desktop"];
  if (platform === "darwin")
    args.push("--no-default-features", "--target", "aarch64-apple-darwin");
  args.push(
    "contract_exports::export_bindings",
    "--",
    "--exact",
    "--nocapture",
  );
  run("cargo", args, {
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

export function generateTsrs({
  check = false,
  windowsWorkspace = false,
  root = sourceRoot,
  ...options
} = {}) {
  return runStaged({
    sourceRoot: root,
    pipeline: "tsrs",
    check,
    regenerateCommand: "npm run generate:tsrs",
    generate: (staging, invocation) =>
      exportRust(staging, invocation, root, { windowsWorkspace }),
    ...options,
  });
}

if (
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)
) {
  const args = process.argv.slice(2);
  const [mode] = args;
  if (
    args.length > 1 ||
    (mode !== undefined &&
      mode !== "--check" &&
      mode !== "--check-windows-workspace")
  ) {
    console.error(
      "usage: node scripts/codegen/tsrs.js [--check | --check-windows-workspace]",
    );
    process.exitCode = 1;
  } else {
    generateTsrs({
      check: args.length === 1,
      windowsWorkspace: mode === "--check-windows-workspace",
    }).then(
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
