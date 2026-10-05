export type CloudSource = "legacy" | "native_client";
export type ProviderSelection = "grok" | "openai" | "deterministic";
export interface ServiceComposition {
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
): ServiceComposition {
  const source = sourceValue ?? "legacy";
  const provider = providerValue ?? "grok";
  if (
    (source === "legacy" &&
      (provider === "grok" || provider === "deterministic")) ||
    (source === "native_client" &&
      (provider === "openai" || provider === "deterministic"))
  )
    return { source, provider };
  throw new Error(
    `Unsupported Rio composition RIO_CLOUD_SOURCE=${source} RIO_PROVIDER=${provider}. Supported routes: legacy + grok (default), legacy + deterministic, native_client + openai, native_client + deterministic. Set both selectors explicitly for native service.`,
  );
}
