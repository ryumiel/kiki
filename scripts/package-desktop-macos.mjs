import { execFileSync } from "node:child_process";
import {
  accessSync,
  constants,
  mkdirSync,
  mkdtempSync,
  rmSync,
  statSync,
} from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const nativeTargets = {
  arm64: "aarch64-apple-darwin",
  x64: "x86_64-apple-darwin",
};
const target = nativeTargets[process.arch];
if (process.platform !== "darwin" || !target) {
  throw new Error("Packaging Kiki for macOS requires a native macOS toolchain");
}

const [first, ...remaining] = process.argv.slice(2);
const hostOutput = first === "--host-output";
const args = hostOutput ? remaining : process.argv.slice(2);
const repository = fileURLToPath(new URL("../", import.meta.url));
const rio = join(repository, "kiki-rio");
const stage = join(rio, "target", "tauri");
mkdirSync(stage, { recursive: true });
const scratch = mkdtempSync(join(stage, "build-"));
try {
  const sidecar = join(scratch, "kiki-rio");
  execFileSync(
    "go",
    ["build", "-o", `${sidecar}-${target}`, "./cmd/kiki-rio"],
    {
      cwd: rio,
      env: {
        ...process.env,
        GOOS: "darwin",
        GOARCH: process.arch === "arm64" ? "arm64" : "amd64",
        CGO_ENABLED: "1",
      },
      stdio: "inherit",
    },
  );
  execFileSync(
    process.execPath,
    [
      "desktop/node_modules/@tauri-apps/cli/tauri.js",
      "build",
      ...(hostOutput ? [] : ["--target", target]),
      "--config",
      JSON.stringify({ bundle: { externalBin: [sidecar] } }),
      ...args,
    ],
    { cwd: repository, stdio: "inherit" },
  );
  if (!args.includes("--no-bundle")) {
    const output = resolve(
      repository,
      process.env.CARGO_TARGET_DIR ?? "target",
    );
    const bundled = join(
      output,
      ...(hostOutput ? [] : [target]),
      args.includes("--debug") ? "debug" : "release",
      "bundle/macos/Kiki.app/Contents/MacOS/kiki-rio",
    );
    if (!statSync(bundled).isFile()) {
      throw new Error("Packaged macOS Go Rio sidecar is not a regular file");
    }
    accessSync(bundled, constants.X_OK);
  }
} finally {
  rmSync(scratch, { recursive: true });
}
