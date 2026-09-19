/**
 * Mode 1: IPC Chain Verification
 *
 * Validates tool_request -> tool_response round-trip for a subset of intents
 * across all categories (COMMS, CHK, SYS, JESTER).
 *
 * Tests protocol correctness, NOT DCS execution success.
 * Both executed: true AND executed: false (with valid blocked_reason) pass.
 */
import { afterAll, beforeAll, describe, expect, test } from "vitest";
import {
  BLOCKED_REASONS,
  CONTRACT_VERSION,
  type Intent,
  type ToolResponse,
} from "../../src/contracts/index";
import { checkCoreConnectivity } from "./utils/preflight";
import { WsTestClient } from "./utils/ws-test-client";

interface IntentTestCase {
  intent: Intent;
  payload: Record<string, unknown>;
}

const INTENT_TEST_CASES: IntentTestCase[] = [
  { intent: "COMMS.TANKER_REQUEST_REFUEL", payload: {} },
  { intent: "COMMS.GROUND_POWER_ON", payload: {} },
  { intent: "SYS.RESET_SEAT_POSITION", payload: {} },
  { intent: "JESTER.RADAR_TWS", payload: {} },
  { intent: "JESTER.WEAPON_PHOENIX", payload: {} },
];

const coreUnavailable = !(await checkCoreConnectivity());

describe.skipIf(coreUnavailable)("Mode 1: IPC Chain Verification", () => {
  let client: WsTestClient;

  beforeAll(async () => {
    client = new WsTestClient();
    await client.connect();
  });

  afterAll(() => {
    client.disconnect();
  });

  test.each(INTENT_TEST_CASES)("IPC chain: $intent", async ({
    intent,
    payload,
  }) => {
    const start = performance.now();
    const response: ToolResponse = await client.sendToolRequest(
      intent,
      payload,
    );
    const latencyMs = (performance.now() - start).toFixed(1);

    const logParts = [`[ipc-chain] ${intent}`, `executed=${response.executed}`];
    if (!response.executed && response.blocked_reason) {
      logParts.push(`blocked_reason=${response.blocked_reason}`);
    }
    logParts.push(`latency=${latencyMs}ms`);
    console.log(logParts.join(" | "));

    expect(response.trace_id).toBeDefined();
    expect(typeof response.trace_id).toBe("string");

    expect(response.version).toBe(CONTRACT_VERSION);

    expect(typeof response.executed).toBe("boolean");

    if (response.executed === false) {
      expect(response.blocked_reason).toBeDefined();
      expect(BLOCKED_REASONS).toContain(response.blocked_reason);
    }

    // Schema validation performed automatically by WsTestClient.handleToolResponse()
  }, 15_000);

  test("IPC chain: checklist lifecycle exposes state and rejects invalid transitions", async () => {
    const started = await client.sendToolRequest("CHK.LANDING", {
      action: "start",
    });
    expect(started.version).toBe(CONTRACT_VERSION);
    expect(started.trace_id).toBeDefined();
    expect(started.executed).toBe(true);
    expect(started.suggestions).toContain(
      "CHK.LANDING is active: Fuel state — CHECK.",
    );

    const duplicateStart = await client.sendToolRequest("CHK.LANDING", {
      action: "start",
    });
    expect(duplicateStart.executed).toBe(false);
    expect(duplicateStart.blocked_reason).toBe("WRONG_INPUT");
    expect(duplicateStart.suggestions).toContain(
      "CHK.LANDING is active: Fuel state — CHECK.",
    );

    const advanced = await client.sendToolRequest("CHK.LANDING", {
      action: "advance",
    });
    expect(advanced.executed).toBe(true);
    expect(advanced.suggestions).toContain(
      "CHK.LANDING is active: Hook — DOWN.",
    );

    const aborted = await client.sendToolRequest("CHK.LANDING", {
      action: "abort",
    });
    expect(aborted.executed).toBe(true);
    expect(aborted.suggestions).toContain(
      "CHK.LANDING is aborted: Hook — DOWN.",
    );

    const terminalAdvance = await client.sendToolRequest("CHK.LANDING", {
      action: "advance",
    });
    expect(terminalAdvance.executed).toBe(false);
    expect(terminalAdvance.blocked_reason).toBe("WRONG_INPUT");
    expect(terminalAdvance.suggestions).toContain(
      "CHK.LANDING is aborted: Hook — DOWN.",
    );
  }, 15_000);
});
