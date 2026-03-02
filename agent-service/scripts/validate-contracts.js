const fs = require("fs");
const path = require("path");
const Ajv2020 = require("ajv/dist/2020");

const rootDir = path.resolve(__dirname, "../..");
const contractsDir = path.join(rootDir, "contracts");

const loadJson = (file) => JSON.parse(fs.readFileSync(path.join(contractsDir, file), "utf8"));

const ajv = new Ajv2020({ allErrors: true });

const validateFile = (schemaFile, dataFile) => {
  const schema = loadJson(schemaFile);
  const data = loadJson(dataFile);
  const validate = ajv.compile(schema);

  if (!validate(data)) {
    const errors = validate.errors?.map((error) => `${error.instancePath} ${error.message}`).join("\n");
    throw new Error(`Validation failed for ${dataFile}:\n${errors}`);
  }
};

const run = () => {
  validateFile("intent-ux.schema.json", "intent-ux.json");
  validateFile("checklists.schema.json", "checklists.json");
  validateFile("fallback-audio.schema.json", "fallback-audio-example.json");
  console.log("Contract validation passed.");
};

run();
