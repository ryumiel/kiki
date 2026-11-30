import { execFileSync } from "node:child_process";
import { mkdirSync, mkdtempSync, renameSync, rmdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const architectures = new Map([
  ["x86_64", { nsis: "x64", go: "amd64" }],
  ["i686", { nsis: "x86", go: "386" }],
  ["aarch64", { nsis: "arm64", go: "arm64" }],
]);
const target = /^(x86_64|i686|aarch64)-pc-windows-(msvc|gnu|gnullvm)$/.exec(
  process.env.TAURI_ENV_TARGET_TRIPLE ?? "",
);
if (process.platform !== "win32" || !target) {
  throw new Error("Bundling Kiki Rio requires a Windows Tauri target triple");
}

const repository = fileURLToPath(new URL("../", import.meta.url));
const architecture = architectures.get(target[1]);
const staging = join(repository, "target", "desktop-rio", architecture.nsis);
mkdirSync(staging, { recursive: true });
const build = mkdtempSync(join(staging, "build-"));
const executable = join(build, "kiki-rio.exe");
try {
  execFileSync("go", ["build", "-o", executable, "./cmd/kiki-rio"], {
    cwd: join(repository, "kiki-rio"),
    env: {
      ...process.env,
      GOOS: "windows",
      GOARCH: architecture.go,
      CGO_ENABLED: "0",
    },
    stdio: "inherit",
  });
  renameSync(executable, join(staging, "kiki-rio.exe"));
} finally {
  rmSync(executable, { force: true });
  rmdirSync(build);
}
