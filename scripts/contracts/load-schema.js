import fs from "node:fs";
import path from "node:path";

const rootDir = path.resolve(import.meta.dirname, "../..");
const contractsDir = path.join(rootDir, "contracts");

const loadSchema = (file) => {
  const schemaPath = path.join(contractsDir, file);
  return JSON.parse(fs.readFileSync(schemaPath, "utf8"));
};

export { loadSchema };
