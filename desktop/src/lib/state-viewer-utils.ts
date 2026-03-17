export function formatSectionTitle(key: string): string {
  const snakeParts = key.split("_");

  const allParts = snakeParts.flatMap((part) =>
    part.replace(/([a-z])([A-Z])/g, "$1 $2").split(" "),
  );

  return allParts
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1).toLowerCase())
    .join(" ");
}

export function buildSections(
  data: Record<string, unknown> | null,
): Array<{ key: string; title: string; value: unknown }> {
  if (!data) return [];

  return Object.entries(data).map(([key, value]) => ({
    key,
    title: formatSectionTitle(key),
    value,
  }));
}

export function formatValue(value: unknown): string {
  if (value === null || value === undefined) return "—";
  if (typeof value === "boolean") return value ? "true" : "false";
  if (typeof value === "number") return value.toLocaleString();
  if (typeof value === "string") return value;
  if (Array.isArray(value)) return `[${value.length} items]`;
  return JSON.stringify(value);
}

export function asRecord(value: unknown): Record<string, unknown> | null {
  if (
    value !== null &&
    value !== undefined &&
    typeof value === "object" &&
    !Array.isArray(value)
  ) {
    return value as Record<string, unknown>;
  }
  return null;
}
