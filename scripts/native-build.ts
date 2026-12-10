import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import path from "node:path";
import buildEvidence from "./apple-build-evidence.cjs";

const root = path.resolve(__dirname, "..");

export function builtBinary(args: string[], expected: string): string {
  const command = ["cargo", ...args, "--locked", "--message-format=json"];
  const captureDirectory = process.env.KIKI_APPLE_BUILD_CAPTURE_DIR;
  const invocation = {
    checkout: process.env.KIKI_APPLE_BUILD_CAPTURE_CHECKOUT ?? "",
    host: process.env.KIKI_APPLE_BUILD_CAPTURE_HOST ?? "",
    cwd: root,
    command,
  };
  if (captureDirectory)
    buildEvidence.validateBuildCapture(captureDirectory, expected, invocation);
  const result = spawnSync(command[0], command.slice(1), {
    cwd: root,
    env: {
      PATH: process.env.PATH,
      HOME: process.env.HOME,
      CARGO_HOME: process.env.CARGO_HOME,
      RUSTUP_HOME: process.env.RUSTUP_HOME,
      CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR,
      VOSK_LIB_DIR: process.env.VOSK_LIB_DIR,
      TMPDIR: process.env.TMPDIR,
      SDKROOT: process.env.SDKROOT,
      MACOSX_DEPLOYMENT_TARGET: process.env.MACOSX_DEPLOYMENT_TARGET,
      DEVELOPER_DIR: process.env.DEVELOPER_DIR,
      CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE,
      CARGO_INCREMENTAL: process.env.CARGO_INCREMENTAL,
      RUSTC_WRAPPER: process.env.RUSTC_WRAPPER,
      RUSTC_WORKSPACE_WRAPPER: process.env.RUSTC_WORKSPACE_WRAPPER,
      CARGO_BUILD_JOBS: "2",
    },
    encoding: "utf8",
    timeout: 600_000,
    maxBuffer: 64 * 1024 * 1024,
  });
  if (captureDirectory) {
    // The owning parent exclusively allocated this per-transport directory.
    // Preserve even failed build output; only successful compilation gets a receipt.
    buildEvidence.retainBuildOutput(
      captureDirectory,
      expected,
      result.stdout ?? "",
      result.stderr ?? "",
    );
  }
  if (result.error || result.status !== 0 || result.signal !== null)
    throw new Error(
      `${expected} build failed: ${String(result.error ?? result.stderr).slice(-4096)}`,
    );
  const artifacts = result.stdout.split("\n").flatMap((line) => {
    try {
      const value = JSON.parse(line);
      return value.reason === "compiler-artifact" &&
        value.executable &&
        value.target?.name === expected
        ? [value.executable as string]
        : [];
    } catch {
      return [];
    }
  });
  assert.equal(
    artifacts.length,
    1,
    `${expected} build emitted ambiguous executable artifacts`,
  );
  const binary = artifacts[0];
  if (!binary || !path.isAbsolute(binary) || !existsSync(binary))
    throw new Error(`${expected} build emitted no executable artifact`);
  if (captureDirectory)
    buildEvidence.saveBuildCapture(
      captureDirectory,
      expected,
      invocation,
      { code: result.status, signal: result.signal },
      binary,
    );
  return binary;
}
