import { afterEach, expect, it, vi } from "vitest";
import type { Intent } from "../contracts/index";
import { CONTRACT_VERSION } from "../contracts/index";
import type {
  DispatchAuthority,
  InternalToolResponse,
} from "../coordinator/coordinator";
import { encodeNativeClient } from "../transport/native-client";
import { DeterministicProvider } from "./deterministic";
import { ConversationSession } from "./session";
import type { ToolDispatcher } from "./tools";

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const session of sessions.splice(0)) await session.close();
  vi.useRealTimers();
});

function fixture(
  send: ToolDispatcher["sendToolRequest"] = vi.fn(async () => ({
    version: CONTRACT_VERSION,
    executed: true,
    trace_id: "core-trace",
  })),
) {
  const provider = new DeterministicProvider(true);
  const output = vi.fn(() => true);
  const session = new ConversationSession(
    { sendToolRequest: send },
    { nativeAudio: output },
  );
  sessions.push(session);
  return { provider, session, send, output };
}

async function start(
  session: ConversationSession,
  provider: DeterministicProvider,
): Promise<string> {
  const id = await session.startNative(provider, true);
  if (!id) throw new Error("fixture Start failed");
  return id;
}

it("joins a pending Start and End-null fences its late acknowledgement", async () => {
  const { provider, session } = fixture();
  let connected!: () => void;
  vi.spyOn(provider, "connect").mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        connected = resolve;
      }),
  );
  const first = session.startNative(provider, true);
  expect(session.startNative(provider, true)).toBe(first);
  await Promise.resolve();
  await session.endNative(null);
  connected();
  await expect(first).resolves.toBeNull();
  expect(session.nativeOperationId()).toBeNull();
});

it("quarantines native and legacy Starts when provider cleanup rejects", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  const disconnect = vi
    .spyOn(provider, "disconnect")
    .mockRejectedValue(new Error("cleanup failed"));
  expect(await session.endNative(op)).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
  expect(await session.startNative(provider, true)).toBeNull();
  await expect(session.replace(new DeterministicProvider())).rejects.toThrow(
    "SOURCE_CONFLICT",
  );
  expect(disconnect).toHaveBeenCalledTimes(1);
});

it("checks the final count and cumulative cap before provider append", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  expect(op).toMatch(/^[0-9a-f]{32}$/);
  expect(session.nativePress(op, 1)).toBe(true);
  const append = vi.spyOn(provider, "appendNativeInput");
  for (let i = 0; i < 1000; i++)
    expect(session.nativeInput(op, 1, i * 480, Buffer.alloc(960))).toBe(true);
  expect(append).toHaveBeenCalledTimes(1000);
  expect(session.nativeInput(op, 1, 480000, Buffer.alloc(2))).toBe(false);
  expect(append).toHaveBeenCalledTimes(1000);
  expect(session.nativeRelease(op, 1, 480001)).toBe(false);
  expect(provider.nativeCommits).toBe(0);
});

it("retires a response before queued dispatch and keeps an actual Core result after End", async () => {
  let finish!: (value: {
    version: typeof CONTRACT_VERSION;
    executed: boolean;
    trace_id: string;
  }) => void;
  const send = vi.fn(
    (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ): Promise<InternalToolResponse> => {
      if (!hooks?.authorized())
        return Promise.resolve({ version: CONTRACT_VERSION, executed: false });
      hooks.onSent("trace-one");
      return new Promise<InternalToolResponse>((resolve) => {
        finish = resolve;
      });
    },
  );
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  session.nativeResponse(op, "response-one");
  const pending = provider.proposeNative({
    operationId: op,
    responseId: "response-one",
    callId: "call-one",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL", recipient: "Texaco" },
  });
  await Promise.resolve();
  await session.endNative(op);
  finish({ version: CONTRACT_VERSION, executed: true, trace_id: "trace-one" });
  expect(await pending).toBeNull();
  expect(session.nativeOutcomes(op)).toMatchObject({
    status: "retained",
    records: [{ trace_id: "trace-one", result: "executed" }],
  });
});

