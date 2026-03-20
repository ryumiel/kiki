/**
 * CLI text-test for voice pipeline testing.
 *
 * Usage:
 *   echo "Hello Kiki" | npm run text-test
 *   npm run text-test            # interactive stdin
 */

import { createLogger } from "./logging";
import { ensureDirs, loadApiKeyFromEnvFile, resolveAppPaths } from "./paths";
import { loadXaiSettingsFromSettingsJson } from "./settings";

const appPaths = resolveAppPaths();
ensureDirs(appPaths);
loadApiKeyFromEnvFile(appPaths);

import * as readline from "node:readline";
import { AgentCoordinator } from "./agent/coordinator";
import type { Intent } from "./contracts/index";
import { loadXaiConfig } from "./livekit/config";
import { XaiRealtimeClient } from "./livekit/xai-realtime";

const log = createLogger("rio:cli-text", { fd: 2 });

const xaiOverrides = loadXaiSettingsFromSettingsJson(appPaths);
const xaiConfig = loadXaiConfig(xaiOverrides);
if (!xaiConfig) {
  log.error(
    "XAI_API_KEY is not set. Set it via core config (writes <app-data>/config/.env) or as an environment variable (launcher injects it when starting the Agent Service).",
  );
  process.exit(1);
}

const client = new XaiRealtimeClient(xaiConfig);

const coreUrl = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const coordinator = new AgentCoordinator(coreUrl);
let coreConnected = false;

coordinator
  .connectToCore()
  .then(() => {
    coreConnected = true;
    log.info({ coreUrl }, "Connected to Core");
  })
  .catch(() => {
    log.warn("Core not available — function calls will return errors");
  });

client.onTranscript((text, isFinal) => {
  if (isFinal) {
    process.stdout.write(`[Pilot] ${text}\n`);
  }
});

client.onResponseText((text, isFinal) => {
  if (isFinal) {
    process.stdout.write(`[Kiki] ${text}\n`);
  }
});

client.onFunctionCall(async (name, args, _callId) => {
  process.stdout.write(`[Function Call] ${name} ${JSON.stringify(args)}\n`);

  if (!coreConnected) {
    return JSON.stringify({
      success: false,
      message: "Core not available",
    });
  }

  try {
    const response = await coordinator.sendToolRequest(
      args.intent as Intent,
      args as Record<string, unknown>,
    );
    return JSON.stringify({
      success: response.executed,
      message: response.executed
        ? `Executed: ${name}`
        : `Blocked: ${response.blockedReason}`,
    });
  } catch (err) {
    return JSON.stringify({
      success: false,
      message: `Error dispatching to Core: ${(err as Error).message}`,
    });
  }
});

client.onAudio(() => {});

client.onAudioDone(() => {});

async function main(): Promise<void> {
  log.info("Connecting to xAI Realtime...");
  await client.connect();
  log.info("Connected. Type or pipe text (one line = one message).");

  const rl = readline.createInterface({
    input: process.stdin,
    terminal: false,
  });

  rl.on("line", (line: string) => {
    const trimmed = line.trim();
    if (trimmed.length === 0) return;
    client.sendText(trimmed);
  });

  rl.on("close", async () => {
    log.info("stdin closed, waiting for pending responses...");
    await new Promise((resolve) => setTimeout(resolve, 5000));
    await client.disconnect();
    process.exit(0);
  });
}

process.on("SIGINT", async () => {
  log.info("Interrupted — disconnecting...");
  await client.disconnect();
  process.exit(0);
});

main().catch((err: unknown) => {
  log.fatal(
    { err: err instanceof Error ? err : new Error(String(err)) },
    "Fatal error",
  );
  process.exit(1);
});
