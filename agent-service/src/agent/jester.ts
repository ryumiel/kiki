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
      sequence: match.intent.sequence,
    },
  };
}
