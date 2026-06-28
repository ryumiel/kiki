import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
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
