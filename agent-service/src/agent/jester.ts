import { readFileSync } from "fs";
import { join } from "path";

export interface JesterIntent {
  id: string;
  category: "radar" | "weapons" | "navigation" | "datalink" | "countermeasures" | "crew";
  triggers: string[];
  sequence?: number[];
  type: "direct" | "menu" | "unverified";
  commandId?: number;
  value?: number;
  verified: boolean;
  description: string;
  voice_feedback: string;
  slots?: string[];
}

export interface JesterState {
  radar_mode: 'unknown' | 'off' | 'tws_auto' | 'rws' | 'pulse_stt' | 'pd_stt' | 'spotlight';
  selected_weapon: 'unknown' | 'phoenix' | 'sparrow' | 'sidewinder' | 'gun';
  jester_silenced: boolean;
}

export function isRedundant(intent: JesterIntent, state: JesterState): boolean {
  switch (intent.id) {
    case 'JESTER.RADAR_TWS_AUTO':
      return state.radar_mode === 'tws_auto';
    case 'JESTER.RADAR_RWS':
      return state.radar_mode === 'rws';
    case 'JESTER.SILENCE':
      return state.jester_silenced;
    case 'JESTER.UNSILENCE':
      return !state.jester_silenced;
    default:
      return false;
  }
}

export interface JesterIntentsData {
  version: string;
  intents: JesterIntent[];
}

let cachedIntents: JesterIntentsData | null = null;

export function loadJesterIntents(): JesterIntentsData {
  if (cachedIntents) {
    return cachedIntents;
  }

  const schemaPath = join(__dirname, "../../../shared/schemas/jester-intents.json");
  try {
    const raw = readFileSync(schemaPath, "utf-8");
    cachedIntents = JSON.parse(raw) as JesterIntentsData;
    return cachedIntents;
  } catch {
    console.warn("Failed to load jester-intents.json, using empty defaults");
    return { version: "0.0.0", intents: [] };
  }
}

export interface JesterMatch {
  intent: JesterIntent;
  confidence: number;
}

export function recognizeJesterIntent(transcript: string): JesterMatch | null {
  const normalized = transcript.toLowerCase();

  if (!normalized.includes("jester")) {
    return null;
  }

  const { intents } = loadJesterIntents();
  const match = intents.find((intent) =>
    intent.triggers.some((trigger) => normalized.includes(trigger.toLowerCase()))
  );

  if (!match) {
    return null;
  }

  return {
    intent: match,
    confidence: 0.85,
  };
}

export function buildJesterToolRequest(match: JesterMatch): {
  tool_id: string;
  args: {
    intent_id: string;
    sequence: number[];
  };
} {
  return {
    tool_id: "jester.execute",
    args: {
      intent_id: match.intent.id,
      sequence: match.intent.sequence ?? [],
    },
  };
}

export { JesterHandler, JesterResult } from "./jester-handler";
