import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import Ajv2020 from "ajv/dist/2020.js";
import addFormats from "ajv-formats";
import { fromMarkdown } from "mdast-util-from-markdown";
import { prepareUnifiedStateFixture } from "../prepare-unified-state-fixture.cjs";
import { validateCharacterAVContract } from "./validate-character-av-v3.cjs";
import { validateFrontendActivationContract } from "./validate-frontend-activation-contract.cjs";
import { validateIntegrationAdminContract } from "./validate-integration-admin-contract.cjs";
import { validateRioLocalLifecycleContract } from "./validate-rio-local-lifecycle.cjs";
import { validateRioVoiceV4Contract } from "./validate-rio-voice-v4.cjs";

const rootDir = path.resolve(import.meta.dirname, "../..");
const contractsDir = path.join(rootDir, "contracts");
const fixturesDir = path.join(contractsDir, "fixtures");

const loadJson = (file) =>
  JSON.parse(fs.readFileSync(path.join(contractsDir, file), "utf8"));

const ajv = new Ajv2020({ allErrors: true });
ajv.addFormat(
  "kiki-context-identifier",
  (text) => text.length > 0 && Buffer.byteLength(text, "utf8") <= 128,
);
addFormats(ajv, ["date-time", "uuid"]);
ajv.addSchema(loadJson("cockpit-catalog.schema.json"));
ajv.addSchema(loadJson("context.schema.json"));

ajv.addSchema(loadJson("schemas/callability-entry.schema.json"));
ajv.addSchema(loadJson("schemas/telemetry-payload.schema.json"));
ajv.addSchema(loadJson("schemas/state-comms-payload.schema.json"));

const validateFile = (
  schemaFile,
  dataFile,
  input = path.join(contractsDir, dataFile),
) => {
  const schema = loadJson(schemaFile);
  const data = JSON.parse(fs.readFileSync(input, "utf8"));
  const validate =
    (schema.$id && ajv.getSchema(schema.$id)) || ajv.compile(schema);

  if (!validate(data)) {
    const errors = validate.errors
      ?.map((error) => `${error.instancePath} ${error.message}`)
      .join("\n");
    throw new Error(`Validation failed for ${dataFile}:\n${errors}`);
  }
  return { validate, data };
};

const validateTelemetryExample = (validate) => {
  const file = "docs/ipc/core-rio.md";
  const label = `${file}: Example Stream Frame`;
  const { children } = fromMarkdown(
    fs.readFileSync(path.join(rootDir, file), "utf8"),
  );
  const headings = children.filter(
    (node) =>
      node.type === "heading" &&
      node.depth === 3 &&
      node.children[0]?.value === "Example Stream Frame",
  );
  assert.equal(headings.length, 1, `Expected one heading for ${label}`);
  const block = children[children.indexOf(headings[0]) + 1];
  assert.ok(
    block?.type === "code" && block.lang === "json",
    `Expected JSON after ${label}`,
  );
  const frame = JSON.parse(block.value);
  assert.equal(frame?.type, "telemetry", label);
  assert.ok(validate(frame), `${label}: ${ajv.errorsText(validate.errors)}`);
};

const validateTelemetryValues = (name, validate, data) => {
  for (const value of [true, 1.5, "on", null, [], {}]) {
    assert.equal(
      validate({ ...data, bios: { CONTROL: value } }),
      ["boolean", "number", "string"].includes(typeof value),
      `${name} BIOS: ${JSON.stringify(value)}`,
    );
  }

  const output = {
    identifier: "CONTROL",
    component_id: "needle",
    role: "indicator",
    role_status: "known",
    status: "available",
    reason: "",
    output_index: 0,
    output_spec: {},
    export_fraction: null,
    draw_argument: null,
    argument_number: null,
    reading: null,
    units: null,
  };
  for (const raw of [42, "on", null, 1.5, false, [], {}]) {
    const gauges = {
      source: null,
      outputs: [{ ...output, raw }],
      unavailable_reason: null,
    };
    assert.equal(
      validate({ ...data, gauges }),
      Number.isInteger(raw) || typeof raw === "string" || raw === null,
      `${name} gauge raw: ${JSON.stringify(raw)}`,
    );
  }
};

const validateChecklistActionExamples = () => {
  const validate = ajv.compile(loadJson("checklist-action.schema.json"));
  const valid = { action: "advance" };
  if (!validate(valid)) {
    throw new Error("Valid checklist action was rejected");
  }
  for (const invalid of [
    {},
    { action: "skip" },
    { action: "start", extra: true },
  ]) {
    if (validate(invalid)) {
      throw new Error(
        `Invalid checklist action was accepted: ${JSON.stringify(invalid)}`,
      );
    }
  }
};

const validateOwnedBinaryFixtures = () => {
  const manifest = JSON.parse(
    fs.readFileSync(path.join(fixturesDir, "manifest.json"), "utf8"),
  );
  const profile = loadJson("rio-audio-output-v1.json");
  if (
    profile.header_bytes !== 23 ||
    profile.max_message_bytes !== 256 * 1024 ||
    profile.version !== 1 ||
    profile.message_type !== 3
  ) {
    throw new Error("Owned audio profile bounds mismatch");
  }
  for (const fixture of manifest.owned_output) {
    const bytes = fs.readFileSync(path.join(fixturesDir, fixture.file));
    if (bytes.length < profile.header_bytes)
      throw new Error(`${fixture.file}: truncated fixture`);
    if (bytes[0] !== profile.message_type)
      throw new Error(`${fixture.file}: message type mismatch`);
  }
  console.log(
    `Owned binary fixture validation passed: ${manifest.owned_output.length} fixtures`,
  );
};

