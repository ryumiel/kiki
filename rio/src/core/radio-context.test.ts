import http from "node:http";
import Ajv2020 from "ajv/dist/2020";
import { afterEach, expect, it, vi } from "vitest";
import type {
  ContextSnapshot,
  QueryResult,
  RadioRecord,
  RadioSyncRequest,
  RadioSyncResponse,
} from "../contracts/generated-types";
import { ContextQueryClient } from "./context-query";
import {
  qualifyRadioResult,
  RADIO_CONTEXT_MAX_BYTES,
  RadioContext,
} from "./radio-context";

const { loadSchema } = require("../../../scripts/contracts/load-schema.js");
const schema = loadSchema("context.schema.json");
const ajv = new Ajv2020({ allErrors: true });
ajv.addFormat(
  "kiki-context-identifier",
  (text: string) => text.length > 0 && Buffer.byteLength(text, "utf8") <= 128,
);
ajv.addSchema(loadSchema("cockpit-catalog.schema.json"));
const validateQueryResult = ajv.compile({
  $schema: schema.$schema,
  $defs: schema.$defs,
  $ref: "#/$defs/queryResult",
});

function expectCanonicalResult(result: QueryResult): void {
  expect(
    validateQueryResult(result),
    JSON.stringify(validateQueryResult.errors),
  ).toBe(true);
  expect(Buffer.byteLength(JSON.stringify(result), "utf8")).toBeLessThanOrEqual(
    8192,
  );
}

function radioSnapshot(
  player = 1,
  generation = 1,
  core = "core",
): ContextSnapshot {
  const binding = {
    core_instance_id: core,
    mission_id: "mission",
    generation,
    player_revision: player,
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
    observation_id: `${core}:1`,
    aircraft: null,
    reference_revision: 1,
    sources: [{ source_id: "vaicom_events", connected: true, stale: false }],
  };
}
function radioRecord(
  sequence: number,
  overrides: Partial<RadioRecord> = {},
): RadioRecord {
  return {
    record_id: `core:${sequence}`,
    capture_sequence: sequence,
    captured_mono_ms: 10_000,
    mission_id: "mission",
    association: "confirmed",
    sender: { communicator_id: "vaicom:10", label: "Tower" },
    receiver: { communicator_id: "vaicom:20", label: "Pilot" },
    addressed_to: "pilot",
    player_revision: 1,
    upstream_event_id: "same-upstream",
    text: `Captured ${sequence}`,
    original_text_bytes: 10,
    text_state: "captured_final",
    audio_state: "not_observed",
    provenance: "dcs_radio_text",
    ...overrides,
  };
}
function radioPage(
  records: RadioRecord[] = [],
  high = records.at(-1)?.capture_sequence ?? 0,
  next: string | null = null,
): RadioSyncResponse {
  return {
    version: 1,
    binding: radioSnapshot().binding,
    status: "ok",
    error: null,
    data: {
      kind: "radio",
      records,
      core_instance_id: "core",
      high_watermark: high,
      oldest_retained_sequence: records[0]?.capture_sequence ?? null,
      evaluated_mono_ms: 10_000,
      coverage: [],
    },
    next_cursor: next,
  };
}
const contexts: RadioContext[] = [];
function fixture(
  sync = vi.fn(async (_request: RadioSyncRequest, _signal: AbortSignal) =>
    radioPage(),
  ),
) {
  vi.useFakeTimers();
  const context = new RadioContext({ sync }, () => Date.now());
  contexts.push(context);
  context.setConnected(true);
  context.update(radioSnapshot());
  return { context, sync };
}
function live(
  context: RadioContext,
  record: RadioRecord,
  sequence = record.capture_sequence,
) {
  context.receive({
    version: 1,
    core_instance_id: "core",
    event_sequence: sequence,
    event: { kind: "radio", record },
  });
}
function selected(context: RadioContext): Array<Partial<RadioRecord>> {
  return context
    .prompt()
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line));
}
afterEach(() => {
  for (const context of contexts.splice(0)) context.setConnected(false);
  vi.useRealTimers();
});

