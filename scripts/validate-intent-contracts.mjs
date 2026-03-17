import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const rootDir = path.resolve(__dirname, "..");

const readJson = (filePath) => JSON.parse(fs.readFileSync(filePath, "utf8"));

const contractsDir = path.join(rootDir, "contracts");
const intentDefsDir = path.join(rootDir, "contracts", "intents");

/** Collect all non-underscore JSON files from dir and its immediate subdirectories. */
const collectIntentFiles = (dir) => {
  const files = [];
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) {
      for (const sub of fs.readdirSync(path.join(dir, entry.name), {
        withFileTypes: true,
      })) {
        if (
          sub.isFile() &&
          sub.name.endsWith(".json") &&
          !sub.name.startsWith("_")
        ) {
          files.push(path.join(dir, entry.name, sub.name));
        }
      }
    } else if (
      entry.isFile() &&
      entry.name.endsWith(".json") &&
      !entry.name.startsWith("_")
    ) {
      files.push(path.join(dir, entry.name));
    }
  }
  return files;
};

const collectCatalogIntents = () => {
  const files = collectIntentFiles(intentDefsDir);

  const ids = new Set();
  const phrasesById = new Map();

  for (const file of files) {
    const doc = readJson(file);
    const intents = Array.isArray(doc.intents) ? doc.intents : [];
    for (const intent of intents) {
      if (!intent?.id || typeof intent.id !== "string") {
        continue;
      }
      ids.add(intent.id);
      const phrases = Array.isArray(intent.phrases)
        ? intent.phrases.filter((phrase) => typeof phrase === "string")
        : [];
      phrasesById.set(intent.id, phrases);
    }
  }

  return { ids, phrasesById };
};

const collectUxIntentIds = () => {
  const sourcePath = path.join(contractsDir, "intent-ux.json");
  if (!fs.existsSync(sourcePath)) {
    return new Set();
  }

  const doc = readJson(sourcePath);
  const ids = new Set();
  for (const item of doc.intents ?? []) {
    if (item?.id && typeof item.id === "string") {
      ids.add(item.id);
    }
  }
  return ids;
};

const collectExportMetadataIntents = () => {
  const metadataPath = path.join(contractsDir, "intent-export-metadata.json");
  const checklistPath = path.join(contractsDir, "checklists.json");

  const metadata = fs.existsSync(metadataPath)
    ? readJson(metadataPath)
    : { system: [] };
  const checklists = fs.existsSync(checklistPath)
    ? readJson(checklistPath)
    : { checklists: [] };

  return {
    system: new Set(metadata.system ?? []),
    checklists: new Set(
      (checklists.checklists ?? []).map((item) => item.id).filter(Boolean),
    ),
  };
};

const findSubsetViolations = (subset, superset, label) => {
  const missing = [...subset].filter((value) => !superset.has(value));
  if (missing.length > 0) {
    return `${label} missing from catalog (${missing.length}):\n  ${missing.join("\n  ")}`;
  }
  return null;
};

const validateChecklistNamespace = (ids) => {
  const disallowed = [...ids].filter((id) => id.startsWith("CHECKLIST."));
  if (disallowed.length > 0) {
    return `Legacy checklist namespace CHECKLIST.* is not allowed in contracts (${disallowed.length}):\n  ${disallowed.join("\n  ")}`;
  }
  return null;
};

const collectCrossIntentTriggerViolations = (uxDocIds, catalogIds) => {
  const uxPath = path.join(contractsDir, "intent-ux.json");
  if (!fs.existsSync(uxPath)) {
    return [];
  }

  const doc = readJson(uxPath);
  const violations = [];

  for (const intent of doc.intents ?? []) {
    const intentId = intent?.id;
    if (!intentId || typeof intentId !== "string") {
      continue;
    }
    const triggers = Array.isArray(intent.triggers) ? intent.triggers : [];
    for (const trigger of triggers) {
      if (typeof trigger !== "string") {
        continue;
      }
      const maybeIntentRef = trigger.trim();
      if (maybeIntentRef === intentId) {
        continue;
      }
      if (
        (uxDocIds.has(maybeIntentRef) || catalogIds.has(maybeIntentRef)) &&
        maybeIntentRef.includes(".")
      ) {
        violations.push(
          `${intentId}: trigger references intent id ${maybeIntentRef}`,
        );
      }
    }
  }

  return violations;
};

