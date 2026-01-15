import { readFileSync } from "fs";
import { fileURLToPath } from "url";
import path from "path";

type ChecklistDefinition = {
  id: string;
  title: string;
  steps: string[];
};

type ChecklistDefinitionFile = {
  version: string;
  checklists: ChecklistDefinition[];
};

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../..");
const checklistsPath = path.join(repoRoot, "shared", "contracts", "checklists.json");

export const loadChecklists = (): ChecklistDefinitionFile => {
  const raw = readFileSync(checklistsPath, "utf8");

  return JSON.parse(raw) as ChecklistDefinitionFile;
};
