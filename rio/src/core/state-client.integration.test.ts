import fs from "node:fs";
import http from "node:http";
import type { AddressInfo } from "node:net";
import path from "node:path";
import { afterEach, beforeAll, beforeEach, describe, expect, it } from "vitest";
import {
  buildStateContextPrompt,
  CoreStateClient,
  normalizeUnifiedState,
  type UnifiedState,
} from "./state-client";

// eslint-disable-next-line @typescript-eslint/no-require-imports
const {
  prepareUnifiedStateFixture,
} = require("../../scripts/prepare-unified-state-fixture.cjs");

const fixturePath = path.resolve(
  __dirname,
  "../../../contracts/fixtures/unified-state-full.json",
);

describe("cross-language: Rust → TS unified-state fixture", () => {
  let state: UnifiedState;

  // Local preparation may compile Rust from a cold Cargo cache.
  beforeAll(() => {
    prepareUnifiedStateFixture();
    const raw = JSON.parse(fs.readFileSync(fixturePath, "utf-8"));
    state = normalizeUnifiedState(raw);
  }, 300_000);

  it("deserializes through normalizeUnifiedState without throwing", () => {
    expect(state).toBeDefined();
  });

  it("has expected top-level structure", () => {
    expect(typeof state.version).toBe("string");
    expect(state.revision).toBeGreaterThan(0);
    expect(state.status).toBeDefined();
    expect(state.snapshot).toBeDefined();
  });

  it("withdraws the serialized fixture's disconnected source facts", () => {
    const prompt = buildStateContextPrompt(state);
    expect(prompt).toContain("Withdraw all earlier facts");
    expect(prompt).not.toContain("Enroute");
    expect(prompt).not.toContain("15000");
    expect(prompt).not.toContain("Sniper 1-1");
  });

  it("formats serialized values only with healthy sources and active lifecycle authority", () => {
    const healthy = structuredClone(state);
    for (const source of Object.values(healthy.status)) {
      source.connected = true;
      source.stale = false;
    }
    expect(buildStateContextPrompt(healthy)).not.toContain("15000");
    if (!healthy.context) throw new Error("Rust fixture must publish context");
    healthy.context.binding = {
      ...healthy.context.binding,
      generation: 1,
      mission_id: "fixture-mission",
      player_revision: 1,
    };
    healthy.context.lifecycle = {
      ...healthy.context.lifecycle,
      ...healthy.context.binding,
      status: "active",
      producer_epoch: "fixture-epoch",
      reason: "confirmed",
    };
    const prompt = buildStateContextPrompt(healthy);
    expect(prompt).not.toBe("");
    expect(prompt).toContain("Enroute");
    expect(prompt).toContain("15000");
    expect(prompt).toContain("F-14B");
    expect(prompt).toContain("Sniper 1-1");
    expect(prompt).toContain("251");
  });
});

