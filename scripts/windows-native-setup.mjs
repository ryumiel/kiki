import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  lstatSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, win32 } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const voskFiles = [
  "libvosk.dll",
  "libgcc_s_seh-1.dll",
  "libstdc++-6.dll",
  "libwinpthread-1.dll",
  "libvosk.lib",
];

export function assertHostedWindows(env, platform, arch) {
  if (
    platform !== "win32" ||
    arch !== "x64" ||
    env.RUNNER_ENVIRONMENT !== "github-hosted" ||
    env.RUNNER_OS !== "Windows" ||
    env.RUNNER_ARCH !== "X64"
  )
    throw new Error("Native setup requires GitHub-hosted Windows X64");
}

export function assertWindowsRunner(env, platform, arch) {
  if (
    env.KIKI_WINDOWS_RUNNER_MODE === "ordinary" &&
    env.RUNNER_ENVIRONMENT === "self-hosted" &&
    env.RUNNER_OS === "Windows" &&
    env.RUNNER_ARCH === "X64" &&
    env.RUNNER_NAME === "TORRENTNANO" &&
    platform === "win32" &&
    arch === "x64"
  )
    return;
  assertHostedWindows(env, platform, arch);
}

export function cacheConfiguration(env, head) {
  if (!["true", "false"].includes(env.KIKI_CACHE_WRITE))
    throw new Error("cache-write must be true or false");
  if (!/^[a-zA-Z0-9_-]{1,100}$/.test(env.KIKI_CACHE_NAMESPACE ?? ""))
    throw new Error("Invalid compiler cache namespace");
  const write = env.KIKI_CACHE_WRITE === "true";
  const service = env.RUNNER_ENVIRONMENT === "self-hosted";
  const trustedEvent =
    env.GITHUB_EVENT_NAME === "push" ||
    (!service && env.GITHUB_EVENT_NAME === "workflow_dispatch");
  if (
    write &&
    (!trustedEvent ||
      env.GITHUB_REF !== "refs/heads/main" ||
      !/^[a-f0-9]{40}$/.test(head) ||
      head !== env.GITHUB_SHA)
  )
    throw new Error(
      "Compiler cache writes require the exact trusted main head",
    );
  const compiler = {
    CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER:
      env.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER ?? "lld-link",
    CARGO_INCREMENTAL: "0",
    RUSTC_WRAPPER: "sccache",
  };
  if (service) {
    if (!/^[a-z]:[\\/][^\r\n]+$/i.test(env.LOCALAPPDATA ?? ""))
      throw new Error("The Windows service requires an absolute LOCALAPPDATA");
    return {
      ...compiler,
      SCCACHE_DIR: win32.join(
        env.LOCALAPPDATA,
        "Kiki",
        "sccache",
        env.KIKI_CACHE_NAMESPACE,
      ),
      SCCACHE_CACHE_SIZE: "10G",
      SCCACHE_LOCAL_RW_MODE: write ? "READ_WRITE" : "READ_ONLY",
      // A nonempty GHA version enables the remote backend even with ENABLED=false.
      SCCACHE_GHA_ENABLED: "false",
      SCCACHE_GHA_VERSION: "",
      SCCACHE_GHA_RW_MODE: "READ_ONLY",
    };
  }
  return {
    ...compiler,
    SCCACHE_GHA_ENABLED: "true",
    SCCACHE_GHA_RW_MODE: write ? "READ_WRITE" : "READ_ONLY",
    SCCACHE_GHA_VERSION: env.KIKI_CACHE_NAMESPACE,
  };
}

export function inspectVosk(directory) {
  return voskFiles.map((name) => {
    const path = join(directory, name);
    const metadata = lstatSync(path);
    if (!metadata.isFile() || metadata.size === 0)
      throw new Error(
        `Required Vosk asset is not a nonempty regular file: ${name}`,
      );
    const bytes = readFileSync(path);
    if (
      bytes
        .subarray(0, 64)
        .toString("utf8")
        .startsWith("version https://git-lfs.github.com/spec/")
    )
      throw new Error(
        `Required Vosk asset is an unmaterialized LFS pointer: ${name}`,
      );
    return { name, bytes: metadata.size };
  });
}

export function webviewVersions(rows) {
  const versions = (Array.isArray(rows) ? rows : [rows]).filter(
    (value) => typeof value === "string" && /^\d+(\.\d+){3}$/.test(value),
  );
  return versions.filter((value) => value !== "0.0.0.0");
}

function command(file, args) {
  return execFileSync(file, args, {
    cwd: root,
    encoding: "utf8",
    timeout: 30_000,
    maxBuffer: 1024 * 1024,
    windowsHide: true,
  }).trim();
}

