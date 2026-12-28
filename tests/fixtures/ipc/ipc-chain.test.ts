/**
 * Mode 1: IPC Chain Verification
 *
 * Validates tool_request -> tool_response round-trip for a subset of intents
 * across all categories (COMMS, CHK, SYS, JESTER).
 *
 * Tests protocol correctness, NOT DCS execution success.
 * Both executed: true AND executed: false (with valid blocked_reason) pass.
 */
import { afterAll, beforeAll, describe, expect, test, vi } from "vitest";
import { WebSocketServer } from "ws";
import {
  BLOCKED_REASONS,
  CONTRACT_VERSION,
  type Intent,
  type ToolResponse,
} from "../contracts/index";
import { type CoreFixture, startCoreFixture } from "./utils/core-fixture";
import { WsTestClient } from "./utils/ws-test-client";

interface IntentTestCase {
  intent: Intent;
  payload: Record<string, unknown>;
}

const INTENT_TEST_CASES: IntentTestCase[] = [
  {
    intent: "JESTER.RADAR_ELEVATION_DEGREES",
    payload: { input: "ics", degrees: -3 },
  },
  {
    intent: "JESTER.TUNE_ARC182_PRESET",
    payload: { input: "ics", channel: 30 },
  },
  {
    intent: "JESTER.TUNE_TACAN",
    payload: { input: "ics", channel: 8, band: "Y", mode: "AA" },
  },
  { intent: "COMMS.TANKER_REQUEST_REFUEL", payload: {} },
  { intent: "COMMS.GROUND_POWER_ON", payload: {} },
  { intent: "SYS.RESET_SEAT_POSITION", payload: {} },
  { intent: "JESTER.RADAR_TWS", payload: {} },
  { intent: "JESTER.WEAPON_PHOENIX", payload: {} },
  { intent: "JESTER.LANTIRN_AUTO_DESIGNATE_ON", payload: { input: "ics" } },
  { intent: "JESTER.LANTIRN_AUTO_DESIGNATE_OFF", payload: { input: "ics" } },
  { intent: "JESTER.PAUSE", payload: { input: "ics" } },
  { intent: "JESTER.RESUME", payload: { input: "ics" } },
  { intent: "JESTER.LANTIRN_TRACK_UNIT", payload: { input: "ics", index: 1 } },
  {
    intent: "JESTER.LANTIRN_TRACK_ZONE",
    payload: { input: "ics", index: 100 },
  },
  { intent: "JESTER.LANTIRN_STOP_TRACKING", payload: { input: "ics" } },
];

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

describe("WsTestClient response validation", () => {
  test.each([
    {
      change: { extra: 1 },
      diagnostic: /Schema validation failed: .*additional properties/,
    },
    {
      change: { outcome: "unknown" },
      diagnostic: /Schema validation failed: .*\/outcome .*allowed values/,
    },
  ])("rejects only the matching request for $change", async ({
    change,
    diagnostic,
  }) => {
    const queued = {
      version: CONTRACT_VERSION,
      executed: true,
      outcome: "queued",
    };
    const traces: string[] = [];
    const server = await startLoopbackServer((socket) => {
      sendCoreHandshake(socket);
      socket.on("message", (data) => {
        const message = JSON.parse(data.toString());
        if (message.type !== "tool_request") return;
        traces.push(message.payload.trace_id);
        if (traces.length !== 2) return;

        for (const payload of [
          { ...queued, trace_id: traces[0], ...change },
          { ...queued, trace_id: traces[1] },
        ]) {
          socket.send(JSON.stringify({ type: "tool_response", payload }));
        }
      });
    });
    const client = new WsTestClient(server.url, { authToken: FIXTURE_TOKEN });
    const clear = vi.spyOn(globalThis, "clearTimeout");
    try {
      await client.connect();
      const first = client.sendToolRequest("COMMS.GROUND_POWER_ON");
      // biome-ignore lint/complexity/useLiteralKeys: Inspect private cleanup without exposing a test-only API.
      const pending = client["pendingRequests"];
      const [request] = pending.values();
      const second = client.sendToolRequest("COMMS.GROUND_POWER_ON");

      const [, response] = await Promise.all([
        expect(first).rejects.toThrow(diagnostic),
        second,
      ]);
      expect(response).toEqual({ ...queued, trace_id: traces[1] });
      expect(pending.has(traces[0])).toBe(false);
      expect(clear).toHaveBeenCalledWith(request.timeout);
    } finally {
      clear.mockRestore();
      client.disconnect();
      await server.close();
    }
  }, 5_000);
});

describe("WsTestClient authentication handshake", () => {
  test.each([
    "queued",
    "COMMAND_QUEUE_FULL",
    "COMMAND_QUEUE_CLOSED",
  ] as const)("preserves queue admission through the response wire: %s", async (admission) => {
    const queued = admission === "queued";
    const server = await startLoopbackServer((socket) => {
      sendCoreHandshake(socket);
      socket.on("message", (data) => {
        const message = JSON.parse(data.toString());
        if (message.type !== "tool_request") return;
        socket.send(
          JSON.stringify({
            type: "tool_response",
            payload: {
              version: CONTRACT_VERSION,
              executed: queued,
              outcome: queued ? "queued" : "blocked",
              blocked_reason: queued ? null : admission,
              trace_id: message.payload.trace_id,
            },
          }),
        );
      });
    });
    const client = new WsTestClient(server.url, { authToken: FIXTURE_TOKEN });
    try {
      await client.connect();
      const response = await client.sendToolRequest(
        "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY",
      );
      expect(response).toMatchObject({
        executed: queued,
        outcome: queued ? "queued" : "blocked",
        blocked_reason: queued ? null : admission,
      });
      expect(response.trace_id).toBeTruthy();
    } finally {
      client.disconnect();
      await server.close();
    }
  });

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

describe("Mode 1: IPC Chain Verification", () => {
  let core: CoreFixture;
  let client: WsTestClient;

  beforeAll(async () => {
    core = await startCoreFixture();
    client = new WsTestClient(core.url, { authToken: core.token });
    await client.connect();
  }, 180_000);

  afterAll(async () => {
    client?.disconnect();
    await core?.close();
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

  test("IPC chain: Core rejects an invalid configured token", async () => {
    const rejectedClient = new WsTestClient(core.url, {
      authToken: `${core.token}-invalid`,
    });

    try {
      await rejectedClient.connect();
      await expect(
        rejectedClient.sendToolRequest("COMMS.GROUND_POWER_ON", {}, 1_000),
      ).rejects.toThrow(/Connection closed|WebSocket not connected/);
    } finally {
      rejectedClient.disconnect();
    }
  });
});