it("selects qualified pilot then flight by recency, displays capture order and never guesses audience/seat/counterpart", async () => {
  const records = [
    radioRecord(1),
    radioRecord(2),
    radioRecord(3),
    radioRecord(4, { addressed_to: "flight", player_revision: null }),
    radioRecord(5, { addressed_to: "unknown" }),
    radioRecord(6, { addressed_to: "other" }),
    radioRecord(7, { player_revision: 2 }),
  ];
  const { context } = fixture(vi.fn(async () => radioPage(records)));
  await vi.advanceTimersByTimeAsync(0);
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([1, 2, 3]);
  expect(context.prompt()).toContain("omitted relevant eligible captures: 1");
  expect(Buffer.byteLength(context.prompt())).toBeLessThanOrEqual(
    RADIO_CONTEXT_MAX_BYTES,
  );
  context.update(radioSnapshot(2));
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([4, 7]);
  expect(context.prompt()).toContain("No match does not mean no transmission");
  console.info(
    `radio compact fixture: ${Buffer.byteLength(context.prompt())} bytes; cap=${RADIO_CONTEXT_MAX_BYTES}`,
  );
});

it("uses request-start monotonic age, never replay receipt or cross-host wall time", async () => {
  let complete!: (value: RadioSyncResponse) => void;
  const { context } = fixture(
    vi.fn(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    ),
  );
  await vi.advanceTimersByTimeAsync(0);
  await vi.advanceTimersByTimeAsync(2000);
  const page = radioPage([radioRecord(1, { captured_mono_ms: 0 })]);
  page.data!.evaluated_mono_ms = 119_000;
  complete(page);
  await vi.advanceTimersByTimeAsync(0);
  expect(selected(context)).toEqual([]); // 119s + 2s, not 119s at receipt
});

it("coalesces live captures within 250ms without making unanchored records eligible or spending a model query", async () => {
  const sync = vi.fn(async () => radioPage());
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(0);
  live(context, radioRecord(1));
  live(context, radioRecord(2));
  expect(selected(context)).toEqual([]);
  expect(context.prompt()).toContain("Newer traffic may be omitted");
  await vi.advanceTimersByTimeAsync(249);
  expect(sync).toHaveBeenCalledOnce();
  sync.mockResolvedValue(radioPage([radioRecord(1), radioRecord(2)]));
  await vi.advanceTimersByTimeAsync(1);
  expect(sync).toHaveBeenCalledTimes(2);
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([1, 2]);
  live(context, radioRecord(2)); // record ID overlap, not upstream ID dedup
  await vi.advanceTimersByTimeAsync(250);
  expect(sync).toHaveBeenCalledTimes(2);
});

it("drains pinned ascending pages, deduplicates live overlap and follows up events above H with the original resume selector", async () => {
  let complete!: (value: RadioSyncResponse) => void;
  const sync = vi.fn(async (_request: RadioSyncRequest, _signal: AbortSignal) =>
    radioPage([radioRecord(1)]),
  );
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(0);
  sync
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    )
    .mockResolvedValueOnce(radioPage([radioRecord(3)], 3));
  live(context, radioRecord(2), 1);
  await vi.advanceTimersByTimeAsync(250);
  live(context, radioRecord(3), 2);
  live(context, radioRecord(4), 3);
  complete(radioPage([radioRecord(2)], 3, "next-page"));
  await vi.advanceTimersByTimeAsync(0);
  expect(sync.mock.calls[2][0]).toMatchObject({
    cursor: "next-page",
    resume: { core_instance_id: "core", capture_sequence: 1 },
  });
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([1, 2, 3]);
  expect(context.prompt()).toContain("Newer traffic may be omitted");
  sync.mockResolvedValueOnce(radioPage([radioRecord(4)], 4));
  await vi.advanceTimersByTimeAsync(250);
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([2, 3, 4]);
});

it("tracks interleaved snapshot/radio sequence and restarts with an explicit gap only on a real gap", async () => {
  const { context, sync } = fixture();
  await vi.advanceTimersByTimeAsync(0);
  context.receive({
    version: 1,
    core_instance_id: "core",
    event_sequence: 10,
    event: { kind: "snapshot", snapshot: radioSnapshot() },
  });
  live(context, radioRecord(1), 11);
  context.receive({
    version: 1,
    core_instance_id: "core",
    event_sequence: 12,
    event: { kind: "snapshot", snapshot: radioSnapshot(2) },
  });
  sync.mockResolvedValueOnce(radioPage([radioRecord(1)]));
  await vi.advanceTimersByTimeAsync(250);
  expect(sync.mock.calls[1][0].resume?.capture_sequence).toBe(0);
  live(context, radioRecord(2), 14);
  await vi.advanceTimersByTimeAsync(250);
  expect(sync.mock.calls[2][0].resume).toBeNull();
  expect(context.prompt()).toContain("replay_gap");
});

