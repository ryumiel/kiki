import http from "node:http";
import { afterEach, expect, it, vi } from "vitest";
import type {
  ContextSnapshot,
  QueryRequest,
  QueryResult,
} from "../contracts/generated-types";
import {
  ContextQueryClient,
  queryFailure,
  ReadOnlyTurn,
} from "./context-query";

function snapshot(): ContextSnapshot {
  const binding = {
    core_instance_id: "core",
    mission_id: "mission",
    generation: 1,
    player_revision: 1,
  };
  return {
    version: 1,
    context_protocol: 1,
    binding,
    lifecycle: {
      ...binding,
      status: "active",
      reason: "confirmed",
      producer_epoch: "epoch",
      reference_revision: 1,
    },
    observation_id: "core:1",
    aircraft: { id: "F-14B", profile_revision: "profile" },
    sources: [],
    reference_revision: 1,
  };
}
const cockpit = {
  kind: "cockpit",
  aircraft_id: "F-14B",
  profile_revision: "profile",
  select: { systems: ["electrical"] },
};
function result(request: QueryRequest): QueryResult {
  return {
    ...queryFailure(request.binding, request.call_id, null),
    observation_id: "core:2",
    status: "unavailable",
    limitations: ["Cockpit indications unavailable."],
  };
}
afterEach(() => vi.useRealTimers());

it.each([
  "reference",
  "source",
])("qualifies %s loss before first caching and never requalifies a duplicate", async () => {
  let complete!: (result: QueryResult) => void;
  let current = true;
  const turn = new ReadOnlyTurn(snapshot(), {
    query: () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  });
  const qualify = vi.fn(
    (value: QueryResult): QueryResult =>
      current
        ? value
        : {
            ...value,
            status: "unavailable",
            error: null,
            data: null,
            limitations: ["Reference no longer current."],
          },
  );
  const pending = turn.query(
    "mission",
    { kind: "mission", section: "summary", cursor: null },
    () => true,
    "original-args",
    qualify,
  );
  await Promise.resolve();
  current = false;
  complete({
    ...result({
      version: 1,
      call_id: "mission",
      binding: snapshot().binding,
      query: { kind: "mission", section: "summary", cursor: null },
    }),
    status: "ok",
  });
  const qualified = await pending;
  expect(qualified?.status).toBe("unavailable");
  expect(qualify).toHaveBeenCalledOnce();
  current = true;
  expect(
    await turn.query(
      "mission",
      { kind: "mission", section: "summary", cursor: null },
      () => true,
      "original-args",
      qualify,
    ),
  ).toBe(qualified);
  expect(qualify).toHaveBeenCalledOnce();
});

it("qualification cannot replace transport/binding/timeout errors or revive canceled work", async () => {
  const qualify = vi.fn((value: QueryResult) => value);
  const turn = new ReadOnlyTurn(snapshot(), {
    query: async (request) =>
      queryFailure(request.binding, request.call_id, "cursor_expired"),
  });
  expect(
    (await turn.query("error", cockpit, () => true, cockpit, qualify))?.error,
  ).toBe("cursor_expired");
  expect(qualify).not.toHaveBeenCalled();
  const offline = new ReadOnlyTurn(snapshot(), {
    query: async () => {
      throw new Error("offline");
    },
  });
  expect(
    (await offline.query("offline", cockpit, () => true, cockpit, qualify))
      ?.status,
  ).toBe("unavailable");
  expect(qualify).not.toHaveBeenCalled();
  let authorized = true;
  const cancel = new ReadOnlyTurn(snapshot(), {
    query: async (request) => result(request),
  });
  const revoked = vi.fn((value: QueryResult) => {
    authorized = false;
    return value;
  });
  expect(
    await cancel.query("revoked", cockpit, () => authorized, cockpit, revoked),
  ).toBeNull();
});

it("shares three attempts across domains, counts invalid calls and retains unavailable duplicates", async () => {
  const query = vi.fn(async (request: QueryRequest) => result(request));
  const turn = new ReadOnlyTurn(snapshot(), { query });
  const a = await turn.query("a", cockpit, () => true);
  expect(await turn.query("a", cockpit, () => true)).toBe(a);
  expect(
    (
      await turn.query(
        "a",
        { ...cockpit, select: { systems: ["radar"] } },
        () => true,
      )
    )?.error,
  ).toBe("invalid_request");
  expect((await turn.query("b", null, () => true))?.error).toBe(
    "invalid_request",
  );
  await turn.query(
    "c",
    { kind: "mission", section: "summary", cursor: null },
    () => true,
  );
  expect((await turn.query("d", cockpit, () => true))?.error).toBe(
    "budget_exceeded",
  );
  expect(query).toHaveBeenCalledTimes(2);
});