function verify() {
  if (!["true", "false"].includes(process.env.KIKI_REQUIRE_WEBVIEW2))
    throw new Error("require-webview2 must be true or false");
  const evidence = {
    candidate: command("git", ["rev-parse", "HEAD"]),
    runnerEnvironment: process.env.RUNNER_ENVIRONMENT,
    runnerName: process.env.RUNNER_NAME,
    image: process.env.ImageOS,
    imageVersion: process.env.ImageVersion,
    msvc: process.env.VCToolsVersion,
    windowsSdk: process.env.WindowsSDKVersion,
    tools: {},
    vosk: [],
    webview2: [],
    status: "failed",
  };
  mkdirSync(join(root, "logs"), { recursive: true });
  try {
    if (
      (evidence.runnerEnvironment === "github-hosted" &&
        (!evidence.image || !evidence.imageVersion)) ||
      !evidence.msvc ||
      !evidence.windowsSdk
    )
      throw new Error("Hosted image/MSVC/Windows SDK provenance is missing");
    for (const [file, args] of [
      ["whoami", []],
      ["node", ["--version"]],
      ["rustc", ["--version", "--verbose"]],
      ["cargo", ["--version"]],
      ["cmake", ["--version"]],
      ["ctest", ["--version"]],
      ["sccache", ["--version"]],
      ["where.exe", ["cl.exe"]],
      ["where.exe", ["link.exe"]],
      [
        "where.exe",
        [process.env.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER ?? "lld-link"],
      ],
    ])
      evidence.tools[[file, ...args].join(" ")] = command(file, args);
    if (evidence.runnerEnvironment === "self-hosted") {
      const stats = JSON.parse(
        command("sccache", ["--show-stats", "--stats-format", "json"]),
      );
      const expectedMode =
        process.env.SCCACHE_LOCAL_RW_MODE === "READ_WRITE"
          ? "ReadWrite"
          : "ReadOnly";
      evidence.compilerCache = {
        expectedDirectory: process.env.SCCACHE_DIR,
        expectedMode,
        location: stats.cache_location ?? null,
        mode: stats.effective_cache_mode ?? null,
      };
      const prefix = "Local disk: ";
      if (
        !stats.cache_location?.startsWith(prefix) ||
        win32
          .normalize(JSON.parse(stats.cache_location.slice(prefix.length)))
          .toLowerCase() !==
          win32.normalize(process.env.SCCACHE_DIR).toLowerCase() ||
        stats.effective_cache_mode !== expectedMode
      )
        throw new Error(
          "sccache did not select the configured Windows service cache",
        );
    }
    evidence.vosk = inspectVosk(join(root, "third_party", "vosk-win64-0.3.45"));
    // Microsoft documents these runtime keys independently of Edge installation.
    const registry = command("powershell.exe", [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      "$ErrorActionPreference='Stop'; $id='{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'; $keys=@(\"HKLM:\\SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\$id\",\"HKCU:\\Software\\Microsoft\\EdgeUpdate\\Clients\\$id\"); $versions=@(foreach($key in $keys){if(Test-Path -LiteralPath $key){(Get-ItemProperty -LiteralPath $key -Name pv).pv}}); ConvertTo-Json -InputObject $versions -Compress",
    ]);
    evidence.webview2 = webviewVersions(JSON.parse(registry));
    if (
      process.env.KIKI_REQUIRE_WEBVIEW2 === "true" &&
      !evidence.webview2.length
    )
      throw new Error(
        "WebView2 runtime is missing; Edge is not a native runtime substitute",
      );
    evidence.status = "passed";
  } catch (error) {
    evidence.error = error.message;
    throw error;
  } finally {
    writeFileSync(
      join(root, "logs", "windows-hosted-setup.json"),
      `${JSON.stringify(evidence, null, 2)}\n`,
    );
    console.log("Hosted setup provenance: logs/windows-hosted-setup.json");
  }
}

if (
  process.argv[1] &&
  realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))
) {
  assertWindowsRunner(process.env, process.platform, process.arch);
  if (process.argv.length !== 3)
    throw new Error("Expected --configure or --verify");
  if (process.argv[2] === "--configure") {
    if (!process.env.GITHUB_ENV) throw new Error("GITHUB_ENV is required");
    const config = cacheConfiguration(
      process.env,
      command("git", ["rev-parse", "HEAD"]),
    );
    // Hosted compilation consumes declared checkout assets, never a machine override.
    config.VOSK_LIB_DIR = join(root, "third_party", "vosk-win64-0.3.45");
    for (const [key, value] of Object.entries(config))
      appendFileSync(process.env.GITHUB_ENV, `${key}=${value}\n`);
  } else if (process.argv[2] === "--verify") verify();
  else throw new Error("Expected --configure or --verify");
}
