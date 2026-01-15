import { Intent } from "../contracts/index";
import { loadIntentDefinitions } from "../data/intent-definitions";

type IntentMatch = {
  intent: Intent;
  confidence: number;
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

  return {
    intent: match.id,
    confidence: 0.75,
  };
};
