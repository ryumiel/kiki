import { ensureDirs, loadApiKeyFromEnvFile, resolveAppPaths } from "../paths";
import { loadXaiConfig } from "../realtime/config";
import { loadXaiSettingsFromSettingsJson } from "../settings";
import {
  type ServiceComposition,
  selectServiceComposition,
} from "../transport/native-source";
import { DeterministicProvider } from "./deterministic";
import { RealtimeFlightInstructorAssessment } from "./flight-instructor";
import { GrokProvider } from "./grok";
import { OpenAILiveTranscription } from "./live-transcription";
import { OpenAIProvider } from "./openai";
import { OpenAIIntegrationProvider } from "./openai-integration";
import type { ConversationProvider } from "./provider";
import { MlxRoleVoiceProvider } from "./role-voice";
import { RadioScenarioDirector } from "./scenario-director";
import { DirectorTrainingProvider } from "./training-directed";

/** Selection is immutable for the process; changes require a new session/restart. */
export function configuredProvider(
  composition: ServiceComposition = selectServiceComposition(),
): ConversationProvider | null {
  const selection = composition.provider;
  if (selection === "openai" && composition.voiceRoute === "kiki_integration")
    return new OpenAIIntegrationProvider(process.env.RIO_CODEX_AUTH_PATH ?? "");
  if (selection === "deterministic" || selection === "openai") {
    if (selection === "deterministic" && composition.mode === "training")
      throw new Error(
        "TRAINING_DETERMINISTIC_UNSUPPORTED: use RIO_PROVIDER=openai for Training; deterministic Training requires explicit test fixture controls",
      );
    const provider =
      selection === "deterministic"
        ? new DeterministicProvider(composition.voiceRoute === "kiki_frontend")
        : new OpenAIProvider(process.env.RIO_CODEX_AUTH_PATH ?? "");
    if (composition.mode !== "training") return provider;
    const authPath = process.env.RIO_CODEX_AUTH_PATH ?? "";
    return new DirectorTrainingProvider(
      provider,
      new RadioScenarioDirector(new OpenAIProvider(authPath)),
      new MlxRoleVoiceProvider(),
      new OpenAILiveTranscription(authPath),
      new RealtimeFlightInstructorAssessment(new OpenAIProvider(authPath)),
    );
  }
  if (selection !== "grok")
    throw new Error(`Unsupported RIO_PROVIDER: ${selection}`);
  const paths = resolveAppPaths();
  ensureDirs(paths);
  loadApiKeyFromEnvFile(paths);
  const config = loadXaiConfig(loadXaiSettingsFromSettingsJson(paths));
  return config ? GrokProvider.create(config) : null;
}