it("duplicates in flight accept the original observation exactly once", async () => {
  let complete!: (result: QueryResult) => void;
  const query = vi.fn(
    () =>
      new Promise<QueryResult>((resolve) => {
        complete = resolve;
      }),
  );
  const turn = new ReadOnlyTurn(snapshot(), { query });
  const a = turn.query("a", cockpit, () => true);
  const b = turn.query("a", cockpit, () => true);
  await Promise.resolve();
  complete(
    result({
      version: 1,
      binding: snapshot().binding,
      call_id: "a",
      query: cockpit as QueryRequest["query"],
    }),
  );
  expect(await a).toBe(await b);
  expect(query).toHaveBeenCalledOnce();
});

it("completes deadline once and discards late results", async () => {
  vi.useFakeTimers();
  let complete!: (result: QueryResult) => void;
  const query = vi.fn(
    () =>
      new Promise<QueryResult>((resolve) => {
        complete = resolve;
      }),
  );
  const turn = new ReadOnlyTurn(snapshot(), { query });
  const pending = turn.query("a", cockpit, () => true);
  await vi.advanceTimersByTimeAsync(5000);
  const timed = await pending;
  expect(timed?.error).toBe("timeout");
  complete(
    result({
      version: 1,
      binding: snapshot().binding,
      call_id: "a",
      query: cockpit as QueryRequest["query"],
    }),
  );
  expect(await turn.query("a", cockpit, () => true)).toBe(timed);
});

it("cancellation settles immediately and obsolete completions cannot continue", async () => {
  const turn = new ReadOnlyTurn(snapshot(), {
    query: () => new Promise(() => {}),
  });
  const pending = turn.query("a", cockpit, () => true);
  turn.cancel();
  expect(await pending).toBeNull();
  expect(await turn.query("b", cockpit, () => true)).toBeNull();
});

it("real authenticated HTTP path measures local IPC and rejects oversized results", async () => {
  let oversize = false;
  const server = http.createServer((req, res) => {
    expect(req.url).toBe("/v1/context/query");
    expect(req.headers.authorization).toBe("Bearer test-only");
    let text = "";
    req.on("data", (chunk) => {
      text += chunk;
    });
    req.on("end", () => {
      res.setHeader("Content-Type", "application/json");
      const request: QueryRequest = JSON.parse(text);
      const response = result(request);
      if (
        request.query.kind === "cockpit" &&
        "controls" in request.query.select
      ) {
        response.status = "partial";
        response.data = {
          kind: "cockpit",
          aircraft_id: request.query.aircraft_id,
          profile_revision: request.query.profile_revision,
          candidates: [],
          readings: request.query.select.controls.slice(0, 12).map((key) => ({
            ...key,
            label: key.id,
            unit: null,
            value: null,
            quality: "unobserved",
          })),
        };
        response.omitted_count = request.query.select.controls.length - 12;
      }
      res.end(oversize ? "x".repeat(8193) : JSON.stringify(response));
    });
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const addr = server.address() as { port: number };
    const client = new ContextQueryClient(
      `http://127.0.0.1:${addr.port}`,
      "test-only",
    );
    const request: QueryRequest = {
      version: 1,
      call_id: "ipc",
      binding: snapshot().binding,
      query: cockpit as QueryRequest["query"],
    };
    const times = [];
    for (let i = 0; i < 20; i++) {
      const start = performance.now();
      expect(
        (await client.query(request, new AbortController().signal))
          .observation_id,
      ).toBe("core:2");
      times.push(performance.now() - start);
    }
    times.sort((a, b) => a - b);
    console.info(
      `loopback context-query fixture: 20 sequential calls; median=${times[10].toFixed(3)}ms p95=${times[18].toFixed(3)}ms; no provider round trip`,
    );
    for (let count = 13; count <= 16; count++) {
      const response = await client.query(
        {
          ...request,
          query: {
            ...cockpit,
            kind: "cockpit",
            select: {
              controls: Array.from({ length: count }, (_, i) => ({
                id: `LAMP_${i}`,
                output_index: 0,
              })),
            },
          },
        },
        new AbortController().signal,
      );
      expect(response.status).toBe("partial");
      expect(response.omitted_count).toBe(count - 12);
      expect(
        response.data?.kind === "cockpit" && response.data.readings.length,
      ).toBe(12);
    }
    oversize = true;
    await expect(
      client.query(request, new AbortController().signal),
    ).rejects.toThrow();
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
