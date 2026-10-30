import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ClientSnapshot } from "../../../desktop/src/contracts/ClientSnapshot";

const timing = vi.hoisted(() => ({ cancelled: false }));
vi.mock("node:timers/promises", () => ({
  setTimeout: (ms: number) =>
    timing.cancelled
      ? Promise.reject(new Error("offline qualification cancelled"))
      : new Promise((resolve) => setTimeout(resolve, ms)),
}));
beforeEach(() => {
  vi.useFakeTimers();
  vi.resetModules();
  timing.cancelled = false;
});
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

async function fixture() {
  const { waitForTrainingPlayback } = await import("../sim/native-client");
  const turn = {
    operationId: "training-op",
    utteranceId: 4,
    authorityEpoch: 1,
  };
  let operation: string | null = turn.operationId;
  let acknowledgment: typeof turn | null = null;
  let ended: string | null = null;
  const snapshot = {
    operation_active: true,
    operation_generation: 1,
    recovery: "",
  } as ClientSnapshot;
  const media = {
    capturing: false,
    output_active: true,
    played_samples: 0,
    output_samples: 960,
    output_done: true,
    live: { output_id: 7 as number | null, played: 0, completed: false },
  };
  const output = { turn: { ...turn }, outputId: 7, finalSamples: 960 };
  const commands: { op: string; frames?: number; at: number }[] = [];
  let onDrain = () => {
    media.output_active = false;
    media.live.played = 960;
    media.live.completed = true;
    acknowledgment = { ...turn };
  };
  const client = {
    send: (value: unknown) => {
      const command = value as { op: string; frames?: number };
      commands.push({ ...command, at: Date.now() });
      if (command.op === "drain") onDrain();
    },
    event: async (name: string) => ({
      event: name,
      snapshot: { ...snapshot },
      media: { ...media, live: { ...media.live } },
    }),
  };
  const proof = {
    turn,
    generation: 1,
    operation: () => operation,
    output: () => output,
    acknowledged: () => acknowledgment,
    ended: () => ended,
  };
  const run = () =>
    waitForTrainingPlayback(client, proof).then(
      () => ({ error: null }),
      (error: Error) => ({ error }),
    );
  return {
    run,
    turn,
    snapshot,
    media,
    output,
    commands,
    client,
    onDrain: (callback: () => void) => {
      onDrain = callback;
    },
    acknowledge: (value: typeof turn | null = { ...turn }) => {
      acknowledgment = value;
    },
    lose: (reason = "OUTPUT_TIMEOUT") => {
      operation = null;
      ended = reason;
      snapshot.operation_active = false;
      snapshot.recovery = reason;
      media.output_active = false;
    },
  };
}

it("waits for all final frames before the single drain, then waits for Rio acknowledgment", async () => {
  const f = await fixture();
  f.media.output_samples = 480;
  f.media.output_done = false;
  f.onDrain(() => {
    expect(f.media.output_samples).toBe(960);
    expect(f.media.output_done).toBe(true);
    f.media.output_active = false;
    f.media.live.played = 960;
    f.media.live.completed = true;
  });
  const work = f.run();
  await vi.advanceTimersByTimeAsync(200);
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(0);
  f.media.output_samples = 960;
  f.media.output_done = true;
  await vi.advanceTimersByTimeAsync(200);
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(1);
  let settled = false;
  void work.then(() => {
    settled = true;
  });
  await vi.advanceTimersByTimeAsync(100);
  expect(settled).toBe(false);
  f.acknowledge();
  await vi.advanceTimersByTimeAsync(10);
  expect((await work).error).toBeNull();
  expect(
    f.commands.filter((c) => c.op === "drain").map(({ frames }) => frames),
  ).toEqual([1920]);
});

it("rejects inactive output caused by operation loss before another command", async () => {
  const f = await fixture();
  f.lose();
  const work = f.run();
  await vi.advanceTimersByTimeAsync(100);
  const { error } = await work;
  expect(error?.message).toContain("OUTPUT_TIMEOUT");
  expect(f.commands).toHaveLength(0);
});

