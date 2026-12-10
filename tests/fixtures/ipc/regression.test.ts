import { readFileSync } from "node:fs";
import path from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  BLOCKED_REASONS,
  CONTRACT_VERSION,
  type Intent,
} from "../contracts/index";
import { type CoreFixture, startCoreFixture } from "./utils/core-fixture";
import { WsTestClient } from "./utils/ws-test-client";

const scenario = JSON.parse(
  readFileSync(path.join(__dirname, "scenarios/core-subset.yaml"), "utf8"),
) as {
  test_cases: {
    name: string;
    expected_intent: Intent;
    ipc_payload: Record<string, unknown>;
  }[];
};

describe("Core IPC regression", () => {
  let client: WsTestClient;
  let core: CoreFixture;

  beforeAll(async () => {
    core = await startCoreFixture();
    client = new WsTestClient(core.url, { authToken: core.token });
    await client.connect();
  }, 180_000);

  afterAll(async () => {
    client?.disconnect();
    await core?.close();
  });

  for (const testCase of scenario.test_cases) {
    it(testCase.name, async () => {
      const response = await client.sendToolRequest(
        testCase.expected_intent,
        testCase.ipc_payload,
      );
      expect(response.trace_id).toBeDefined();
      expect(typeof response.trace_id).toBe("string");
      expect(response.version).toBe(CONTRACT_VERSION);
      expect(typeof response.executed).toBe("boolean");
      if (response.executed === false) {
        expect(response.blocked_reason).toBeDefined();
        expect(BLOCKED_REASONS).toContain(response.blocked_reason);
      }
    }, 15_000);
  }
});
