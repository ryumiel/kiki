import { spawnSync } from "node:child_process";
import { mkdirSync, statfsSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

export function cacheObservation(run = spawnSync, env = process.env) {
  const result = run("sccache", ["--show-stats", "--stats-format=json"], {
    encoding: "utf8",
    timeout: 15_000,
    maxBuffer: 512 * 1024,
    windowsHide: true,
  });
  function safeText(value) {
    let text = String(value ?? "");
    for (const [name, secret] of Object.entries(env))
      if (/TOKEN|SECRET|PASSWORD|API_KEY/i.test(name) && secret?.length > 6)
        text = text.split(secret).join("[REDACTED]");
    return text.slice(0, 64 * 1024);
  }
  const observation = {
    status: "degraded",
    meaning: "Cache statistics unavailable; no hit/miss or speed claim",
    exitCode: result.status ?? null,
    signal: result.signal ?? null,
    errorCode: result.error?.code ?? null,
    stdout: safeText(result.stdout),
    stderr: safeText(result.stderr),
  };
  if (!result.error && !result.signal && result.status === 0) {
    try {
      const stats = JSON.parse(observation.stdout);
      if (!stats || typeof stats !== "object" || Array.isArray(stats))
        throw new Error("Statistics must be an object");
      observation.status = "available";
      observation.meaning =
        "Statistics parsed; cache health, misses and storage errors must be assessed separately";
      observation.statistics = stats;
    } catch {
      observation.errorCode = "INVALID_STATISTICS";
    }
  }
  return observation;
}

export function diskObservation(path, stat = statfsSync) {
  try {
    const value = stat(path, { bigint: true });
    return {
      status: "observed",
      path: resolve(path),
      availableBytes: String(value.bavail * value.bsize),
      totalBytes: String(value.blocks * value.bsize),
      meaning:
        "Available capacity observation, not a resource sufficiency claim",
    };
  } catch (error) {
    return { status: "unknown", errorCode: error.code ?? "UNAVAILABLE" };
  }
}

export function saveObservation(directory, leaf, value) {
  mkdirSync(directory, { recursive: true });
  // Report-write or artifact failure stays fatal even when cache service is degraded.
  writeFileSync(join(directory, leaf), `${JSON.stringify(value, null, 2)}\n`);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const [kind, directory, phase] = process.argv.slice(2);
  if (!directory) throw new Error("Observation output directory is required");
  if (kind === "cache") {
    const value = cacheObservation();
    saveObservation(directory, "windows-sccache.json", value);
    console.log(`Cache statistics: ${value.status}`);
  } else if (kind === "disk" && /^[a-z0-9-]+$/.test(phase ?? "")) {
    saveObservation(
      directory,
      `disk-${phase}.json`,
      diskObservation(process.cwd()),
    );
  } else
    throw new Error("Expected cache <directory> or disk <directory> <phase>");
}