// Real-server end-to-end reconnect coverage for issue #100.
//
// This test spins up a real http.Server and a real CoreStateClient (no mocks)
// to verify the reconnect mechanism works against a live HTTP stack. It does
// NOT specifically exercise the res.on('close') fall-through branch (close
// without preceding end/error) — that branch is a defensive safety net for
// an OS/kernel-level edge case that cannot be deterministically reproduced
// from user-space Node. When the server destroys the socket, Node emits
// res.on('error') first, which sets connected=false, so the subsequent
// close handler short-circuits via the !this.connected guard. The
// fall-through branch is covered deterministically by the unit tests in
// state-client.test.ts under describe("socket close half-close detection").
//
// What this test DOES prove, replacing the manual smoke test from PR #102:
//   1. res.on('close') registration succeeds on real http.IncomingMessage
//      objects without errors or handler ordering issues
//   2. Node's documented event sequence (error → close) is compatible with
//      our guard ordering end-to-end
//   3. The scheduleStreamRetry backoff timer + fresh startStream() loop works against
//      a real HTTP server
//   4. No handler races or leaked listeners when the server drops mid-stream
describe("CoreStateClient real-server reconnect", () => {
  let server: http.Server;
  let port = 0;
  let client: CoreStateClient | null = null;
  let requestCount = 0;

  const telemetryFrame =
    'id: 1\nevent: telemetry\ndata: {"type":"telemetry","schema_version":"1.0.0",' +
    '"seq":1,"snapshot_seq":null,"observed_at":null,' +
    '"source_epoch":{"dcs_bios":1,"vaicom":0,"dcs_lua":0},' +
    '"payload":{"bios":{},"lua":{},"derived":{"power_state":"unknown",' +
    '"phase":"Startup","phase_confidence":0}}}\n\n';

  beforeEach(async () => {
    requestCount = 0;
    client = null;
    server = http.createServer((req, res) => {
      if (req.url?.startsWith("/v1/state")) {
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(JSON.stringify(CoreStateClient.defaultState()));
        return;
      }
      requestCount++;
      if (!req.url?.startsWith("/v1/stream")) {
        res.writeHead(404);
        res.end();
        return;
      }
      res.writeHead(200, {
        "Content-Type": "text/event-stream",
        "Cache-Control": "no-cache",
      });
      res.write(telemetryFrame, () => {
        // After the frame is flushed to the socket, the first request drops
        // mid-stream so the client has to reconnect. Subsequent requests stay
        // open so the test can observe the successful reconnect handshake.
        if (requestCount === 1) {
          setTimeout(() => req.socket.destroy(), 100);
        }
      });
    });
    await new Promise<void>((resolve) => {
      server.listen(0, "127.0.0.1", () => {
        port = (server.address() as AddressInfo).port;
        resolve();
      });
    });
  });

  afterEach(async () => {
    if (client) {
      client.disconnect();
      client = null;
    }
    server.closeAllConnections?.();
    await new Promise<void>((resolve) => {
      server.close(() => resolve());
    });
  });

  it("auto-reconnects after server drops the connection mid-stream", async () => {
    client = new CoreStateClient(`http://127.0.0.1:${port}`);
    const connectionEvents: boolean[] = [];
    client.onConnectionChanged((c) => connectionEvents.push(c));
    client.connect();

    // Expected sequence: initial connect (true) → server drop → disconnect
    // (false) → ~3s RECONNECT_BASE_MS backoff → reconnect (true). Budget
    // ~10s total; poll at 50ms to catch the transitions as they happen.
    const deadline = Date.now() + 10_000;
    while (Date.now() < deadline) {
      if (
        requestCount >= 2 &&
        connectionEvents.includes(true) &&
        connectionEvents.includes(false)
      ) {
        break;
      }
      await new Promise((r) => setTimeout(r, 50));
    }

    // Second server request proves the reconnect actually fired and
    // produced a valid HTTP handshake (not just an internal timer tick).
    expect(requestCount).toBeGreaterThanOrEqual(2);
    // First connection callback must be (true) — proves the initial
    // handshake completed before the drop.
    expect(connectionEvents[0]).toBe(true);
    // A (false) transition proves the client detected the drop via one
    // of the end/error/close handlers (we don't care which — all three
    // short-circuit into the same scheduleStreamRetry path).
    expect(connectionEvents).toContain(false);
  }, 15_000);
});

describe("authoritative snapshot barrier", () => {
  it("blocks readiness during resync and rejects an old connection's delayed snapshot", async () => {
    let snapshots = 0;
    let oldResponse: http.ServerResponse | null = null;
    const server = http.createServer((req, res) => {
      if (req.url?.startsWith("/v1/stream")) {
        res.writeHead(200, { "Content-Type": "text/event-stream" });
        res.write(": connected\n\n");
      } else if (req.url === "/v1/state") {
        snapshots++;
        if (snapshots === 1) oldResponse = res;
        else {
          res.writeHead(200);
          res.end(
            JSON.stringify({
              ...CoreStateClient.defaultState(),
              revision: snapshots,
            }),
          );
        }
      } else {
        res.writeHead(404);
        res.end();
      }
    });
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    const client = new CoreStateClient(
      `http://127.0.0.1:${(server.address() as AddressInfo).port}`,
      { token: "fixture-token" },
    );
    const until = async (predicate: () => boolean) => {
      const deadline = Date.now() + 2000;
      while (!predicate() && Date.now() < deadline)
        await new Promise((resolve) => setTimeout(resolve, 5));
      expect(predicate()).toBe(true);
    };
    try {
      client.connect();
      await until(() => snapshots === 1);
      expect(client.isSynchronized()).toBe(false);
      client.disconnect();
      client.connect();
      await until(() => client.isSynchronized());
      expect(client.getState().revision).toBe(2);
      // The old HTTP response was deliberately retained by the server.
      const previous = oldResponse as http.ServerResponse | null;
      previous?.end(
        JSON.stringify({ ...CoreStateClient.defaultState(), revision: 999 }),
      );
      await new Promise((resolve) => setTimeout(resolve, 20));
      expect(client.getState().revision).toBe(2);
      client.disconnect();
      expect(client.isSynchronized()).toBe(false);
    } finally {
      client.disconnect();
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });
});