const run = () => {
  const unifiedStateFixture = prepareUnifiedStateFixture();

  validateFile("intent-ux.schema.json", "intent-ux.json");
  validateChecklistActionExamples();
  validateFile("cockpit-catalog.schema.json", "fixtures/cockpit-catalog.json");
  const cockpitSchema = ajv.getSchema("urn:kiki:cockpit-catalog:v1");
  const cockpit = loadJson("fixtures/cockpit-catalog.json");
  for (const invalid of [
    { ...cockpit, extra: true },
    { ...cockpit, controls: [{ ...cockpit.controls[0], output_index: null }] },
    {
      ...cockpit,
      controls: [{ ...cockpit.controls[0], systems: ["catalog-category"] }],
    },
    { ...cockpit, status: "error" },
    { ...cockpit, controls: Array(65).fill(cockpit.controls[0]) },
  ]) {
    if (cockpitSchema(invalid))
      throw new Error("Invalid cockpit metadata accepted");
  }
  const audioSchema = ajv.compile(loadJson("rio-audio-output.schema.json"));
  const ready = {
    type: "audio_ready",
    version: 1,
    connection_id: "550e8400-e29b-41d4-a716-446655440000",
  };
  if (!audioSchema(ready) || audioSchema({ ...ready, extra: true })) {
    throw new Error("Audio output schema examples failed");
  }
  const terminal = {
    ...ready,
    type: "audio_terminal",
    output_seq: 3,
    source_samples: 24000,
  };
  for (const result of [
    { outcome: "aborted", reason: "interrupted" },
    { outcome: "drained", reason: "completed" },
  ]) {
    const envelope = { ...terminal, ...result };
    if (!audioSchema(envelope)) {
      throw new Error(`Invalid ${result.outcome} terminal without checkpoint`);
    }
    for (const [checkpoint, expectedValid] of [
      [0, true],
      [12000, true],
      [24000, true],
      [-1, false],
      [0.5, false],
      [Number.MAX_SAFE_INTEGER + 1, false],
      [null, false],
      ["12000", false],
    ]) {
      const valid = audioSchema({
        ...envelope,
        playback_checkpoint_source_samples: checkpoint,
      });
      if (valid !== expectedValid) {
        throw new Error(
          `Unexpected schema validity for ${result.outcome} checkpoint ${JSON.stringify(checkpoint)} (expected ${expectedValid})`,
        );
      }
    }
  }
  const receipt = {
    ...terminal,
    type: "audio_final_received",
  };
  if (
    !audioSchema(receipt) ||
    audioSchema({ ...receipt, playback_checkpoint_source_samples: 0 })
  ) {
    throw new Error("Playback checkpoint must be terminal-only");
  }
  validateRioVoiceV4Contract();
  validateCharacterAVContract();
  validateFile(
    "flight-note-transfer-v1.schema.json",
    "fixtures/flight-note-transfer-v1.json",
  );
  const transfer = loadJson("fixtures/flight-note-transfer-v1.json");
  const validateFlightNotes = ajv.getSchema(
    "https://kiki.local/contracts/flight-note-transfer-v1.schema.json#/$defs/payload",
  );
  if (
    createHash("sha256").update(transfer.payload, "utf8").digest("hex") !==
      transfer.sha256 ||
    !validateFlightNotes(JSON.parse(transfer.payload))
  ) {
    throw new Error("Invalid decoded flight note transfer fixture");
  }
  validateRioLocalLifecycleContract(ajv);
  validateIntegrationAdminContract();
  validateFrontendActivationContract();
  validateFile("checklists.schema.json", "checklists.json");
  validateFile(
    "capabilities-catalog.schema.json",
    "fixtures/capabilities-catalog.json",
  );
  validateFile(
    "capability-snapshot.schema.json",
    "fixtures/capability-snapshot.json",
  );
  validateFile(
    "capability-delta.schema.json",
    "fixtures/capability-delta.json",
  );
  validateFile(
    "capability-request.schema.json",
    "fixtures/capability-request.json",
  );
  const telemetry = validateFile(
    "stream-frame.schema.json",
    "fixtures/stream-frame-telemetry.json",
  );
  validateTelemetryExample(telemetry.validate);
  validateTelemetryValues(
    "TelemetryPayload",
    ajv.getSchema("urn:kiki:telemetry-payload"),
    telemetry.data.payload,
  );
  validateFile(
    "stream-frame.schema.json",
    "fixtures/stream-frame-state-comms.json",
  );
  validateFile("stream-frame.schema.json", "fixtures/stream-frame-event.json");
  validateFile("stream-frame.schema.json", "fixtures/stream-frame-status.json");
  validateOwnedBinaryFixtures();

  // Cross-language fixture: generated by cargo test from build_unified_state_typed()
  const unified = validateFile(
    "unified-state.schema.json",
    "fixtures/unified-state-full.json",
    unifiedStateFixture,
  );
  validateTelemetryValues("UnifiedState", unified.validate, unified.data);
  console.log("Unified-state fixture validation passed.");

  console.log("Contract validation passed.");
};

run();
