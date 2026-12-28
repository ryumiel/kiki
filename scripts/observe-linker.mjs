import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  accessSync,
  constants,
  mkdirSync,
  readdirSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { delimiter, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const windows = process.platform === "win32";
const source = fileURLToPath(new URL("./observe-linker.rs", import.meta.url));
// Preserve the existing bare linker name passed to rustc. The first PATH entry
// proxies only that program; compile-only cc calls are forwarded unchanged.
export function linkerEnvironment(directory, env = process.env) {
  const pathName =
    Object.keys(env).find((key) => key.toUpperCase() === "PATH") ?? "PATH";
  const path = env[pathName] ?? "";
  const program = windows ? "lld-link.exe" : "cc";
  const kind = windows ? "linker" : "driver";
  const opts = [env.RUSTFLAGS, env.CARGO_ENCODED_RUSTFLAGS].join(" ");
  const overrides = Object.entries(env).filter(([name]) =>
    /^CARGO_TARGET_.*_LINKER$/.test(name),
  );
  if (
    /linker\s*=/.test(opts) ||
    overrides.some(
      ([, value]) => value !== program && !(windows && value === "lld-link"),
    )
  ) {
    throw new Error(
      "custom linker selection is outside the default PATH observation",
    );
  }

  let real;
  for (const entry of path.split(delimiter).filter(Boolean)) {
    const file = resolve(entry, program);
    try {
      accessSync(file, constants.X_OK);
      if (statSync(file).isFile()) {
        real = file;
        break;
      }
    } catch {
      // Continue through the original PATH in order.
    }
  }
  if (!real) throw new Error(`could not resolve ${program} in PATH`);
  const shimDirectory = join(directory, "linker-bin");
  const records = join(directory, "linker-invocations");
  mkdirSync(shimDirectory, { recursive: true });
  mkdirSync(records, { recursive: true });
  const shim = join(shimDirectory, program);
  // sccache hashes the first cc or lld-link on PATH for proc-macros. Make the
  // observer reproducible and include the actual linker's identity in it.
  const cacheMacros = env.SCCACHE_CACHE_PROC_MACROS === "1";
  if (cacheMacros && !windows && !env.ImageVersion) {
    throw new Error("missing runner image version for the system cc toolchain");
  }
  const compiler = spawnSync(
    "rustc",
    [
      "--edition=2021",
      "--crate-name",
      "kiki_linker_observer",
      ...(windows ? ["-C", `linker=${real}`] : []),
      ...(windows && cacheMacros
        ? ["-C", "link-arg=/timestamp:0", "-C", "link-arg=/debug:none"]
        : []),
      ...(cacheMacros ? ["--cfg", "track_linker_toolchain"] : []),
      source,
      "-o",
      shim,
    ],
    {
      encoding: "utf8",
      env: cacheMacros
        ? {
            ...env,
            KIKI_LINKER_TOOLCHAIN: createHash("sha256")
              .update(
                JSON.stringify([
                  env.ImageVersion,
                  env.VCToolsVersion,
                  env.WindowsSDKVersion,
                ]),
              )
              .update(readFileSync(real))
              .digest("hex"),
          }
        : env,
    },
  );
  if (compiler.status !== 0)
    throw new Error(
      compiler.error?.message ||
        compiler.stderr?.trim() ||
        "could not build linker observer",
    );
  return {
    [pathName]: `${shimDirectory}${delimiter}${path}`,
    KIKI_LINKER_SHIM_DIRECTORY: shimDirectory,
    KIKI_LINKER_REAL: real,
    KIKI_LINKER_KIND: kind,
    KIKI_LINKER_RECORDS: records,
  };
}

export function linkerSnapshot(directory) {
  try {
    return readdirSync(join(directory, "linker-invocations"))
      .filter((name) => /^\d+-\d+\.json$/.test(name))
      .sort();
  } catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
}

if (
  process.argv[1] &&
  fileURLToPath(import.meta.url) === resolve(process.argv[1])
) {
  const directory = resolve(process.argv[2]);
  try {
    const values = linkerEnvironment(directory);
    const { KIKI_LINKER_SHIM_DIRECTORY: shim, ...env } = values;
    const tracked = Object.fromEntries(
      Object.entries(env).filter(([name]) => name.startsWith("KIKI_LINKER_")),
    );
    writeFileSync(process.env.GITHUB_PATH, `${shim}\n`, { flag: "a" });
    writeFileSync(
      process.env.GITHUB_ENV,
      Object.entries(tracked)
        .map(([key, value]) => `${key}=${value}\n`)
        .join(""),
      { flag: "a" },
    );
    writeFileSync(
      join(directory, "linker-observation.json"),
      JSON.stringify({
        status: "ready",
        scope: tracked.KIKI_LINKER_KIND,
        program: tracked.KIKI_LINKER_REAL,
      }),
    );
  } catch (error) {
    if (process.env.SCCACHE_CACHE_PROC_MACROS === "1") {
      writeFileSync(process.env.GITHUB_ENV, "SCCACHE_CACHE_PROC_MACROS=0\n", {
        flag: "a",
      });
    }
    mkdirSync(directory, { recursive: true });
    writeFileSync(
      join(directory, "linker-observation.json"),
      JSON.stringify({ status: "unavailable", reason: error.message }),
    );
    console.warn(`Linker observation unavailable: ${error.message}`);
  }
}
