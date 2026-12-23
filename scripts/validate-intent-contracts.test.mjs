import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import Ajv from "ajv";
import {
  approvedPhaseGatedIntentPhases,
  collectPhaseGatingViolationsForDocs,
  createIntentDefinitionValidator,
} from "./validate-intent-contracts.mjs";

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

test("schema and catalog validator enforce u32 cooldowns and command IDs", () => {
  const ajv = new Ajv({ strict: true });
  // Ajv registers draft-07 under HTTP; this contract uses its HTTPS alias.
  ajv.addMetaSchema(
    ajv.getSchema("http://json-schema.org/draft-07/schema").schema,
    "https://json-schema.org/draft-07/schema",
  );
  const validateSchema = ajv.compile(schema);
  const check = (overrides, expected) => {
    const doc = makeDoc(overrides);
    const label = JSON.stringify(overrides);
    assert.equal(validateSchema(doc), expected, `schema: ${label}`);
    assert.equal(validate(doc).length === 0, expected, `validator: ${label}`);
  };
  check({}, true);
  check({ cooldown_seconds: 86401 }, true);
  check(JSON.parse('{"cooldown_seconds":18446744073709551615}'), false);
  for (const field of [
    "cooldown_seconds",
    "vaicom_message_id",
    "device",
    "command",
  ]) {
    const intent = (value) =>
      field === "device" || field === "command"
        ? {
            direct_command: {
              device: 1,
              command: 2,
              value: -1.5,
              [field]: value,
            },
          }
        : { [field]: value };
    for (const value of [0, 4294967295]) check(intent(value), true);
    for (const value of [-1, 0.5, 4294967296]) check(intent(value), false);
  }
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

const makePhaseGateDoc = (intents) => ({
  recipient_class: "ATC",
  routing_category: "atc",
  intents,
});

const approvedPhaseGateIntents = () =>
  [...approvedPhaseGatedIntentPhases].map(([id, allowed_phases]) => ({
    id,
    allowed_phases,
  }));

test("phase-gated rollout validation accepts the exact approved tuple set", () => {
  const findings = collectPhaseGatingViolationsForDocs([
    makePhaseGateDoc(approvedPhaseGateIntents()),
  ]);

  assert.deepEqual(findings, []);
});

test("phase-gated rollout validation rejects missing, extra, and mismatched tuples", () => {
  const missing = approvedPhaseGateIntents().filter(
    (intent) => intent.id !== "COMMS.CARRIER_CALL_BALL",
  );
  assert(
    collectPhaseGatingViolationsForDocs([makePhaseGateDoc(missing)]).some(
      (finding) =>
        finding.includes(
          "COMMS.CARRIER_CALL_BALL: missing required allowed_phases annotation",
        ),
    ),
  );

  const extra = [
    ...approvedPhaseGateIntents(),
    { id: "COMMS.ATC_INBOUND", allowed_phases: ["Approach"] },
  ];
  assert(
    collectPhaseGatingViolationsForDocs([makePhaseGateDoc(extra)]).some(
      (finding) =>
        finding.includes(
          "COMMS.ATC_INBOUND: allowed_phases is outside the approved first rollout set",
        ),
    ),
  );

  const mismatched = approvedPhaseGateIntents().map((intent) =>
    intent.id === "COMMS.ATC_REQUEST_TAKEOFF"
      ? { ...intent, allowed_phases: ["Taxi", "Takeoff"] }
      : intent,
  );
  assert(
    collectPhaseGatingViolationsForDocs([makePhaseGateDoc(mismatched)]).some(
      (finding) =>
        finding.includes(
          "COMMS.ATC_REQUEST_TAKEOFF: allowed_phases must exactly match approved tuple Startup, Taxi, Takeoff",
        ),
    ),
  );

  const sysAnnotated = [
    ...approvedPhaseGateIntents(),
    { id: "SYS.TEST_ONLY", allowed_phases: ["Startup"] },
  ];
  assert(
    collectPhaseGatingViolationsForDocs([makePhaseGateDoc(sysAnnotated)]).some(
      (finding) =>
        finding.includes("SYS.TEST_ONLY: SYS.* intents must not carry"),
    ),
  );
});
