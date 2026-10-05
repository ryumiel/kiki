export type CloudSource = "legacy" | "native_client";

/** A process selects one cloud ingress and keeps it until restart. */
export function selectCloudSource(value: string | undefined): CloudSource {
  const source = value ?? "legacy";
  if (source === "legacy" || source === "native_client") return source;
  throw new Error(`Unsupported RIO_CLOUD_SOURCE: ${source}`);
}

/** Internal admission wrapper used by the legacy audio server composition. */
export function gateLegacyCloudStart(
  source: CloudSource,
  submit: () => boolean,
): boolean {
  return source === "legacy" && submit();
}
