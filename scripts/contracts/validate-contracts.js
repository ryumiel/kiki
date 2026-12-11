import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import Ajv2020 from "ajv/dist/2020.js";
import addFormats from "ajv-formats";
import { prepareUnifiedStateFixture } from "../prepare-unified-state-fixture.cjs";
import { validateFrontendActivationContract } from "./validate-frontend-activation-contract.cjs";
import { validateIntegrationAdminContract } from "./validate-integration-admin-contract.cjs";
import { validateNativeClientContract } from "./validate-native-client-contract.cjs";
import { validateRemoteClientContract } from "./validate-remote-client-contract.cjs";
import { validateRioLocalLifecycleContract } from "./validate-rio-local-lifecycle.cjs";
import { validateRioVoiceV3Contract } from "./validate-rio-voice-v3.cjs";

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
ajv.addSchema(loadJson("schemas/state-delta-payload.schema.json"));
ajv.addSchema(loadJson("dcs-bios-delta.schema.json"));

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

// Inline binary header decode: 6-byte header (no TS module import needed at CJS/ESM boundary)
// Byte 0: msgType, Bytes 1-4: sampleRate LE uint32, Byte 5: isFinal flag (0x01 = true)
const decodeBinaryHeader = (buf) => {
  if (buf.length < 6) {
    throw new Error(`Buffer too short: ${buf.length} bytes (minimum 6)`);
  }
  return {
    msgType: buf[0],
    sampleRate: buf.readUInt32LE(1),
    isFinal: (buf[5] & 0x01) !== 0,
    payloadLength: buf.length - 6,
  };
};

const validateBinaryFixtures = () => {
  const manifest = JSON.parse(
    fs.readFileSync(path.join(fixturesDir, "manifest.json"), "utf8"),
  );
  let count = 0;

  for (const fixture of manifest.fixtures) {
    const filePath = path.join(fixturesDir, fixture.file);
    const bytes = fs.readFileSync(filePath);
    const decoded = decodeBinaryHeader(bytes);
    const exp = fixture.expected;

    if (decoded.msgType !== exp.msgType) {
      throw new Error(
        `${fixture.file}: msgType mismatch — expected ${exp.msgType}, got ${decoded.msgType}`,
      );
    }
    if (decoded.sampleRate !== exp.sampleRate) {
      throw new Error(
        `${fixture.file}: sampleRate mismatch — expected ${exp.sampleRate}, got ${decoded.sampleRate}`,
      );
    }
    if (decoded.isFinal !== exp.isFinal) {
      throw new Error(
        `${fixture.file}: isFinal mismatch — expected ${exp.isFinal}, got ${decoded.isFinal}`,
      );
    }
    if (decoded.payloadLength !== exp.payloadLength) {
      throw new Error(
        `${fixture.file}: payloadLength mismatch — expected ${exp.payloadLength}, got ${decoded.payloadLength}`,
      );
    }

    count++;
  }

  console.log(`Binary fixture validation passed: ${count} capture fixtures`);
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
  validateNativeClientContract();
  validateRioVoiceV3Contract();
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
  validateRemoteClientContract();
  validateFile(
    "memory-transfer-v1.schema.json",
    "fixtures/memory-transfer-v1.json",
  );
  const memoryTransfer = loadJson("fixtures/memory-transfer-v1.json");
  const memoryPayload = ajv.compile({
    $ref: "https://kiki.local/contracts/memory-transfer-v1.schema.json#/$defs/payload",
  });
  if (
    !memoryPayload(JSON.parse(memoryTransfer.payload)) ||
    createHash("sha256").update(memoryTransfer.payload).digest("hex") !==
      memoryTransfer.digest
  ) {
    throw new Error("Invalid memory transfer payload or digest");
  }

  validateFile("checklists.schema.json", "checklists.json");
  validateFile("fallback-audio.schema.json", "fallback-audio-example.json");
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
  validateFile(
    "stream-frame.schema.json",
    "fixtures/stream-frame-telemetry.json",
  );
  validateFile(
    "stream-frame.schema.json",
    "fixtures/stream-frame-state-comms.json",
  );
  validateFile(
    "stream-frame.schema.json",
    "fixtures/stream-frame-state-delta.json",
  );
  validateFile("stream-frame.schema.json", "fixtures/stream-frame-event.json");
  validateFile("stream-frame.schema.json", "fixtures/stream-frame-status.json");
  validateBinaryFixtures();
  validateOwnedBinaryFixtures();

  // Cross-language fixture: generated by cargo test from build_unified_state_typed()
  validateFile(
    "unified-state.schema.json",
    "fixtures/unified-state-full.json",
    unifiedStateFixture,
  );
  console.log("Unified-state fixture validation passed.");

  console.log("Contract validation passed.");
};

run();
