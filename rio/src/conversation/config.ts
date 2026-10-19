import { ensureDirs, loadApiKeyFromEnvFile, resolveAppPaths } from "../paths";
import { loadXaiConfig } from "../realtime/config";
import { loadXaiSettingsFromSettingsJson } from "../settings";
import {
  type ServiceComposition,
  selectServiceComposition,
} from "../transport/native-source";
import { DeterministicProvider } from "./deterministic";
import { GrokProvider } from "./grok";
import { OpenAIProvider } from "./openai";
import type { ConversationProvider } from "./provider";
import { MlxRoleVoiceProvider } from "./role-voice";
import { RealtimeScenarioDirector } from "./scenario-director";
import { PersistentTrainingProvider } from "./training-realtime";

/** Selection is immutable for the process; changes require a new session/restart. */
export function configuredProvider(
  composition: ServiceComposition = selectServiceComposition(),
): ConversationProvider | null {
  const selection = composition.provider;
  if (selection === "deterministic" || selection === "openai") {
    const provider =
      selection === "deterministic"
        ? new DeterministicProvider(composition.source === "native_client")
        : new OpenAIProvider(process.env.RIO_CODEX_AUTH_PATH ?? "");
    return composition.mode === "training"
      ? new PersistentTrainingProvider(
          provider,
          selection === "openai"
            ? new RealtimeScenarioDirector(
                new OpenAIProvider(process.env.RIO_CODEX_AUTH_PATH ?? ""),
              )
            : undefined,
          selection === "openai" ? new MlxRoleVoiceProvider() : undefined,
        )
      : provider;
  }
  if (selection !== "grok")
    throw new Error(`Unsupported RIO_PROVIDER: ${selection}`);
  const paths = resolveAppPaths();
  ensureDirs(paths);
  loadApiKeyFromEnvFile(paths);
  const config = loadXaiConfig(loadXaiSettingsFromSettingsJson(paths));
  return config ? GrokProvider.create(config) : null;
}
