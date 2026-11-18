import { createHash } from "node:crypto";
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

function manualTurn(value: unknown): boolean {
  if (value === null) return true;
  const turn = record(value);
  return !!turn && (turn.type == null || turn.type === "client_controlled");
}

// Unknown strings and objects can contain secrets, even in configuration fields.
// Only known enum values are safe to copy into a diagnostic.
function summary(value: unknown, allowed: readonly unknown[] = []): object {
  if (value === undefined) return { kind: "missing" };
  if (value === null) return { kind: "null" };
  if (allowed.includes(value)) return { value };
  if (typeof value === "string")
    return { kind: "string", length: value.length };
  if (Array.isArray(value)) return { kind: "array", length: value.length };
  return { kind: typeof value };
}

function instructionsSummary(value: unknown): object {
  return typeof value === "string"
    ? {
        length: value.length,
        sha256: createHash("sha256").update(value).digest("hex"),
      }
    : summary(value);
}

export interface SessionMismatch {
  path: string;
  expected: object;
  acknowledged: object;
}

/** Fixed paths and bounded summaries; never return provider payload content. */
export function sessionMismatches(
  value: unknown,
  model: string,
  expected: XaiSessionConfig,
): SessionMismatch[] {
  const mismatches: SessionMismatch[] = [];
  const add = (path: string, wanted: object, actual: object) => {
    mismatches.push({ path, expected: wanted, acknowledged: actual });
  };
  const session = record(value);
  if (!session) {
    add("session", { kind: "object" }, summary(value));
    return mismatches;
  }
  const acknowledgedModel = session.model;
  if (
    typeof acknowledgedModel !== "string" ||
    acknowledgedModel.length > 128 ||
    (model === "grok-voice-latest"
      ? !/^grok-voice-[0-9]+(?:\.[0-9]+)*$/.test(acknowledgedModel)
      : acknowledgedModel !== model)
  )
    add("model", { value: model }, summary(acknowledgedModel, [model]));
  const objectField = (path: string, value: unknown) => {
    const object = record(value);
    if (!object) add(path, { kind: "object" }, summary(value));
    return object;
  };
  const reasoning = objectField("reasoning", session.reasoning);
  const effort = reasoning?.effort;
  if (reasoning && effort !== expected.reasoning.effort)
    add(
      "reasoning.effort",
      { value: expected.reasoning.effort },
      summary(effort, ["high", "none"]),
    );
  if (session.instructions !== expected.instructions)
    add(
      "instructions",
      { ...instructionsSummary(expected.instructions), equal: false },
      instructionsSummary(session.instructions),
    );
  const audio = objectField("audio", session.audio);
  for (const direction of ["input", "output"] as const) {
    if (!audio) break;
    const side = objectField(`audio.${direction}`, audio[direction]);
    if (!side) continue;
    if (side.transport != null && side.transport !== "json")
      add(
        `audio.${direction}.transport`,
        { value: "json" },
        summary(side.transport, ["json", "binary"]),
      );
    const format = objectField(`audio.${direction}.format`, side.format);
    if (!format) continue;
    if (format.type !== "audio/pcm")
      add(
        `audio.${direction}.format.type`,
        { value: "audio/pcm" },
        summary(format?.type, [
          "audio/pcm",
          "audio/pcmu",
          "audio/pcma",
          "audio/opus",
        ]),
      );
    if (format?.rate !== 24000)
      add(
        `audio.${direction}.format.rate`,
        { value: 24000 },
        summary(format?.rate, [8000, 16000, 22050, 24000, 32000, 44100, 48000]),
      );
  }
  const checkTurn = (path: string, value: unknown) => {
    if (manualTurn(value)) return;
    const turn = record(value);
    add(
      turn ? `${path}.type` : path,
      { mode: "manual" },
      summary(turn ? turn.type : value, ["server_vad", "semantic_vad"]),
    );
  };
  checkTurn("turn_detection", session.turn_detection);
  const input = record(audio?.input);
  if (input && Object.hasOwn(input, "turn_detection"))
    checkTurn("audio.input.turn_detection", input.turn_detection);
  if (!Array.isArray(session.tools)) {
    add("tools", { count: expected.tools.length }, summary(session.tools));
    return mismatches;
  }
  const names = session.tools.map((tool) => {
    const t = record(tool);
    if (t?.type !== "function") return null;
    const name = t.name ?? record(t.function)?.name;
    return typeof name === "string" ? name : null;
  });
  if (
    names.length !== expected.tools.length ||
    new Set(names).size !== names.length ||
    !expected.tools.every((tool) => names.includes(tool.name))
  )
    add(
      "tools",
      { count: expected.tools.length },
      {
        count: names.length,
        malformed: names.filter((name) => name === null).length,
        duplicates: names.length - new Set(names).size,
        matching: expected.tools.filter((tool) => names.includes(tool.name))
          .length,
      },
    );
  return mismatches;
}

/** Verify only fields echoed by the current xAI session acknowledgment. */
export function sessionMatches(
  value: unknown,
  model: string,
  expected: XaiSessionConfig,
): boolean {
  return sessionMismatches(value, model, expected).length === 0;
}
