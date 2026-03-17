import { readFileSync } from "node:fs";
import path from "node:path";

type ChecklistDefinition = {
  id: string;
  title: string;
  steps: string[];
};

type ChecklistDefinitionFile = {
  version: string;
  checklists: ChecklistDefinition[];
};

const repoRoot = path.resolve(__dirname, "../../..");
const checklistsPath = path.join(
  repoRoot,
  "shared",
  "contracts",
  "checklists.json",
);

export const loadChecklists = (): ChecklistDefinitionFile => {
  const raw = readFileSync(checklistsPath, "utf8");

  return JSON.parse(raw) as ChecklistDefinitionFile;
};
