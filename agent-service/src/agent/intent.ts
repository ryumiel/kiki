import { Intent } from "../contracts/index.js";

type IntentMatch = {
  intent: Intent;
  confidence: number;
};

const intentMatchers: Array<{ pattern: RegExp; intent: Intent }> = [
  { pattern: /tanker.*refuel/i, intent: "COMMS.TANKER_REQUEST_REFUEL" },
  { pattern: /request\s+recovery|inbound/i, intent: "COMMS.ATC_INBOUND" },
  { pattern: /landing\s+checks/i, intent: "CHK.LANDING" },
];

export const recognizeIntent = (transcript: string): IntentMatch | null => {
  const match = intentMatchers.find((entry) => entry.pattern.test(transcript));

  if (!match) {
    return null;
  }

  return {
    intent: match.intent,
    confidence: 0.75,
  };
};
