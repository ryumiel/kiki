import { readFileSync } from "node:fs";
import { join } from "node:path";
import { createLogger } from "../logging";

const log = createLogger("rio:jester");

export interface JesterIntent {
  id: string;
  category:
    | "radar"
    | "weapons"
    | "navigation"
    | "datalink"
    | "countermeasures"
    | "crew";
  triggers: string[];
  sequence?: number[];
  command_type: "direct" | "menu" | "set" | "unverified";
  command_id?: number;
  value?: number;
  value_parameter?: { name: "index"; encoding: "lantirn_mission_index" };
  verified: boolean;
  description: string;
  voice_feedback: string;
  slots?: string[];
}

export interface JesterState {
  radar_mode:
    | "unknown"
    | "off"
    | "tws_auto"
    | "rws"
    | "pulse_stt"
    | "pd_stt"
    | "spotlight";
  selected_weapon: "unknown" | "phoenix" | "sparrow" | "sidewinder" | "gun";
  jester_silenced: boolean;
}

export function isRedundant(intent: JesterIntent, state: JesterState): boolean {
  switch (intent.id) {
    case "JESTER.RADAR_TWS":
      return state.radar_mode === "tws_auto";
    case "JESTER.RADAR_RWS":
      return state.radar_mode === "rws";
    case "JESTER.SILENCE":
      return state.jester_silenced;
    case "JESTER.UNSILENCE":
      return !state.jester_silenced;
    default:
      return false;
  }
}

export interface JesterIntentsData {
  version: string;
  commands: JesterIntent[];
}

let cachedIntents: JesterIntentsData | null = null;

export function loadJesterIntents(): JesterIntentsData {
  if (cachedIntents) {
    return cachedIntents;
  }

  const schemaPath = join(
    __dirname,
    "../../../contracts/aircraft/f-14/commands.json",
  );
  try {
    const raw = readFileSync(schemaPath, "utf-8");
    cachedIntents = JSON.parse(raw) as JesterIntentsData;
    return cachedIntents;
  } catch (err) {
    log.warn({ err }, "Failed to load commands.json, using empty defaults");
    return { version: "0.0.0", commands: [] };
  }
}

export interface JesterMatch {
  intent: JesterIntent;
  confidence: number;
  index?: number;
}

export function recognizeJesterIntent(transcript: string): JesterMatch | null {
  const normalized = transcript.toLowerCase();

  if (!normalized.includes("jester")) {
    return null;
  }

  const { commands } = loadJesterIntents();
  const match = commands.find((intent) =>
    intent.triggers.some((trigger) =>
      normalized.includes(trigger.toLowerCase()),
    ),
  );

  if (!match) {
    return null;
  }

  const indexText = normalized.match(/(?:unit|target|zone)\s+(\d+)\s*$/)?.[1];
  const index = indexText === undefined ? undefined : Number(indexText);
  if (match.value_parameter && !isValidJesterIndex(index)) return null;
  return {
    ...(index === undefined ? {} : { index }),
    intent: match,
    confidence: 0.85,
  };
}

export function buildJesterToolRequest(match: JesterMatch): {
  tool_id: string;
  args: {
    intent_id: string;
    sequence?: number[];
    index?: number;
  };
} {
  const args: { intent_id: string; sequence?: number[]; index?: number } = {
    intent_id: match.intent.id,
  };
  if (match.intent.command_type === "menu")
    args.sequence = match.intent.sequence ?? [];
  else if (match.index !== undefined) args.index = match.index;
  return { tool_id: "jester.execute", args };
}

export function isValidJesterIndex(index: unknown): index is number {
  return (
    typeof index === "number" &&
    Number.isInteger(index) &&
    index >= 1 &&
    index <= 100
  );
}

export { JesterHandler, JesterResult } from "./jester-handler";
