import { execFileSync } from "node:child_process";
import { copyFileSync, lstatSync, mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

if (process.platform !== "darwin") {
  throw new Error("Building the macOS desktop bundle requires macOS");
}

const repository = fileURLToPath(new URL("../", import.meta.url));
const args = process.argv.slice(2);
const runnerSeparator = args.indexOf("--");
const cliArgs = runnerSeparator === -1 ? args : args.slice(0, runnerSeparator);
const runnerArgs = runnerSeparator === -1 ? [] : args.slice(runnerSeparator);
const env = { ...process.env };
delete env.KIKI_MACOS_VOSK_STAGE;

function tauriBuild(config) {
  execFileSync(
    process.execPath,
    [
      "desktop/node_modules/@tauri-apps/cli/tauri.js",
      "build",
      ...cliArgs,
      ...config,
      ...runnerArgs,
    ],
    { cwd: repository, env, stdio: "inherit" },
  );
}

const skipStaging = cliArgs.some(
  (arg) =>
    ["--no-bundle", "--help", "--version"].includes(arg) ||
    /^-v*[hV]v*$/.test(arg),
);
if (skipStaging) {
  tauriBuild([]);
} else {
  const vosk = "libvosk.dylib";
  const source = resolve(
    repository,
    "crates/kiki-speech",
    env.VOSK_LIB_DIR ?? "../../third_party/vosk-osx-universal2-0.3.44",
    vosk,
  );
  if (!lstatSync(source).isFile()) {
    throw new Error(`The macOS Vosk input is not a regular file: ${source}`);
  }

  const stage = mkdtempSync(join(tmpdir(), "kiki-macos-bundle-"));
  try {
    const library = join(stage, vosk);
    copyFileSync(source, library);
    execFileSync(
      "install_name_tool",
      ["-id", `@executable_path/../Frameworks/${vosk}`, library],
      { stdio: "inherit" },
    );
    env.KIKI_MACOS_VOSK_STAGE = stage;
    // Tauri applies config overlays in argument order. The package's framework
    // list must include the same Vosk copy the executables linked against.
    tauriBuild([
      "--config",
      JSON.stringify({ bundle: { macOS: { frameworks: [library] } } }),
    ]);
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}
