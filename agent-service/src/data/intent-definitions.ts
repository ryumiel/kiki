import { readFileSync } from "fs";
import { fileURLToPath } from "url";
import path from "path";

import { Intent } from "../contracts/index.js";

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

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const intentsPath = path.join(repoRoot, "shared", "contracts", "intent-definitions.json");

export const loadIntentDefinitions = (): IntentDefinitionFile => {
  const raw = readFileSync(intentsPath, "utf8");

  return JSON.parse(raw) as IntentDefinitionFile;
};
