export type ConversationMode = "dcs" | "general" | "training";
export type CloudSource = "legacy" | "native_client";
export type ProviderSelection = "grok" | "openai" | "deterministic";
export interface ServiceComposition {
  mode: ConversationMode;
  source: CloudSource;
  provider: ProviderSelection;
}

/** A process selects one cloud ingress and keeps it until restart. */
export function selectCloudSource(value: string | undefined): CloudSource {
  const source = value ?? "legacy";
  if (source === "legacy" || source === "native_client") return source;
  throw new Error(`Unsupported RIO_CLOUD_SOURCE: ${source}`);
}

/** Validate the whole route before any credentials or resources are touched. */
export function selectServiceComposition(
  sourceValue = process.env.RIO_CLOUD_SOURCE,
  providerValue = process.env.RIO_PROVIDER,
  modeValue = process.env.RIO_CONVERSATION_MODE,
): ServiceComposition {
  const mode = modeValue ?? "dcs";
  const source = sourceValue ?? "legacy";
  const provider = providerValue ?? "grok";
  if (
    (mode === "dcs" || mode === "general" || mode === "training") &&
    ((mode === "dcs" &&
      source === "legacy" &&
      (provider === "grok" ||
        provider === "openai" ||
        provider === "deterministic")) ||
      (source === "native_client" &&
        (provider === "openai" || provider === "deterministic")))
  )
    return { mode, source, provider };
  throw new Error(
    `Unsupported Rio composition RIO_CONVERSATION_MODE=${mode} RIO_CLOUD_SOURCE=${source} RIO_PROVIDER=${provider}. Supported routes: legacy + grok (default), legacy + openai, legacy + deterministic, native_client + openai, native_client + deterministic. DCS is the default mode; General/Training require RIO_CONVERSATION_MODE=general/training and an explicit native route. Set both source/provider selectors explicitly for native service.`,
  );
}
