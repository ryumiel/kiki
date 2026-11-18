import { execFileSync } from "node:child_process";
import { copyFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const target = process.env.TAURI_ENV_TARGET_TRIPLE;
if (
  process.platform !== "win32" ||
  !/^(x86_64|i686|aarch64)-pc-windows-(msvc|gnu|gnullvm)$/.test(target ?? "")
)
  throw new Error(
    "Building the Windows preview requires the Windows Tauri target triple",
  );

const staging = join(root, "target", "desktop-preview");
execFileSync(
  "cargo",
  [
    "build",
    "--locked",
    "--release",
    "--target",
    target,
    "--target-dir",
    staging,
    "--package",
    "kiki-vr-compositor",
    "--bin",
    "preview",
  ],
  { cwd: root, stdio: "inherit" },
);
copyFileSync(
  join(staging, target, "release", "preview.exe"),
  join(staging, "preview.exe"),
);