it("bounds output and refuses impossible played cursors", async () => {
  const { provider, session, output } = fixture();
  const op = await start(session, provider);
  session.nativeResponse(op, "response-one");
  expect(
    provider.emitNativeAudio(
      op,
      "response-one",
      "item-one",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(true);
  expect(output).toHaveBeenCalledTimes(1);
  expect(session.nativePlayback(op, 1, 481, "playing")).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
});

it("End before queued dispatch sends nothing and exposes no reservation", async () => {
  const send = vi.fn(async () => ({
    version: CONTRACT_VERSION,
    executed: true,
    trace_id: "unexpected",
  }));
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  const pending = provider.proposeNative({
    operationId: op,
    responseId: "response-one",
    callId: "queued",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  await session.endNative(op);
  expect(await pending).toBeNull();
  expect(send).not.toHaveBeenCalled();
  expect(session.nativeOutcomes(op)).toEqual({
    status: "not_retained",
    records: [],
  });
});

it("interruption retires response before a queued native proposal reaches Core", async () => {
  const send = vi.fn(async () => ({
    version: CONTRACT_VERSION,
    executed: true,
    trace_id: "unexpected",
  }));
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  const pending = provider.proposeNative({
    operationId: op,
    responseId: "response-one",
    callId: "queued",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  session.interrupt();
  expect(await pending).toBeNull();
  expect(send).not.toHaveBeenCalled();
});

it("End after send cancels delivery while the observed result remains pending", async () => {
  let resolve!: (response: InternalToolResponse) => void;
  const send = vi.fn(
    async (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ): Promise<InternalToolResponse> => {
      hooks?.onSent("trace-two");
      return new Promise((r) => {
        resolve = r;
      });
    },
  );
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  const pending = provider.proposeNative({
    operationId: op,
    responseId: "response-one",
    callId: "sent",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  await Promise.resolve();
  expect(send).toHaveBeenCalledTimes(1);
  await session.endNative(op);
  expect(await pending).toBeNull();
  expect(session.nativeOutcomes(op).status).toBe("not_retained");
  resolve({ version: CONTRACT_VERSION, executed: true, trace_id: "trace-two" });
  await vi.waitFor(() =>
    expect(session.nativeOutcomes(op)).toMatchObject({
      status: "retained",
      records: [{ result: "executed" }],
    }),
  );
  const snapshot = session.nativeOutcomes(op);
  expect(() =>
    encodeNativeClient("server", {
      type: "outcomes_snapshot",
      request_id: 1,
      operation_id: op,
      retention: snapshot.status,
      records: snapshot.records,
    }),
  ).not.toThrow();
});

it("rejects native Start while a legacy source owns the session", async () => {
  const { provider, session } = fixture();
  const legacy = new DeterministicProvider();
  await session.replace(legacy);
  expect(await session.startNative(provider, true)).toBeNull();
  expect(legacy.getStatus().state).toBe("connected");
});

it("does not acquire native authority while legacy replacement is in flight", async () => {
  const { provider, session } = fixture();
  const legacy = new DeterministicProvider();
  const replacing = session.replace(legacy);
  const started = session.startNative(provider, true);
  await replacing;
  expect(await started).toBeNull();
  expect(legacy.getStatus().state).toBe("connected");
  expect(session.nativeOperationId()).toBeNull();
});

it("keeps unknown outcomes at capacity until expiry, then forgets them", async () => {
  vi.useFakeTimers();
  let trace = 0;
  const send = vi.fn(
    async (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ): Promise<InternalToolResponse> => {
      const id = `trace-${++trace}`;
      hooks?.onSent(id);
      return {
        version: CONTRACT_VERSION,
        executed: false,
        outcome: "unknown",
        blocked_reason: "TIMEOUT",
        trace_id: id,
      };
    },
  );
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  for (let i = 0; i < 128; i++) {
    await provider.proposeNative({
      operationId: op,
      responseId: "response-one",
      callId: `call-${i}`,
      name: "execute_comm",
      arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
    });
  }
  expect(session.nativeOutcomes(op).records).toHaveLength(128);
  const full = await provider.proposeNative({
    operationId: op,
    responseId: "response-one",
    callId: "full",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(JSON.parse(full?.output ?? "{}").reason).toBe("OUTCOME_CAPACITY");
  expect(send).toHaveBeenCalledTimes(128);
  await session.endNative(op);
  await vi.advanceTimersByTimeAsync(60_001);
  expect(session.nativeOutcomes(op).status).toBe("not_retained");
});

it("counts in-flight reservations without exposing them as outcomes", async () => {
  const complete: Array<(response: InternalToolResponse) => void> = [];
  const send = vi.fn(
    (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ): Promise<InternalToolResponse> => {
      hooks?.onSent(`trace-${complete.length}`);
      return new Promise((resolve) => complete.push(resolve));
    },
  );
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  const pending = Array.from({ length: 128 }, (_, i) =>
    provider.proposeNative({
      operationId: op,
      responseId: "response-one",
      callId: `pending-${i}`,
      name: "execute_comm",
      arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
    }),
  );
  await Promise.resolve();
  expect(send).toHaveBeenCalledTimes(128);
  expect(session.nativeOutcomes(op)).toEqual({
    status: "not_retained",
    records: [],
  });
  const full = await provider.proposeNative({
    operationId: op,
    responseId: "response-one",
    callId: "overflow",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(JSON.parse(full?.output ?? "{}").reason).toBe("OUTCOME_CAPACITY");
  expect(send).toHaveBeenCalledTimes(128);
  complete.forEach((resolve, i) => {
    resolve({
      version: CONTRACT_VERSION,
      executed: false,
      outcome: "unknown",
      blocked_reason: "TIMEOUT",
      trace_id: `trace-${i}`,
    });
  });
  await Promise.all(pending);
  expect(session.nativeOutcomes(op).records).toHaveLength(128);
});

it("a failed history reconciliation ends the operation before another press", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  expect(
    provider.emitNativeAudio(
      op,
      "response-one",
      "item-one",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(true);
  provider.nativeReconciles = false;
  expect(session.nativePlayback(op, 1, 240, "aborted")).toBe(true);
  expect(session.nativePress(op, 1)).toBe(false);
  await vi.waitFor(() => expect(session.nativeOperationId()).toBeNull());
});

it("does not restore interrupted response authority after confirmed reconciliation", async () => {
  const send = vi.fn(
    async (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ) => {
      hooks?.onSent("late-trace");
      return {
        version: CONTRACT_VERSION,
        executed: true,
        trace_id: "late-trace",
      };
    },
  );
  const { provider, session, output } = fixture(send);
  const op = await start(session, provider);
  expect(provider.emitNativeResponse(op, "retired")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "retired", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  expect(session.nativePlayback(op, 1, 240, "aborted")).toBe(true);
  await vi.waitFor(() => expect(session.nativePress(op, 1)).toBe(true));
  expect(session.nativeRelease(op, 1, 0)).toBe(false);

  const replay = provider.emitNativeResponse(op, "retired");
  const lateAudio = provider.emitNativeAudio(
    op,
    "retired",
    "item",
    0,
    0,
    Buffer.alloc(960),
  );
  const lateTool = await provider.proposeNative({
    operationId: op,
    responseId: "retired",
    callId: "new-late-call",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(replay).toBe(false);
  expect(lateAudio).toBe(false);
  expect(lateTool).toBeNull();
  expect(output).toHaveBeenCalledTimes(1);
  expect(send).not.toHaveBeenCalled();
  expect(session.nativeOutcomes(op).status).toBe("not_retained");
});

it("rejects completed response identity reuse", async () => {
  const { provider, session, output, send } = fixture();
  const op = await start(session, provider);
  expect(provider.emitNativeResponse(op, "completed")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "completed", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "completed", 1)).toBe(true);
  expect(session.nativePlayback(op, 1, 1, "complete")).toBe(true);
  expect(provider.emitNativeResponse(op, "completed")).toBe(false);
  expect(
    provider.emitNativeAudio(op, "completed", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(false);
  expect(
    await provider.proposeNative({
      operationId: op,
      responseId: "completed",
      callId: "late-completed",
      name: "execute_comm",
      arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
    }),
  ).toBeNull();
  expect(output).toHaveBeenCalledTimes(1);
  expect(send).not.toHaveBeenCalled();
});

it("ends an operation before response identity retention can evict old IDs", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  for (let i = 0; i < 128; i++) {
    const id = `response-${i}`;
    expect(provider.emitNativeResponse(op, id)).toBe(true);
    expect(
      provider.emitNativeAudio(op, id, `item-${i}`, 0, 0, Buffer.alloc(2)),
    ).toBe(true);
    expect(provider.emitNativeOutputDone(op, id, 1)).toBe(true);
    expect(session.nativePlayback(op, i + 1, 1, "complete")).toBe(true);
  }
  expect(provider.emitNativeResponse(op, "response-128")).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
  let fresh: string | null = null;
  await vi.waitFor(async () => {
    fresh = await session.startNative(provider, true);
    expect(fresh).toMatch(/^[0-9a-f]{32}$/);
  });
  expect(fresh).not.toBe(op);
  if (!fresh) throw new Error("fresh native operation not established");
  expect(provider.emitNativeResponse(fresh, "response-0")).toBe(true);
});

it.each([
  "cancellation",
  "reconciliation",
] as const)("repeated interruption preserves the %s fence until its owner completes", async (phase) => {
  const send = vi.fn(async () => ({
    version: CONTRACT_VERSION,
    executed: true,
    trace_id: "unexpected",
  }));
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "old-response");
  provider.emitNativeAudio(
    op,
    "old-response",
    "old-item",
    0,
    0,
    Buffer.alloc(960),
  );
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  const reconcile = vi.spyOn(native, "reconcileNativeHistory");
  if (phase === "cancellation")
    vi.spyOn(native, "cancelNativeResponse").mockReturnValue(pending);
  else
    reconcile.mockImplementation(async () => {
      await pending;
      return true;
    });

  session.interrupt();
  if (phase === "reconciliation")
    await vi.waitFor(() => expect(reconcile).toHaveBeenCalledTimes(1));
  session.interrupt();
  expect(session.nativePress(op, 1)).toBe(false);
  expect(provider.emitNativeResponse(op, "successor")).toBe(false);
  expect(
    await provider.proposeNative({
      operationId: op,
      responseId: "successor",
      callId: "blocked",
      name: "execute_comm",
      arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
    }),
  ).toBeNull();
  expect(send).not.toHaveBeenCalled();
  release();
  await vi.waitFor(() => expect(session.nativePress(op, 1)).toBe(true));
});

it("ends an operation when uncommitted input discard misses its deadline", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  let finishDiscard!: () => void;
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  vi.spyOn(native, "discardNativeInput").mockReturnValue(
    new Promise<void>((resolve) => {
      finishDiscard = resolve;
    }),
  );
  let finishCleanup!: () => void;
  vi.spyOn(provider, "disconnect").mockReturnValue(
    new Promise<void>((resolve) => {
      finishCleanup = resolve;
    }),
  );
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeInput(op, 1, 481, Buffer.alloc(2))).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  await vi.advanceTimersByTimeAsync(5_001);
  expect(session.nativeOperationId()).toBeNull();
  expect(await session.startNative(provider, true)).toBeNull();
  finishCleanup();
  await vi.advanceTimersByTimeAsync(0);
  const fresh = await start(session, provider);
  expect(fresh).not.toBe(op);
  finishDiscard();
  await vi.advanceTimersByTimeAsync(0);
  expect(session.nativePress(op, 2)).toBe(false);
  expect(session.nativePress(fresh, 1)).toBe(true);
});

it("does not extend playback deadline with unchanged progress", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  provider.emitNativeAudio(
    op,
    "response-one",
    "item-one",
    0,
    0,
    Buffer.alloc(960),
  );
  await vi.advanceTimersByTimeAsync(4_000);
  expect(session.nativePlayback(op, 1, 0, "playing")).toBe(true);
  await vi.advanceTimersByTimeAsync(1_001);
  expect(session.nativeOperationId()).toBeNull();
});

it("aborts current input on a wrong utterance without committing partial speech", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  expect(session.nativePress(op, 4)).toBe(true);
  expect(session.nativeInput(op, 4, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeInput(op, 5, 480, Buffer.alloc(960))).toBe(false);
  expect(provider.nativeInput).toHaveLength(0);
  expect(session.nativeRelease(op, 4, 480)).toBe(false);
  expect(provider.nativeCommits).toBe(0);
});

it("discards stale output completion without retiring current output", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "current");
  expect(
    provider.emitNativeAudio(op, "current", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "old", 480)).toBe(false);
  expect(session.nativeOperationId()).toBe(op);
  expect(provider.emitNativeOutputDone(op, "current", 480)).toBe(true);
  expect(session.nativePlayback(op, 1, 480, "complete")).toBe(true);
});

it("rejects output over the cumulative cap before observer delivery", async () => {
  const { provider, session, output } = fixture();
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  expect(
    provider.emitNativeAudio(
      op,
      "response-one",
      "item-one",
      0,
      0,
      Buffer.alloc(1_440_001 * 2),
    ),
  ).toBe(false);
  expect(output).not.toHaveBeenCalled();
  expect(session.nativeOperationId()).toBeNull();
});

it("accepts a synchronous played cursor for a frame handed to the observer", async () => {
  const provider = new DeterministicProvider(true);
  let session!: ConversationSession;
  const played = vi.fn(
    (operationId: string, outputId: number, start: number, pcm: Buffer) =>
      session.nativePlayback(
        operationId,
        outputId,
        start + pcm.length / 2,
        "playing",
      ),
  );
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeAudio: played },
  );
  sessions.push(session);
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  expect(
    provider.emitNativeAudio(
      op,
      "response-one",
      "item",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(true);
  expect(played).toHaveReturnedWith(true);
  expect(session.nativeOperationId()).toBe(op);
});

it("does not turn generated audio into a played completion and ends on provider loss", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  provider.emitNativeAudio(
    op,
    "response-one",
    "item-one",
    0,
    0,
    Buffer.alloc(960),
  );
  expect(provider.emitNativeOutputDone(op, "response-one", 480)).toBe(true);
  expect(session.nativePlayback(op, 1, 479, "complete")).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
  const second = fixture();
  const fresh = await start(second.session, second.provider);
  second.provider.fail();
  expect(second.session.nativeOperationId()).toBeNull();
  expect(fresh).toMatch(/^[0-9a-f]{32}$/);
});

it("bounds identified provider transcripts before observer delivery", async () => {
  const provider = new DeterministicProvider(true);
  const nativeTranscript = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeTranscript },
  );
  sessions.push(session);
  const op = await start(session, provider);
  expect(provider.emitNativeTranscript(op, null, "pilot", "Texaco", true)).toBe(
    true,
  );
  expect(nativeTranscript).toHaveBeenCalledWith(op, "pilot", "Texaco", true);
  provider.emitNativeResponse(op, "response-one");
  expect(
    provider.emitNativeTranscript(op, "response-one", "rio", "Cleared", true),
  ).toBe(true);
  expect(nativeTranscript).toHaveBeenCalledTimes(2);
  expect(
    provider.emitNativeTranscript(
      op,
      "response-one",
      "rio",
      "x".repeat(4097),
      true,
    ),
  ).toBe(false);
  expect(nativeTranscript).toHaveBeenCalledTimes(2);
  expect(session.nativeOperationId()).toBeNull();
});

it("requires the affected output cursor on an interrupting press", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  provider.emitNativeAudio(
    op,
    "response-one",
    "item-one",
    0,
    0,
    Buffer.alloc(960),
  );
  expect(session.nativePress(op, 1)).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
});

it("reconciles a verified press cursor before admitting successor input", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  provider.emitNativeResponse(op, "response-one");
  provider.emitNativeAudio(
    op,
    "response-one",
    "item-one",
    0,
    0,
    Buffer.alloc(960),
  );
  const reconcile = vi.spyOn(provider, "reconcileNativeHistory");
  expect(session.nativePress(op, 1, 1, 240)).toBe(false);
  expect(session.nativePress(op, 1)).toBe(false);
  await vi.waitFor(() =>
    expect(reconcile).toHaveBeenCalledWith("item-one", 0, 240),
  );
  expect(session.nativePress(op, 1)).toBe(true);
});