it("syncs unknown-association live captures for coverage without assigning them to the mission", async () => {
  const { context, sync } = fixture();
  await vi.advanceTimersByTimeAsync(0);
  live(
    context,
    radioRecord(1, {
      association: "unknown",
      mission_id: null,
      addressed_to: "unknown",
      player_revision: null,
    }),
  );
  const response = radioPage([], 1);
  response.data!.coverage = ["capture_incomplete"];
  sync.mockResolvedValueOnce(response);
  await vi.advanceTimersByTimeAsync(250);
  expect(sync).toHaveBeenCalledTimes(2);
  expect(context.prompt()).toContain("capture_incomplete");
  expect(selected(context)).toEqual([]);
});

it("bounds a stalled sync to five seconds and recovers without awaiting an ignored abort", async () => {
  const sync = vi.fn(
    (_request: RadioSyncRequest, _signal: AbortSignal) =>
      new Promise<RadioSyncResponse>(() => {}),
  );
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(5000);
  expect(sync.mock.calls[0][1].aborted).toBe(true);
  expect(context.prompt()).toContain("replay_gap");
  await vi.advanceTimersByTimeAsync(999);
  expect(sync).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(1);
  expect(sync).toHaveBeenCalledTimes(2);
});

it.each([
  "cursor_expired",
  "offline",
])("retries %s no faster than once per second, retaining explicit newer/gap qualifications", async (error) => {
  const sync = vi.fn(async () => {
    if (error === "offline") throw new Error("offline");
    return {
      ...radioPage(),
      status: "error" as const,
      error: "cursor_expired" as const,
      data: null,
    };
  });
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(999);
  expect(sync).toHaveBeenCalledOnce();
  expect(context.prompt()).toContain("Newer traffic may be omitted");
  await vi.advanceTimersByTimeAsync(1);
  expect(sync).toHaveBeenCalledTimes(2);
  context.setConnected(false);
  await vi.advanceTimersByTimeAsync(3000);
  expect(sync).toHaveBeenCalledTimes(2);
});

it("retires mission/connection work even if a transport ignores cancellation, preserves seat-only replay and discards Core anchors", async () => {
  let complete!: (value: RadioSyncResponse) => void;
  const sync = vi.fn(
    (_request: RadioSyncRequest, _signal: AbortSignal) =>
      new Promise<RadioSyncResponse>((resolve) => {
        complete = resolve;
      }),
  );
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(0);
  context.update(radioSnapshot(2));
  complete(
    radioPage([
      radioRecord(1, { addressed_to: "flight", player_revision: null }),
    ]),
  );
  await vi.advanceTimersByTimeAsync(0);
  expect(selected(context)).toHaveLength(1);
  context.update(radioSnapshot(2, 2));
  expect(selected(context)).toHaveLength(0);
  await vi.advanceTimersByTimeAsync(0);
  const stale = complete;
  context.setConnected(false);
  stale({
    ...radioPage([radioRecord(2)]),
    binding: radioSnapshot(2, 2).binding,
  });
  await vi.advanceTimersByTimeAsync(0);
  expect(selected(context)).toHaveLength(0);
  context.update(radioSnapshot(1, 1, "replacement"));
  expect(context.prompt()).toContain("core_restarted");
  context.setConnected(true);
  await vi.advanceTimersByTimeAsync(0);
  expect(sync.mock.calls.at(-1)?.[0].resume).toBeNull();
});

it.each([
  "mission",
  "core",
])("withdraws HTTP-first %s replacement before SSE and waits for an authoritative binding", async (change) => {
  const sync = vi.fn(async (_request: RadioSyncRequest, _signal: AbortSignal) =>
    radioPage([radioRecord(1)]),
  );
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(0);
  expect(selected(context)).toHaveLength(1);
  const next = radioSnapshot(
    1,
    change === "mission" ? 2 : 1,
    change === "core" ? "new-core" : "core",
  );
  sync.mockResolvedValueOnce({
    ...radioPage(),
    binding: next.binding,
    status: "error",
    error: "binding_changed",
    data: null,
  });
  live(context, radioRecord(2));
  await vi.advanceTimersByTimeAsync(250);
  expect(selected(context)).toEqual([]);
  expect(context.prompt()).toContain(
    "waiting for synchronized mission binding",
  );
  context.update(radioSnapshot()); // cached old telemetry cannot lift the barrier
  await vi.advanceTimersByTimeAsync(2000);
  expect(sync).toHaveBeenCalledTimes(2);
  const recovered = radioPage();
  recovered.binding = next.binding;
  recovered.data!.core_instance_id = next.binding.core_instance_id;
  sync.mockResolvedValueOnce(recovered);
  context.update(next);
  await vi.advanceTimersByTimeAsync(0);
  expect(sync.mock.calls[2][0]).toMatchObject({
    binding: next.binding,
    resume: null,
  });
  expect(selected(context)).toEqual([]);
});

