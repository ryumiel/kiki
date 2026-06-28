import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const rootDir = path.resolve(__dirname, "..");

const readJson = (filePath) => JSON.parse(fs.readFileSync(filePath, "utf8"));

const contractsDir = path.join(rootDir, "contracts");
const intentDefsDir = path.join(rootDir, "contracts", "intents");
export const approvedPhaseGatedIntentPhases = new Map([
  ["COMMS.ATC_REQUEST_TAXI_TO_RUNWAY", ["Startup", "Taxi"]],
  ["COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF", ["Startup", "Taxi"]],
  ["COMMS.ATC_REQUEST_TAKEOFF", ["Startup", "Taxi", "Takeoff"]],
  ["COMMS.ATC_TOWER_REQUEST_TAKEOFF", ["Startup", "Taxi", "Takeoff"]],
  ["COMMS.ATC_REQUEST_LANDING", ["Approach", "Landing"]],
  ["COMMS.BALL_CALL", ["Approach", "Landing"]],
  ["COMMS.CARRIER_CALL_BALL", ["Approach", "Landing"]],
]);

const approvedPhaseGatedIntentIds = new Set([
  ...approvedPhaseGatedIntentPhases.keys(),
]);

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

export const createIntentDefinitionValidator = (schema) => {
  const topLevelProps = schema.properties ?? {};
  const intentSchema = topLevelProps.intents?.items ?? {};
  const intentProps = intentSchema.properties ?? {};
  const recipientClasses = new Set(topLevelProps.recipient_class?.enum ?? []);
  const routingCategories = new Set(topLevelProps.routing_category?.enum ?? []);
  const phaseNames = new Set(schema.definitions?.flightPhaseName?.enum ?? []);
  const commandTypes = new Set(intentProps.command_type?.enum ?? []);
  const phrasePattern = new RegExp(intentProps.phrases?.items?.pattern ?? ".*");

  const requireString = (value, location, label) => {
    if (typeof value !== "string" || value.length === 0) {
      return `${location}/${label} must be a non-empty string`;
    }
    return null;
  };

  const validateStringArray = (
    value,
    location,
    label,
    { minItems = 0, pattern } = {},
  ) => {
    const findings = [];
    if (!Array.isArray(value)) {
      return [`${location}/${label} must be an array`];
    }
    if (value.length < minItems) {
      findings.push(
        `${location}/${label} must contain at least ${minItems} item(s)`,
      );
    }
    value.forEach((item, index) => {
      if (typeof item !== "string" || item.length === 0) {
        findings.push(
          `${location}/${label}/${index} must be a non-empty string`,
        );
      } else if (pattern && !pattern.test(item)) {
        findings.push(`${location}/${label}/${index} must match ${pattern}`);
      }
    });
    return findings;
  };

  const validateIntegerArray = (value, location, label) => {
    const findings = [];
    if (!Array.isArray(value)) {
      return [`${location}/${label} must be an array`];
    }
    value.forEach((item, index) => {
      if (!Number.isInteger(item) || item < 0 || item > 255) {
        findings.push(
          `${location}/${label}/${index} must be an integer from 0 to 255`,
        );
      }
    });
    return findings;
  };

  const validateDirectCommand = (value, location) => {
    const findings = [];
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      return [`${location}/direct_command must be an object`];
    }
    const allowed = new Set(["device", "command", "value"]);
    for (const key of Object.keys(value)) {
      if (!allowed.has(key)) {
        findings.push(`${location}/direct_command/${key} is not allowed`);
      }
    }
    for (const key of ["device", "command"]) {
      if (!Number.isInteger(value[key])) {
        findings.push(`${location}/direct_command/${key} must be an integer`);
      }
    }
    if (typeof value.value !== "number" || !Number.isFinite(value.value)) {
      findings.push(`${location}/direct_command/value must be a finite number`);
    }
    return findings;
  };

  const validateAllowedPhases = (value, location) => {
    const findings = validateStringArray(value, location, "allowed_phases", {
      minItems: 1,
    });
    if (findings.length > 0) {
      return findings;
    }
    const seen = new Set();
    value.forEach((phase, index) => {
      if (!phaseNames.has(phase)) {
        findings.push(
          `${location}/allowed_phases/${index} must be one of ${[...phaseNames].join(", ")}`,
        );
      }
      if (seen.has(phase)) {
        findings.push(
          `${location}/allowed_phases/${index} duplicates ${phase}`,
        );
      }
      seen.add(phase);
    });
    return findings;
  };

  return (doc) => {
    const findings = [];

    for (const key of Object.keys(doc)) {
      if (!Object.hasOwn(topLevelProps, key)) {
        findings.push(`/${key} is not allowed`);
      }
    }
    if (!recipientClasses.has(doc.recipient_class)) {
      findings.push(
        `/recipient_class must be one of ${[...recipientClasses].join(", ")}`,
      );
    }
    if (
      Object.hasOwn(doc, "routing_category") &&
      !routingCategories.has(doc.routing_category)
    ) {
      findings.push(
        `/routing_category must be one of ${[...routingCategories].join(", ")}`,
      );
    }
    if (!Array.isArray(doc.intents)) {
      findings.push("/intents must be an array");
    }

    (Array.isArray(doc.intents) ? doc.intents : []).forEach((intent, index) => {
      const location = `/intents/${index}`;
      if (!intent || typeof intent !== "object" || Array.isArray(intent)) {
        findings.push(`${location} must be an object`);
        return;
      }

      for (const key of Object.keys(intent)) {
        if (!Object.hasOwn(intentProps, key)) {
          findings.push(`${location}/${key} is not allowed`);
        }
      }

      for (const [field, label] of [
        ["id", "id"],
        ["description", "description"],
      ]) {
        const finding = requireString(intent[field], location, label);
        if (finding) findings.push(finding);
      }

      if (typeof intent.id === "string") {
        const pattern =
          doc.recipient_class === "Jester"
            ? /^JESTER\.[A-Z0-9_]+$/
            : /^COMMS\.[A-Z0-9_]+$/;
        if (!pattern.test(intent.id)) {
          findings.push(`${location}/id must match ${pattern}`);
        }
      }

      findings.push(
        ...validateStringArray(intent.phrases, location, "phrases", {
          minItems: 1,
          pattern: phrasePattern,
        }),
      );

      for (const field of [
        "vaicom_slug",
        "vaicom_message_key",
        "routing_category",
        "recipient_type",
        "command_type",
        "voice_feedback",
      ]) {
        if (Object.hasOwn(intent, field) && typeof intent[field] !== "string") {
          findings.push(`${location}/${field} must be a string`);
        }
      }

      if (
        Object.hasOwn(intent, "routing_category") &&
        !routingCategories.has(intent.routing_category)
      ) {
        findings.push(
          `${location}/routing_category must be one of ${[...routingCategories].join(", ")}`,
        );
      }
      if (
        Object.hasOwn(intent, "command_type") &&
        !commandTypes.has(intent.command_type)
      ) {
        findings.push(
          `${location}/command_type must be one of ${[...commandTypes].join(", ")}`,
        );
      }
      if (
        Object.hasOwn(intent, "vaicom_message_id") &&
        !Number.isInteger(intent.vaicom_message_id)
      ) {
        findings.push(`${location}/vaicom_message_id must be an integer`);
      }
      if (
        Object.hasOwn(intent, "cooldown_seconds") &&
        !Number.isInteger(intent.cooldown_seconds)
      ) {
        findings.push(`${location}/cooldown_seconds must be an integer`);
      }
      if (Object.hasOwn(intent, "triggers")) {
        findings.push(
          ...validateStringArray(intent.triggers, location, "triggers"),
        );
      }
      if (Object.hasOwn(intent, "parameter_grammar")) {
        findings.push(
          ...validateStringArray(
            intent.parameter_grammar,
            location,
            "parameter_grammar",
          ),
        );
      }
      if (Object.hasOwn(intent, "keywords")) {
        findings.push(
          ...validateStringArray(intent.keywords, location, "keywords"),
        );
      }
      if (Object.hasOwn(intent, "sequence")) {
        findings.push(
          ...validateIntegerArray(intent.sequence, location, "sequence"),
        );
      }
      if (Object.hasOwn(intent, "key_sequence")) {
        findings.push(
          ...validateIntegerArray(
            intent.key_sequence,
            location,
            "key_sequence",
          ),
        );
      }
      if (Object.hasOwn(intent, "direct_command")) {
        findings.push(
          ...validateDirectCommand(intent.direct_command, location),
        );
      }
      if (Object.hasOwn(intent, "allowed_phases")) {
        findings.push(
          ...validateAllowedPhases(intent.allowed_phases, location),
        );
      }
    });

    return findings;
  };
};

