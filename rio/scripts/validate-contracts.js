const fs = require("node:fs");
const path = require("node:path");
const Ajv2020 = require("ajv/dist/2020");
const addFormats = require("ajv-formats");

const rootDir = path.resolve(__dirname, "../..");
const contractsDir = path.join(rootDir, "contracts");
const fixturesDir = path.join(contractsDir, "fixtures");

const loadJson = (file) =>
  JSON.parse(fs.readFileSync(path.join(contractsDir, file), "utf8"));

const ajv = new Ajv2020({ allErrors: true });
addFormats(ajv, ["date-time"]);

ajv.addSchema(loadJson("schemas/callability-entry.schema.json"));
ajv.addSchema(loadJson("schemas/telemetry-payload.schema.json"));
ajv.addSchema(loadJson("schemas/state-comms-payload.schema.json"));
ajv.addSchema(loadJson("schemas/state-delta-payload.schema.json"));
ajv.addSchema(loadJson("dcs-bios-delta.schema.json"));

const validateFile = (schemaFile, dataFile) => {
  const schema = loadJson(schemaFile);
  const data = loadJson(dataFile);
  const validate = ajv.compile(schema);

  if (!validate(data)) {
    const errors = validate.errors
      ?.map((error) => `${error.instancePath} ${error.message}`)
      .join("\n");
    throw new Error(`Validation failed for ${dataFile}:\n${errors}`);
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

  console.log(`Binary fixture validation passed: ${count} fixtures`);
};

const run = () => {
  validateFile("intent-ux.schema.json", "intent-ux.json");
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
  console.log("Contract validation passed.");
};

run();