it.each([
  "output",
  "turn",
  "count",
  "generation",
])("never drains mismatched %s evidence", async (kind) => {
  const f = await fixture();
  if (kind === "output") f.media.live.output_id = 6;
  if (kind === "turn") f.output.turn.utteranceId--;
  if (kind === "count") f.media.output_samples = 480;
  if (kind === "generation") f.snapshot.operation_generation++;
  const work = f.run();
  await vi.advanceTimersByTimeAsync(7001);
  expect((await work).error).toBeInstanceOf(Error);
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(0);
});

it.each([
  "incomplete",
  "stale",
  "missing",
])("rejects %s completion within the original deadline", async (kind) => {
  const f = await fixture();
  f.onDrain(() => {
    f.media.output_active = false;
    f.media.live.completed = true;
    f.media.live.played = kind === "incomplete" ? 480 : 960;
    if (kind !== "missing")
      f.acknowledge({ ...f.turn, utteranceId: kind === "stale" ? 3 : 4 });
  });
  const start = Date.now();
  const work = f.run();
  await vi.advanceTimersByTimeAsync(7001);
  expect((await work).error).toBeInstanceOf(Error);
  expect(Date.now() - start).toBe(7001);
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(1);
});

it("captures bounded sanitized state before cleanup changes it", async () => {
  const f = await fixture();
  f.lose(`OUTPUT_TIMEOUT ${"x".repeat(8000)}`);
  const work = f.run();
  await vi.advanceTimersByTimeAsync(100);
  const { error } = await work;
  expect(error?.message.length).toBeLessThanOrEqual(4200);
  expect(error?.cause).toBeInstanceOf(Error);
  const frozen = error?.message;
  f.snapshot.recovery = "cleanup replaced state";
  expect(error?.message).toBe(frozen);
  const secret = await fixture();
  secret.lose("authorization=private-secret");
  const hidden = secret.run();
  await vi.advanceTimersByTimeAsync(100);
  expect((await hidden).error?.message).not.toContain("private-secret");
});

it("preserves cancellation failure and never retries a drain", async () => {
  const f = await fixture();
  f.media.output_done = false;
  timing.cancelled = true;
  const { error } = await f.run();
  expect(String(error?.cause)).toContain("cancelled");
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(0);
});

it("fails loss after drain with whitelisted state rather than accepting inactivity", async () => {
  const f = await fixture();
  Object.assign(f.media, { unexpected_payload: "must-not-be-logged" });
  f.onDrain(() => f.lose("OUTPUT_TIMEOUT"));
  const work = f.run();
  await vi.advanceTimersByTimeAsync(100);
  const { error } = await work;
  expect(error?.message).toContain("OUTPUT_TIMEOUT");
  expect(error?.message).not.toContain("must-not-be-logged");
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(1);
});

it("shares one seven-second budget between admission and acknowledgment", async () => {
  const f = await fixture();
  f.media.output_done = false;
  f.onDrain(() => {
    f.media.output_active = false;
    f.media.live.completed = true;
    f.media.live.played = 960;
  });
  const work = f.run();
  await vi.advanceTimersByTimeAsync(6900);
  f.media.output_done = true;
  await vi.advanceTimersByTimeAsync(101);
  expect((await work).error).toBeInstanceOf(Error);
  f.acknowledge();
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(1);
});

it("rejects a media observation delivered after the deadline", async () => {
  const f = await fixture();
  const event = f.client.event;
  f.client.event = async (name) => {
    await new Promise((resolve) => setTimeout(resolve, 7001));
    return event(name);
  };
  const work = f.run();
  await vi.advanceTimersByTimeAsync(7001);
  expect((await work).error).toBeInstanceOf(Error);
  expect(f.commands.filter((c) => c.op === "drain")).toHaveLength(0);
});