it("withdraws HTTP-first old-seat pilot relevance while retaining flight/history, without adopting the response player", async () => {
  const sync = vi.fn(async (_request: RadioSyncRequest, _signal: AbortSignal) =>
    radioPage([
      radioRecord(1),
      radioRecord(2, { addressed_to: "flight", player_revision: null }),
    ]),
  );
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(0);
  const next = radioPage([radioRecord(3, { player_revision: 2 })]);
  next.binding = radioSnapshot(2).binding;
  sync.mockResolvedValueOnce(next);
  live(context, radioRecord(3, { player_revision: 2 }));
  await vi.advanceTimersByTimeAsync(250);
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([2]);
  expect(context.prompt()).toContain("Pilot addressing unavailable");
  expect(sync.mock.calls[1][0].binding.player_revision).toBe(1);
  context.update(radioSnapshot());
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([2]);
  context.update(radioSnapshot(2));
  expect(selected(context).map((r) => r.capture_sequence)).toEqual([2, 3]);
  expect(
    (context as unknown as { records: Map<string, unknown> }).records.has(
      "core:1",
    ),
  ).toBe(true);
});

it.each([
  "count",
  "bytes",
])("bounds pending live %s and aborts overflow handoff before cold recovery", async (bound) => {
  const sync = vi.fn(
    (_request: RadioSyncRequest, _signal: AbortSignal) =>
      new Promise<RadioSyncResponse>(() => {}),
  );
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(0);
  for (let i = 1; i <= (bound === "count" ? 101 : 80); i++) {
    live(
      context,
      radioRecord(i, { text: bound === "bytes" ? "x".repeat(3400) : "radio" }),
    );
  }
  expect(sync.mock.calls[0][1].aborted).toBe(true);
  expect(context.prompt()).toContain("replay_gap");
  await vi.advanceTimersByTimeAsync(250);
  expect(sync.mock.calls[1][0].resume).toBeNull();
});

it("bounds mirror retention, leaves oversized compact text whole and qualifies source loss", async () => {
  const records = Array.from({ length: 100 }, (_, i) =>
    radioRecord(i + 1, { text: "x".repeat(3400) }),
  );
  const sync = vi.fn(async (request: RadioSyncRequest) => {
    const index = request.cursor ? Number(request.cursor) : 0;
    return radioPage(
      records.slice(index, index + 1),
      100,
      index < 99 ? String(index + 1) : null,
    );
  });
  const { context } = fixture(sync);
  await vi.advanceTimersByTimeAsync(0);
  expect(sync).toHaveBeenCalledTimes(100);
  expect(selected(context)).toHaveLength(0);
  expect(context.prompt()).toContain("omitted relevant eligible captures");
  expect(Buffer.byteLength(context.prompt())).toBeLessThanOrEqual(
    RADIO_CONTEXT_MAX_BYTES,
  );
  const snapshot = radioSnapshot();
  snapshot.sources[0].connected = false;
  context.update(snapshot);
  expect(context.prompt()).toContain("last recorded only");
  // Exercise the bounded representation as well as its externally visible omissions.
  const mirror = (
    context as unknown as { records: Map<string, { record: RadioRecord }> }
  ).records;
  expect(mirror.size).toBeLessThanOrEqual(100);
  expect(
    [...mirror.values()].reduce(
      (n, e) => n + Buffer.byteLength(JSON.stringify(e.record)),
      0,
    ),
  ).toBeLessThanOrEqual(256 * 1024);
});

