/**
 * Mode 2: xAI Intent Recognition Accuracy
 *
 * Requires XAI_API_KEY — suite skips gracefully when unavailable.
 * Tests run SEQUENTIALLY (one sendText at a time) to avoid xAI race conditions.
 */
import { it, expect, beforeAll, afterAll } from "vitest";
import { skipIfXaiUnavailable } from "./utils/preflight.js";
import { XaiTestClient, type FunctionCallResult } from "./utils/xai-test-client.js";

type IntentTestCase = {
  label: string;
  input: string;
  expectedFunction: string;
  expectedArgs: Record<string, unknown>;
  intentKey: string;
  expectedIntentValue: string;
};

const ACTIVE_CASES: IntentTestCase[] = [
  {
    label: "COMMS.TANKER_REQUEST_REFUEL",
    input: "Texaco, Sniper 3-1, request refuel",
    expectedFunction: "execute_comm",
    expectedArgs: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
    intentKey: "intent",
    expectedIntentValue: "COMMS.TANKER_REQUEST_REFUEL",
  },
  {
    label: "COMMS.GROUND_POWER_ON",
    input: "Chief, ground power on",
    expectedFunction: "execute_comm",
    expectedArgs: { intent: "COMMS.GROUND_POWER_ON" },
    intentKey: "intent",
    expectedIntentValue: "COMMS.GROUND_POWER_ON",
  },
  {
    label: "CHK.STARTUP",
    input: "Start the startup checklist",
    expectedFunction: "run_checklist",
    expectedArgs: { checklist_id: "startup", action: "start" },
    intentKey: "checklist_id",
    expectedIntentValue: "startup",
  },
  {
    label: "SYS.RESET_SEAT_POSITION",
    input: "Reset seat position",
    expectedFunction: "system_action",
    expectedArgs: { action: "reset_seat" },
    intentKey: "action",
    expectedIntentValue: "reset_seat",
  },
];

type SkippedTestCase = {
  label: string;
  intent: string;
  skipReason: string;
};

const SKIPPED_JESTER_CASES: SkippedTestCase[] = [
  {
    label: "JESTER.RADAR_TWS",
    intent: "JESTER.RADAR_TWS",
    skipReason: "No Jester tool in NAVAL_AVIATION_TOOLS",
  },
  {
    label: "JESTER.WEAPON_PHOENIX",
    intent: "JESTER.WEAPON_PHOENIX",
    skipReason: "No Jester tool in NAVAL_AVIATION_TOOLS",
  },
];

function logResult(
  input: string,
  expectedFn: string,
  expectedIntent: string,
  actualFn: string,
  actualIntent: string,
  match: boolean,
  latencyMs: number
): void {
  const status = match ? "PASS" : "FAIL";
  console.log(
    `[xai-intent] ${status} | ` +
      `input="${input}" | ` +
      `expected=${expectedFn}/${expectedIntent} | ` +
      `actual=${actualFn}/${actualIntent} | ` +
      `latency=${latencyMs}ms`
  );
}

skipIfXaiUnavailable()("Mode 2: xAI Intent Recognition Accuracy", () => {
  let client: XaiTestClient;

  beforeAll(async () => {
    client = new XaiTestClient();
    await client.connect();
  }, 60_000);

  afterAll(() => {
    client?.disconnect();
  });

  for (const tc of ACTIVE_CASES) {
    it(
      `recognizes "${tc.label}" from voice input`,
      async () => {
        const start = Date.now();
        const result: FunctionCallResult =
          await client.sendTextAndWaitForFunctionCall(tc.input);
        const latencyMs = Date.now() - start;

        const actualIntentValue = result.args[tc.intentKey] as string;
        const fnMatch = result.name === tc.expectedFunction;
        const intentMatch = actualIntentValue === tc.expectedIntentValue;

        logResult(
          tc.input,
          tc.expectedFunction,
          tc.expectedIntentValue,
          result.name,
          actualIntentValue ?? "(undefined)",
          fnMatch && intentMatch,
          latencyMs
        );

        expect(result.name).toBe(tc.expectedFunction);
        expect(actualIntentValue).toBe(tc.expectedIntentValue);

        for (const [key, value] of Object.entries(tc.expectedArgs)) {
          expect(result.args[key]).toBe(value);
        }
      },
      30_000
    );
  }

  for (const tc of SKIPPED_JESTER_CASES) {
    it.skip(`recognizes "${tc.label}" (SKIPPED: ${tc.skipReason})`, () => {
      expect(true).toBe(true);
    });
  }

  it(
    "does NOT produce a function call for ambiguous non-aviation text",
    async () => {
      const ambiguousText =
        "What's the weather like in San Francisco today?";
      const start = Date.now();

      let receivedFunctionCall = false;
      let errorMessage = "";

      try {
        await client.sendTextAndWaitForFunctionCall(ambiguousText, 10_000);
        receivedFunctionCall = true;
      } catch (err) {
        errorMessage = (err as Error).message;
      }

      const latencyMs = Date.now() - start;

      console.log(
        `[xai-intent] NEGATIVE | ` +
          `input="${ambiguousText}" | ` +
          `got_function_call=${receivedFunctionCall} | ` +
          `error="${errorMessage}" | ` +
          `latency=${latencyMs}ms`
      );

      expect(receivedFunctionCall).toBe(false);
    },
    15_000
  );
});
