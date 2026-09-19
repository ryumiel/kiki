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
import { WebSocketServer } from "ws";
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

const FIXTURE_TOKEN = "e2e-auth-fixture-token";

async function startLoopbackServer(
  onConnection: (socket: import("ws").WebSocket) => void,
): Promise<{ url: string; close: () => Promise<void> }> {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await new Promise<void>((resolve) => server.once("listening", resolve));
  server.on("connection", onConnection);

  const address = server.address();
  if (!address || typeof address === "string") {
    throw new Error("Loopback server did not expose a TCP address");
  }

  return {
    url: `ws://127.0.0.1:${address.port}`,
    close: () =>
      new Promise((resolve, reject) =>
        server.close((err) => (err ? reject(err) : resolve())),
      ),
  };
}

function sendCoreHandshake(socket: import("ws").WebSocket): void {
  socket.send(
    JSON.stringify({
      type: "handshake",
      version: CONTRACT_VERSION,
      role: "core",
    }),
  );
}

describe("WsTestClient authentication handshake", () => {
  test("sends the configured IPC token in its client handshake", async () => {
    let receivedHandshake: Record<string, unknown> | undefined;
    let receiveHandshake!: () => void;
    const received = new Promise<void>((resolve) => {
      receiveHandshake = resolve;
    });
    const server = await startLoopbackServer((socket) => {
      sendCoreHandshake(socket);
      socket.once("message", (data) => {
        receivedHandshake = JSON.parse(data.toString()) as Record<
          string,
          unknown
        >;
        receiveHandshake();
      });
    });
    const client = new WsTestClient(server.url, { authToken: FIXTURE_TOKEN });

    try {
      await client.connect();
      await received;
      expect(receivedHandshake).toMatchObject({
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "rio",
        auth_token: FIXTURE_TOKEN,
      });
    } finally {
      client.disconnect();
      await server.close();
    }
  });

  test("omits the token when none is configured", async () => {
    let receivedHandshake: Record<string, unknown> | undefined;
    let receiveHandshake!: () => void;
    const received = new Promise<void>((resolve) => {
      receiveHandshake = resolve;
    });
    const server = await startLoopbackServer((socket) => {
      sendCoreHandshake(socket);
      socket.once("message", (data) => {
        receivedHandshake = JSON.parse(data.toString()) as Record<
          string,
          unknown
        >;
        receiveHandshake();
      });
    });
    const client = new WsTestClient(server.url, { authToken: undefined });

    try {
      await client.connect();
      await received;
      expect(receivedHandshake?.auth_token).toBeUndefined();
    } finally {
      client.disconnect();
      await server.close();
    }
  });

  test("rejects setup when the server closes before its handshake", async () => {
    const server = await startLoopbackServer((socket) => socket.close());
    const client = new WsTestClient(server.url, { handshakeTimeoutMs: 100 });

    try {
      await expect(client.connect()).rejects.toThrow(
        "Connection closed before server handshake",
      );
    } finally {
      client.disconnect();
      await server.close();
    }
  });

  test("rejects setup when the server withholds its handshake", async () => {
    const server = await startLoopbackServer(() => undefined);
    const client = new WsTestClient(server.url, { handshakeTimeoutMs: 100 });

    try {
      await expect(client.connect()).rejects.toThrow(
        "Timed out waiting for server handshake",
      );
    } finally {
      client.disconnect();
      await server.close();
    }
  });
});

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

  test.skipIf(!process.env.KIKI_IPC_TOKEN)(
    "IPC chain: Core rejects an invalid configured token",
    async () => {
      const rejectedClient = new WsTestClient(undefined, {
        authToken: `${process.env.KIKI_IPC_TOKEN}-invalid`,
      });

      try {
        await rejectedClient.connect();
        await expect(
          rejectedClient.sendToolRequest("COMMS.GROUND_POWER_ON", {}, 1_000),
        ).rejects.toThrow(/Connection closed|WebSocket not connected/);
      } finally {
        rejectedClient.disconnect();
      }
    },
  );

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
