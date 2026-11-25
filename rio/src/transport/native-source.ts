export type ConversationMode = "dcs" | "general" | "training";
export type VoiceRoute = "kiki_integration" | "kiki_frontend";
export type ProviderSelection = "grok" | "openai" | "deterministic";
export interface ServiceComposition {
  mode: ConversationMode;
  voiceRoute: VoiceRoute;
  provider: ProviderSelection;
}

/** Validate the whole route before any credentials or resources are touched. */
export function selectServiceComposition(
  routeValue = process.env.RIO_CLOUD_SOURCE,
  providerValue = process.env.RIO_PROVIDER,
  modeValue = process.env.RIO_CONVERSATION_MODE,
): ServiceComposition {
  const mode = modeValue ?? "dcs";
  // Normalize existing deployments before validating the route matrix.
  let voiceRoute = routeValue ?? "kiki_integration";
  if (voiceRoute === "legacy") voiceRoute = "kiki_integration";
  if (voiceRoute === "native_client") voiceRoute = "kiki_frontend";
  const provider = providerValue ?? "grok";
  if (
    (mode === "dcs" || mode === "general" || mode === "training") &&
    ((mode === "dcs" &&
      voiceRoute === "kiki_integration" &&
      (provider === "grok" ||
        provider === "openai" ||
        provider === "deterministic")) ||
      (voiceRoute === "kiki_frontend" &&
        (provider === "openai" || provider === "deterministic")))
  )
    return { mode, voiceRoute, provider };
  throw new Error(
    `Unsupported Rio composition RIO_CONVERSATION_MODE=${mode} RIO_CLOUD_SOURCE=${voiceRoute} RIO_PROVIDER=${provider}. Supported routes: kiki_integration + grok (default), kiki_integration + openai, kiki_integration + deterministic, kiki_frontend + openai, kiki_frontend + deterministic. DCS is the default mode; General/Training require RIO_CONVERSATION_MODE=general/training and the Kiki Frontend voice route. Set both RIO_CLOUD_SOURCE and RIO_PROVIDER explicitly for Kiki Frontend voice.`,
  );
}
