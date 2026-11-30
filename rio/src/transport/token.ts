import { timingSafeEqual } from "node:crypto";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { createLogger } from "../logging";
import { resolveCustomDataRoot } from "../paths";

const log = createLogger("rio:transport-token");

const ENV_VAR = "KIKI_IPC_TOKEN";

/**
 * Load the IPC auth token from env var or token file.
 * Returns null if no token is available.
 *
 * Resolution order:
 * 1. KIKI_IPC_TOKEN env var (takes precedence, used in tests and manual setups)
 * 2. $KIKI_DATA_DIR/ipc-token file (written by Core at startup in the GUI path)
 *
 * Note: file-based loading requires KIKI_DATA_DIR to be set. In the normal GUI
 * startup path, kiki-desktop sets this env var before launching rio. In
 * unconfigured/dev setups where neither source is available, null is returned
 * and rio connects without auth (which matches Core's behaviour when data_dir
 * is also absent).
 */
export function loadIpcToken(): string | null {
  const envToken = process.env[ENV_VAR]?.trim();
  if (envToken) {
    log.info(`IPC token loaded from ${ENV_VAR} env`);
    return envToken;
  }

  const dataDir = resolveCustomDataRoot();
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
    } catch (err) {
      log.warn({ tokenPath, err }, "Failed to read IPC token file");
    }
  }

  log.debug("No IPC token available (neither env var nor file found)");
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
  // Reject empty tokens outright — prevents verifyToken("", "") returning true.
  if (!expected || !provided) return false;

  const expectedBuf = Buffer.from(expected);
  const providedBuf = Buffer.from(provided);
  // Length check is not constant-time. This may reveal the token length, but
  // we accept this tradeoff to cheaply reject clearly invalid inputs; the
  // actual contents are still compared in constant time when lengths match.
  if (expectedBuf.byteLength !== providedBuf.byteLength) return false;
  return timingSafeEqual(expectedBuf, providedBuf);
}
