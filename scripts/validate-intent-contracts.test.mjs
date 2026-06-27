import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { createIntentDefinitionValidator } from "./validate-intent-contracts.mjs";

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const rootDir = path.resolve(__dirname, "..");
const schema = JSON.parse(
  fs.readFileSync(
    path.join(rootDir, "contracts/intent-definition.schema.json"),
    "utf8",
  ),
);
const validate = createIntentDefinitionValidator(schema);

const makeDoc = (intentOverrides = {}) => ({
  recipient_class: "ATC",
  routing_category: "atc",
  intents: [
    {
      id: "COMMS.ATC_SCHEMA_TEST",
      description: "Schema test",
      phrases: ["schema test"],
      ...intentOverrides,
    },
  ],
});

test("intent-definition validation accepts every canonical allowed phase", () => {
  const findings = validate(
    makeDoc({
      allowed_phases: [
        "Startup",
        "Taxi",
        "Takeoff",
        "Enroute",
        "Bfm",
        "Refuel",
        "Approach",
        "Landing",
        "Shutdown",
      ],
    }),
  );

  assert.deepEqual(findings, []);
});

test("intent-definition validation rejects invalid allowed phase shapes", () => {
  for (const allowed_phases of [
    "Taxi",
    [],
    ["Unknown"],
    [""],
    ["Taxi", "Taxi"],
  ]) {
    const findings = validate(makeDoc({ allowed_phases }));
    assert.notDeepEqual(
      findings,
      [],
      `${JSON.stringify(allowed_phases)} should fail`,
    );
  }
});

test("intent-definition validation rejects unknown intent fields", () => {
  const findings = validate(makeDoc({ unsupported_field: true }));

  assert(
    findings.some((finding) =>
      finding.includes("unsupported_field is not allowed"),
    ),
    findings.join("\n"),
  );
});
