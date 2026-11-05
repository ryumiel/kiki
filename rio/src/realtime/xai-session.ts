import type { XaiSessionConfig } from "./xai-realtime";

export function resolveXaiModel(configured?: string): string {
  const model = configured?.trim();
  if (!model || model === "grok-2-realtime") return "grok-voice-3.0";
  if (model.length > 128 || !/^[a-zA-Z0-9][a-zA-Z0-9._-]*$/.test(model))
    throw new Error("Invalid xAI model identifier");
  return model;
}

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === "object" && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

/** Verify only fields echoed by the current xAI session acknowledgment. */
export function sessionMatches(
  value: unknown,
  model: string,
  expected: XaiSessionConfig,
): boolean {
  const session = record(value);
  if (!session) return false;
  const acknowledgedModel = session.model;
  if (
    typeof acknowledgedModel !== "string" ||
    acknowledgedModel.length > 128 ||
    (model === "grok-voice-latest"
      ? !/^grok-voice-[0-9]+(?:\.[0-9]+)*$/.test(acknowledgedModel)
      : acknowledgedModel !== model) ||
    record(session.reasoning)?.effort !== expected.reasoning.effort ||
    session.instructions !== expected.instructions
  )
    return false;
  const audio = record(session.audio);
  for (const direction of ["input", "output"] as const) {
    const side = record(audio?.[direction]);
    if (side?.transport != null && side.transport !== "json") return false;
    const format = record(side?.format);
    if (format?.type !== "audio/pcm" || format.rate !== 24000) return false;
  }
  const turn = record(session.turn_detection);
  if (session.turn_detection !== null && (!turn || turn.type != null))
    return false;
  if (!Array.isArray(session.tools)) return false;
  const names = session.tools.map((tool) => {
    const t = record(tool);
    if (t?.type !== "function") return null;
    const name = t.name ?? record(t.function)?.name;
    return typeof name === "string" ? name : null;
  });
  return (
    names.length === expected.tools.length &&
    new Set(names).size === names.length &&
    expected.tools.every((tool) => names.includes(tool.name))
  );
}
