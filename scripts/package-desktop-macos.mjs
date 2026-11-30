import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const nativeTargets = {
  arm64: "aarch64-apple-darwin",
  x64: "x86_64-apple-darwin",
};
const target = nativeTargets[process.arch];
if (process.platform !== "darwin" || !target) {
  throw new Error("Packaging Kiki for macOS requires a native macOS toolchain");
}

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
      "--target",
      target,
      "--config",
      JSON.stringify({ bundle: { externalBin: [sidecar] } }),
      ...process.argv.slice(2),
    ],
    { cwd: repository, stdio: "inherit" },
  );
} finally {
  rmSync(scratch, { recursive: true });
}