const collectLexicalMismatches = (catalogPhrasesById) => {
  const uxPath = path.join(contractsDir, "intent-ux.json");
  if (!fs.existsSync(uxPath)) {
    return [];
  }

  const doc = readJson(uxPath);
  const mismatches = [];

  for (const intent of doc.intents ?? []) {
    const intentId = intent?.id;
    if (!intentId || typeof intentId !== "string") {
      continue;
    }

    const triggers = Array.isArray(intent.triggers)
      ? intent.triggers
          .filter((value) => typeof value === "string")
          .map((value) => value.trim().toLowerCase())
      : [];

    if (triggers.length === 0) {
      continue;
    }

    const phrases = (catalogPhrasesById.get(intentId) ?? []).map((value) =>
      value.trim().toLowerCase(),
    );
    if (phrases.length === 0) {
      continue;
    }

    const overlap = triggers.some((trigger) => phrases.includes(trigger));
    if (!overlap) {
      mismatches.push(`${intentId}: triggers do not overlap catalog phrases`);
    }
  }

  return mismatches;
};

const collectJesterCommandsJsonIds = () => {
  const commandsPath = path.join(contractsDir, "aircraft/f-14/commands.json");
  if (!fs.existsSync(commandsPath)) {
    return new Set();
  }
  const doc = readJson(commandsPath);
  return new Set((doc.commands ?? []).map((c) => c.id).filter(Boolean));
};

const validateJesterCommandsCoverage = (catalogIds, commandsJsonIds) => {
  const jesterCatalogIds = [...catalogIds].filter((id) =>
    id.startsWith("JESTER."),
  );
  const missing = jesterCatalogIds.filter((id) => !commandsJsonIds.has(id));
  if (missing.length > 0) {
    return `JESTER intents in contracts/intents/f-14/jester.json missing from contracts/aircraft/f-14/commands.json (${missing.length}):\n  ${missing.join("\n  ")}`;
  }
  return null;
};

const run = () => {
  const errors = [];
  const { ids: catalogIds, phrasesById: catalogPhrasesById } =
    collectCatalogIntents();
  const exportMetadata = collectExportMetadataIntents();
  const exportedIds = new Set([
    ...exportMetadata.system,
    ...exportMetadata.checklists,
  ]);
  const uxIds = collectUxIntentIds();
  const commandsJsonIds = collectJesterCommandsJsonIds();

  const jesterCoverageError = validateJesterCommandsCoverage(
    catalogIds,
    commandsJsonIds,
  );
  if (jesterCoverageError) {
    errors.push(jesterCoverageError);
  }

  const uxSubsetError = findSubsetViolations(
    uxIds,
    catalogIds,
    "contracts/intent-ux.json",
  );
  if (uxSubsetError) {
    errors.push(uxSubsetError);
  }

  const checklistNamespaceError = validateChecklistNamespace(
    new Set([...exportedIds, ...uxIds]),
  );
  if (checklistNamespaceError) {
    errors.push(checklistNamespaceError);
  }

  const crossIntentViolations = collectCrossIntentTriggerViolations(
    uxIds,
    catalogIds,
  );
  if (crossIntentViolations.length > 0) {
    errors.push(
      `Cross-intent trigger reference violations (${crossIntentViolations.length}):\n  ${crossIntentViolations.join("\n  ")}`,
    );
  }

  const lexicalMismatches = collectLexicalMismatches(catalogPhrasesById);
  if (lexicalMismatches.length > 0) {
    console.warn(
      `[intent-contracts] Lexical trigger/phrase mismatch audit (${lexicalMismatches.length}):\n  ${lexicalMismatches.join("\n  ")}`,
    );
  }

  if (errors.length > 0) {
    console.error("[intent-contracts] Validation failed:\n");
    for (const error of errors) {
      console.error(`- ${error}\n`);
    }
    process.exit(1);
  }

  console.log("[intent-contracts] Validation passed");
};

run();
