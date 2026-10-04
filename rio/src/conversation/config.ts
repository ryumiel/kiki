import { ensureDirs, loadApiKeyFromEnvFile, resolveAppPaths } from "../paths";
import { loadXaiConfig } from "../realtime/config";
import { loadXaiSettingsFromSettingsJson } from "../settings";
import { DeterministicProvider } from "./deterministic";
import { GrokProvider } from "./grok";
import { OpenAIProvider } from "./openai";
import type { ConversationProvider } from "./provider";

/** Selection is immutable for the process; changes require a new session/restart. */
export function configuredProvider(): ConversationProvider | null {
  const selection = process.env.RIO_PROVIDER ?? "grok";
  if (selection === "deterministic") return new DeterministicProvider();
  if (selection === "openai")
    return new OpenAIProvider(process.env.RIO_CODEX_AUTH_PATH ?? "");
  if (selection !== "grok")
    throw new Error(`Unsupported RIO_PROVIDER: ${selection}`);
  const paths = resolveAppPaths();
  ensureDirs(paths);
  loadApiKeyFromEnvFile(paths);
  const config = loadXaiConfig(loadXaiSettingsFromSettingsJson(paths));
  return config ? GrokProvider.create(config) : null;
}
