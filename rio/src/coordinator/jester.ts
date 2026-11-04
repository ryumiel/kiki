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
  value_parameter?: {
    name: "index" | "channel";
    encoding: "lantirn_mission_index" | "arc182_preset" | "tacan_channel";
  };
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

export interface JesterParameters {
  index?: number;
  channel?: number;
  band?: "X" | "Y";
  mode?: "TR" | "AA";
}

export function validJesterParameters(
  intent: JesterIntent,
  parameters: JesterParameters,
): boolean {
  const integer = (value: unknown, maximum: number) =>
    typeof value === "number" &&
    Number.isInteger(value) &&
    value >= 1 &&
    value <= maximum;
  let allowed: string[] = [];
  switch (intent.value_parameter?.encoding) {
    case "lantirn_mission_index":
      allowed = ["index"];
      if (!isValidJesterIndex(parameters.index)) return false;
      break;
    case "arc182_preset":
      allowed = ["channel"];
      if (!integer(parameters.channel, 30)) return false;
      break;
    case "tacan_channel":
      allowed = ["channel", "band", "mode"];
      if (
        !integer(parameters.channel, 126) ||
        !["X", "Y"].includes(parameters.band ?? "") ||
        !["TR", "AA"].includes(parameters.mode ?? "")
      )
        return false;
      break;
    case undefined:
      break;
    default:
      return false;
  }
  return Object.keys(parameters).every((key) => allowed.includes(key));
}

export interface JesterMatch extends JesterParameters {
  intent: JesterIntent;
  confidence: number;
}

export function recognizeJesterIntent(transcript: string): JesterMatch | null {
  const normalized = transcript.toLowerCase();

  if (!normalized.includes("jester")) {
    return null;
  }

  const { commands } = loadJesterIntents();
  const matches = commands.filter((intent) =>
    intent.triggers.some((trigger) =>
      normalized.includes(trigger.toLowerCase()),
    ),
  );
  // Prefer parameterized tuning over the shared legacy TACAN trigger, while
  // preserving catalog order for every other existing command.
  const match =
    matches.find((intent) => {
      if (intent.value_parameter?.encoding === "arc182_preset") return true;
      return (
        intent.value_parameter?.encoding === "tacan_channel" &&
        !/tune tacan\s*[.!?]?$/.test(normalized)
      );
    }) ?? matches[0];
  if (!match) return null;
  const parameters: JesterParameters = {};
  switch (match.value_parameter?.encoding) {
    case "lantirn_mission_index": {
      const digits = normalized.match(
        /(?:unit|target|zone)\s+(\d+)\s*[.!?]?$/,
      )?.[1];
      if (digits !== undefined) parameters.index = Number(digits);
      break;
    }
    case "arc182_preset": {
      const digits = normalized.match(/preset\s+(\d+)\s*[.!?]?$/)?.[1];
      if (digits !== undefined) parameters.channel = Number(digits);
      break;
    }
    case "tacan_channel": {
      const tuning = normalized.match(
        /(?:tune tacan|set tacan channel)\s+(\d+)\s*([xy])\s+(t\/r|a\/a|tr|aa)\s*[.!?]?$/,
      );
      if (tuning) {
        parameters.channel = Number(tuning[1]);
        parameters.band = tuning[2].toUpperCase() as "X" | "Y";
        parameters.mode = tuning[3].replace("/", "").toUpperCase() as
          | "TR"
          | "AA";
      }
      break;
    }
  }
  if (!validJesterParameters(match, parameters)) return null;
  return { intent: match, confidence: 0.85, ...parameters };
}

export function buildJesterToolRequest(match: JesterMatch): {
  tool_id: string;
  args: { intent_id: string; sequence?: number[] } & JesterParameters;
} {
  const args: { intent_id: string; sequence?: number[] } & JesterParameters = {
    intent_id: match.intent.id,
  };
  if (match.intent.command_type === "menu")
    args.sequence = match.intent.sequence ?? [];
  else {
    for (const key of ["index", "channel", "band", "mode"] as const) {
      if (match[key] !== undefined) Object.assign(args, { [key]: match[key] });
    }
  }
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
