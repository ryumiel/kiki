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

function buildRioSidecar(stage) {
  const architectures = {
    "aarch64-apple-darwin": "arm64",
    "x86_64-apple-darwin": "amd64",
  };
  const targetPrefix = /^(?:--target(?:=|$)|-[vd]*t=?)/;
  const targetIndex = cliArgs.findIndex((arg) => targetPrefix.test(arg));
  const attachedTarget = cliArgs[targetIndex]?.replace(targetPrefix, "");
  const explicitTarget =
    targetIndex < 0 ? undefined : attachedTarget || cliArgs[targetIndex + 1];
  // Without an explicit target, Cargo's host or build.target configuration
  // selects the filename. Stage every supported target in that case.
  const target =
    explicitTarget ?? env.CARGO_BUILD_TARGET ?? "universal-apple-darwin";
  const sidecar = join(stage, "kiki-rio");
  const universal = target === "universal-apple-darwin";
  const targets = universal ? Object.keys(architectures) : [target];
  const binaries = targets.map((triple) => {
    if (!Object.hasOwn(architectures, triple)) {
      throw new Error(`Unsupported macOS Rio sidecar target: ${triple}`);
    }
    const binary = `${sidecar}-${triple}`;
    // A distribution sidecar uses the account endpoint even if the local
    // environment enables verification build tags through GOFLAGS.
    execFileSync("go", ["build", "-tags=", "-o", binary, "./cmd/kiki-rio"], {
      cwd: join(repository, "kiki-rio"),
      env: {
        ...env,
        GOOS: "darwin",
        GOARCH: architectures[triple],
        CGO_ENABLED: "1",
      },
      stdio: "inherit",
    });
    return binary;
  });
  if (universal) {
    execFileSync(
      "lipo",
      ["-create", ...binaries, "-output", `${sidecar}-${target}`],
      {
        stdio: "inherit",
      },
    );
  }
  return sidecar;
}

const skipStaging = cliArgs.some(
  (arg) =>
    ["--no-bundle", "--help", "--version"].includes(arg) ||
    /^-[vd]*[hV][vdhV]*$/.test(arg),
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
    const sidecar = buildRioSidecar(stage);
    // Tauri applies config overlays in argument order. The package's framework
    // list must include the same Vosk copy the executables linked against.
    tauriBuild([
      "--config",
      JSON.stringify({
        bundle: {
          externalBin: [sidecar],
          macOS: { frameworks: [library] },
        },
      }),
    ]);
  } finally {
    rmSync(stage, { recursive: true, force: true });
  }
}
