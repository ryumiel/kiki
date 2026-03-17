/**
 * Pre-flight connectivity checks for e2e tests.
 * Provides skip helpers so tests gracefully degrade when
 * Core or xAI services are unavailable.
 */
import { describe } from "vitest";
import WebSocket from "ws";

const DEFAULT_CORE_URL = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const DEFAULT_TIMEOUT_MS = 3000;

/**
 * Attempt a WebSocket connection to the Rust Core.
 * Resolves `true` if the connection succeeds within the timeout,
 * `false` otherwise. The socket is immediately closed after probe.
 */
export async function checkCoreConnectivity(
  url: string = DEFAULT_CORE_URL,
  timeoutMs: number = DEFAULT_TIMEOUT_MS,
): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      ws.terminate();
      resolve(false);
    }, timeoutMs);

    const ws = new WebSocket(url);

    ws.on("open", () => {
      clearTimeout(timer);
      ws.close();
      resolve(true);
    });

    ws.on("error", () => {
      clearTimeout(timer);
      resolve(false);
    });
  });
}

/**
 * Returns `true` if `XAI_API_KEY` is set and non-empty.
 */
export function checkXaiApiKey(): boolean {
  const key = process.env.XAI_API_KEY;
  return typeof key === "string" && key.length > 0;
}

/**
 * Vitest skip helper — wraps `describe.skipIf()`.
 * Usage: `skipIfCoreUnavailable()("suite name", () => { ... })`
 *
 * Probes Core connectivity once and caches the result for the
 * lifetime of the test process.
 */
let coreAvailable: boolean | null = null;

export function skipIfCoreUnavailable(
  url: string = DEFAULT_CORE_URL,
  timeoutMs: number = DEFAULT_TIMEOUT_MS,
) {
  const probe = (async () => {
    if (coreAvailable === null) {
      coreAvailable = await checkCoreConnectivity(url, timeoutMs);
      if (!coreAvailable) {
        console.log(
          `[preflight] Core unavailable at ${url} — skipping dependent tests`,
        );
      }
    }
    return !coreAvailable;
  })();

  return describe.skipIf(probe);
}

/**
 * Vitest skip helper for xAI API key availability.
 * Usage: `skipIfXaiUnavailable()("suite name", () => { ... })`
 */
export function skipIfXaiUnavailable() {
  const missing = !checkXaiApiKey();
  if (missing) {
    console.log(
      "[preflight] XAI_API_KEY not set — skipping xAI-dependent tests",
    );
  }
  return describe.skipIf(missing);
}

const DEFAULT_AUDIO_WS_URL = "ws://localhost:8080/audio";

/**
 * Attempt a WebSocket connection to the Agent Service audio endpoint.
 * Resolves `true` if the connection succeeds within the timeout,
 * `false` otherwise. The socket is immediately closed after probe.
 */
export async function checkAudioWsConnectivity(
  url: string = DEFAULT_AUDIO_WS_URL,
  timeoutMs: number = DEFAULT_TIMEOUT_MS,
): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => {
      ws.terminate();
      resolve(false);
    }, timeoutMs);

    const ws = new WebSocket(url);

    ws.on("open", () => {
      clearTimeout(timer);
      ws.close();
      resolve(true);
    });

    ws.on("error", () => {
      clearTimeout(timer);
      resolve(false);
    });
  });
}

/**
 * Vitest skip helper — wraps `describe.skipIf()`.
 * Skips when EITHER the audio WS server OR the xAI API key is unavailable.
 * Usage: `skipIfAudioPipelineUnavailable()("suite name", () => { ... })`
 */
let audioWsAvailable: boolean | null = null;

export function skipIfAudioPipelineUnavailable(
  url: string = DEFAULT_AUDIO_WS_URL,
  timeoutMs: number = DEFAULT_TIMEOUT_MS,
) {
  const probe = (async () => {
    const hasKey = checkXaiApiKey();
    if (!hasKey) {
      console.log(
        "[preflight] XAI_API_KEY not set — skipping audio pipeline tests",
      );
      return true; // skip
    }

    if (audioWsAvailable === null) {
      audioWsAvailable = await checkAudioWsConnectivity(url, timeoutMs);
      if (!audioWsAvailable) {
        console.log(
          `[preflight] Audio WS unavailable at ${url} — skipping audio pipeline tests`,
        );
      }
    }
    return !audioWsAvailable;
  })();

  return describe.skipIf(probe);
}
