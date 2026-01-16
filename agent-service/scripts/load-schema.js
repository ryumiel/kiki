const fs = require("fs");
const path = require("path");

const rootDir = path.resolve(__dirname, "../..");
const contractsDir = path.join(rootDir, "shared", "contracts");

const loadSchema = (file) => {
  const schemaPath = path.join(contractsDir, file);
  return JSON.parse(fs.readFileSync(schemaPath, "utf8"));
};

module.exports = { loadSchema };
