import { Intent } from "../contracts/index";
import { loadIntentDefinitions } from "../data/intent-definitions";
import { extractSlots, SlotValues } from "./slots";
import { renderGoldLine } from "./templates";

type IntentMatch = {
  intent: Intent;
  confidence: number;
  slots: SlotValues;
  correctedLine: string;
};

const intentDefinitions = loadIntentDefinitions().intents;

export const recognizeIntent = (transcript: string): IntentMatch | null => {
  const normalized = transcript.toLowerCase();

  const match = intentDefinitions.find((definition) =>
    definition.triggers.some((trigger) => normalized.includes(trigger.toLowerCase()))
  );

  if (!match) {
    return null;
  }

  const slots = extractSlots(transcript, match);

  return {
    intent: match.id,
    confidence: 0.75,
    slots,
    correctedLine: renderGoldLine(match, slots),
  };
};
