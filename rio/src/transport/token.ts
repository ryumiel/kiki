import { timingSafeEqual } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { createLogger } from "../logging";

const log = createLogger("rio:transport-token");

const ENV_VAR = "KIKI_IPC_TOKEN";

/**
 * Load the IPC auth token from env var or token file.
 * Returns null if no token is available.
 */
export function loadIpcToken(): string | null {
  const envToken = process.env[ENV_VAR]?.trim();
  if (envToken) {
    log.info(`IPC token loaded from ${ENV_VAR} env`);
    return envToken;
  }

  const dataDir = process.env.KIKI_DATA_DIR?.trim();
  if (dataDir) {
    const tokenPath = join(dataDir, "ipc-token");
    try {
      if (existsSync(tokenPath)) {
        const token = readFileSync(tokenPath, "utf-8").trim();
        if (token) {
          log.info("IPC token loaded from file");
          return token;
        }
      }
    } catch {
      log.warn({ tokenPath }, "Failed to read IPC token file");
    }
  }

  log.info("No IPC token available (neither env var nor file found)");
  return null;
}

/**
 * Re-read the token file (for reconnect scenarios where the file
 * may have been written after initial startup).
 */
export function reloadIpcToken(): string | null {
  return loadIpcToken();
}

/**
 * Constant-time string comparison for token verification.
 *
 * Compares byte lengths (not string character lengths) before calling
 * timingSafeEqual, because equal string .length values can still produce
 * different byte lengths for non-ASCII input, which would cause
 * timingSafeEqual to throw.
 */
export function verifyToken(expected: string, provided: string): boolean {
  const expectedBuf = Buffer.from(expected);
  const providedBuf = Buffer.from(provided);
  if (expectedBuf.byteLength !== providedBuf.byteLength) return false;
  return timingSafeEqual(expectedBuf, providedBuf);
}