const validateIntentDefinitionSchemas = () => {
  const schemaPath = path.join(contractsDir, "intent-definition.schema.json");
  const schema = readJson(schemaPath);
  const validateIntentDefinition = createIntentDefinitionValidator(schema);
  const errors = [];

  for (const file of collectIntentFiles(intentDefsDir)) {
    const findings = validateIntentDefinition(readJson(file));
    if (findings.length === 0) continue;
    const relative = path.relative(rootDir, file);
    errors.push(
      `${relative} does not match intent-definition.schema.json:\n  ${findings.join("\n  ")}`,
    );
  }

  return errors;
};

export const collectPhaseGatingViolationsForDocs = (docs) => {
  const violations = [];
  const annotated = [];

  for (const doc of docs) {
    if (!Array.isArray(doc.intents)) {
      continue;
    }
    for (const intent of doc.intents) {
      if (!intent || typeof intent.id !== "string") {
        continue;
      }
      if (Object.hasOwn(intent, "allowed_phases")) {
        annotated.push(intent.id);
        if (!approvedPhaseGatedIntentIds.has(intent.id)) {
          violations.push(
            `${intent.id}: allowed_phases is outside the approved first rollout set`,
          );
        } else {
          const expectedPhases = approvedPhaseGatedIntentPhases.get(intent.id);
          if (
            JSON.stringify(intent.allowed_phases) !==
            JSON.stringify(expectedPhases)
          ) {
            violations.push(
              `${intent.id}: allowed_phases must exactly match approved tuple ${expectedPhases.join(", ")}`,
            );
          }
        }
        if (intent.id.startsWith("SYS.")) {
          violations.push(
            `${intent.id}: SYS.* intents must not carry allowed_phases`,
          );
        }
      }
    }
  }

  const annotatedSet = new Set(annotated);
  for (const expected of approvedPhaseGatedIntentIds) {
    if (!annotatedSet.has(expected)) {
      violations.push(
        `${expected}: missing required allowed_phases annotation`,
      );
    }
  }

  const sortedAnnotated = [...annotated].sort();
  const sortedExpected = [...approvedPhaseGatedIntentIds].sort();
  if (JSON.stringify(sortedAnnotated) !== JSON.stringify(sortedExpected)) {
    violations.push(
      `Expected exactly ${sortedExpected.length} phase-gated catalog intents:\n  expected ${sortedExpected.join(", ")}\n  found ${sortedAnnotated.join(", ")}`,
    );
  }

  return violations;
};

const collectPhaseGatingViolations = () =>
  collectPhaseGatingViolationsForDocs(
    collectIntentFiles(intentDefsDir).map((file) => readJson(file)),
  );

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

  errors.push(...validateIntentDefinitionSchemas());

  const phaseGatingViolations = collectPhaseGatingViolations();
  if (phaseGatingViolations.length > 0) {
    errors.push(
      `Flight phase intent gating violations (${phaseGatingViolations.length}):\n  ${phaseGatingViolations.join("\n  ")}`,
    );
  }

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

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  run();
}
