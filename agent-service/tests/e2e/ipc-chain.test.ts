/**
 * Mode 1: IPC Chain Verification
 *
 * Validates tool_request -> tool_response round-trip for a subset of intents
 * across all categories (COMMS, CHK, SYS, JESTER).
 *
 * Tests protocol correctness, NOT DCS execution success.
 * Both executed: true AND executed: false (with valid blockedReason) pass.
 */
import { expect, beforeAll, afterAll, test } from "vitest";
import { skipIfCoreUnavailable } from "./utils/preflight";
import { WsTestClient } from "./utils/ws-test-client";
import {
  CONTRACT_VERSION,
  BLOCKED_REASONS,
  type Intent,
  type ToolResponse,
} from "../../src/contracts/index";

interface IntentTestCase {
  intent: Intent;
  payload: Record<string, unknown>;
}

const INTENT_TEST_CASES: IntentTestCase[] = [
  { intent: "COMMS.TANKER_REQUEST_REFUEL", payload: {} },
  { intent: "COMMS.GROUND_POWER_ON", payload: {} },
  { intent: "CHK.STARTUP", payload: { action: "start" } },
  { intent: "SYS.RESET_SEAT_POSITION", payload: {} },
  { intent: "JESTER.RADAR_TWS", payload: {} },
  { intent: "JESTER.WEAPON_PHOENIX", payload: {} },
];

skipIfCoreUnavailable()("Mode 1: IPC Chain Verification", () => {
  let client: WsTestClient;

  beforeAll(async () => {
    client = new WsTestClient();
    await client.connect();
  });

  afterAll(() => {
    client.disconnect();
  });

  test.each(INTENT_TEST_CASES)(
    "IPC chain: $intent",
    async ({ intent, payload }) => {
      const start = performance.now();
      const response: ToolResponse = await client.sendToolRequest(
        intent,
        payload,
      );
      const latencyMs = (performance.now() - start).toFixed(1);

      const logParts = [
        `[ipc-chain] ${intent}`,
        `executed=${response.executed}`,
      ];
      if (!response.executed && response.blockedReason) {
        logParts.push(`blockedReason=${response.blockedReason}`);
      }
      logParts.push(`latency=${latencyMs}ms`);
      console.log(logParts.join(" | "));

      expect(response.traceId).toBeDefined();
      expect(typeof response.traceId).toBe("string");

      expect(response.version).toBe(CONTRACT_VERSION);

      expect(typeof response.executed).toBe("boolean");

      if (response.executed === false) {
        expect(response.blockedReason).toBeDefined();
        expect(BLOCKED_REASONS).toContain(response.blockedReason);
      }

      // Schema validation performed automatically by WsTestClient.handleToolResponse()
    },
    15_000,
  );
});