it("qualifies model history once while preserving filters/data/coverage, no-match meaning and whole-record byte caps", () => {
  const response: QueryResult = {
    version: 1,
    call_id: "history",
    binding: radioSnapshot().binding,
    observation_id: "core:1",
    status: "ok",
    error: null,
    data: radioPage([radioRecord(2), radioRecord(1)], 2).data,
    limitations: Array.from({ length: 8 }, (_, i) => `Core limitation ${i}`),
    omitted_count: 0,
    next_cursor: "pinned",
  };
  const original = structuredClone(response);
  const qualified = qualifyRadioResult(response, radioSnapshot());
  expectCanonicalResult(qualified);
  expect(qualified.data).toEqual(response.data);
  expect(qualified.status).toBe("ok");
  expect(qualified.limitations.slice(0, 4)).toEqual(
    response.limitations.slice(0, 4),
  );
  expect(qualified.limitations.join()).toContain(
    "No match does not mean no transmission",
  );
  expect(response).toEqual(original);
  expect(qualified.next_cursor).toBe("pinned");
  const empty = qualifyRadioResult(
    { ...response, status: "no_match", data: radioPage().data },
    radioSnapshot(),
  );
  expectCanonicalResult(empty);
  expect(empty.status).toBe("no_match");
  const unavailable = qualifyRadioResult(response);
  expectCanonicalResult(unavailable);
  expect(unavailable.status).toBe("partial");
  expect(
    unavailable.data?.kind === "radio" && unavailable.data.coverage,
  ).toContain("source_unavailable");
});

it.each([
  "é",
  '"',
  "\\",
])("keeps qualified omissions within canonical limits for %j text", (character) => {
  const text = character.repeat(1700);
  const records = [
    radioRecord(2, { text, original_text_bytes: Buffer.byteLength(text) }),
    radioRecord(1, { text, original_text_bytes: Buffer.byteLength(text) }),
  ];
  const response: QueryResult = {
    version: 1,
    call_id: "history",
    binding: radioSnapshot().binding,
    observation_id: "core:1",
    status: "ok",
    error: null,
    data: radioPage(records, 2).data,
    limitations: Array.from({ length: 8 }, () =>
      "Core limitation ".padEnd(128, "x"),
    ),
    omitted_count: 3,
    next_cursor: "pinned",
  };
  const original = structuredClone(response);
  const qualified = qualifyRadioResult(response, radioSnapshot());
  expectCanonicalResult(qualified);
  expect(qualified.status).toBe("partial");
  expect(qualified.limitations).toHaveLength(8);
  expect(qualified.limitations.at(-1)).toContain("Whole records omitted");
  expect(qualified.limitations.at(-1)).toContain("Later cursor pages may skip");
  expect(qualified.limitations.join()).toContain(
    "never current clearance/world state or heard audio/acknowledgement",
  );
  expect(qualified.limitations.join()).toContain(
    "does not prove opaque native origin",
  );
  expect(qualified.limitations.join()).toContain(
    "Earlier-seat/unknown audience is not current-pilot clearance",
  );
  expect(qualified.data?.kind === "radio" && qualified.data.records).toEqual(
    records.slice(0, 1),
  );
  expect(qualified.omitted_count).toBe(4);
  expect(qualified.next_cursor).toBe("pinned");
  expect(response).toEqual(original);
});

it("uses the same configured authenticated HTTP client for schema-validated capped replay and history", async () => {
  vi.useRealTimers();
  let invalid = false;
  let oversized = false;
  const server = http.createServer((request, response) => {
    expect(request.url).toBe("/v1/context/radio-sync");
    expect(request.headers.authorization).toBe("Bearer test-only");
    request.resume();
    request.on("end", () =>
      response.end(
        oversized
          ? "x".repeat(8193)
          : JSON.stringify(
              invalid
                ? { ...radioPage(), extra: true }
                : radioPage([radioRecord(1)]),
            ),
      ),
    );
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  try {
    const address = server.address() as { port: number };
    const client = new ContextQueryClient(
      `http://127.0.0.1:${address.port}`,
      "test-only",
    );
    const request: RadioSyncRequest = {
      version: 1,
      binding: radioSnapshot().binding,
      resume: null,
      cursor: null,
    };
    expect(
      (await client.sync(request, new AbortController().signal)).data?.records,
    ).toHaveLength(1);
    invalid = true;
    await expect(
      client.sync(request, new AbortController().signal),
    ).rejects.toThrow();
    oversized = true;
    await expect(
      client.sync(request, new AbortController().signal),
    ).rejects.toThrow();
  } finally {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
