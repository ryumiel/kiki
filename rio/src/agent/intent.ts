import type { Intent } from "../contracts/index";
import { loadIntentDefinitions } from "../data/intent-definitions";
import { extractSlots, type SlotValues } from "./slots";
import { renderGoldLine } from "./templates";

type IntentMatch = {
  intent: Intent;
  confidence: number;
  slots: SlotValues;
  correctedLine: string;
  missingSlots: string[];
};

const intentDefinitions = loadIntentDefinitions().intents;

export const recognizeIntent = (transcript: string): IntentMatch | null => {
  const normalized = transcript.toLowerCase();

  const match = intentDefinitions.find((definition) =>
    definition.triggers.some((trigger) =>
      normalized.includes(trigger.toLowerCase()),
    ),
  );

  if (!match) {
    return null;
  }

  const slots = extractSlots(transcript, match);
  const missingSlots = match.slots.required.filter((slot) => !slots[slot]);
  if (missingSlots.length > 0) {
    console.warn(`Missing required slots for ${match.id}`, missingSlots);
  }

  return {
    intent: match.id,
    confidence: 0.75,
    slots,
    correctedLine: renderGoldLine(match, slots),
    missingSlots,
  };
};
