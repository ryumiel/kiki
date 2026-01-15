import { readFileSync } from "fs";
import path from "path";

import { Intent } from "../contracts/index";

type SlotDefinitions = {
  required: string[];
  recommended: string[];
  optional: string[];
};

export type IntentDefinition = {
  id: Intent;
  category: "comms" | "checklist" | "system";
  triggers: string[];
  goldLines: Record<string, string>;
  slots: SlotDefinitions;
};

type IntentDefinitionFile = {
  version: string;
  intents: IntentDefinition[];
};

const repoRoot = path.resolve(__dirname, "../../..");
const intentsPath = path.join(repoRoot, "shared", "contracts", "intent-definitions.json");

export const loadIntentDefinitions = (): IntentDefinitionFile => {
  const raw = readFileSync(intentsPath, "utf8");

  return JSON.parse(raw) as IntentDefinitionFile;
};
