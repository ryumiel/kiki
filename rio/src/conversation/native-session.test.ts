import { afterEach, expect, it, vi } from "vitest";
import type { ContextSnapshot } from "../contracts/generated-types";
import type { Intent } from "../contracts/index";
import { CONTRACT_VERSION } from "../contracts/index";
import type {
  DispatchAuthority,
  InternalToolResponse,
} from "../coordinator/coordinator";
import { encodeNativeClient } from "../transport/native-client";
import { DeterministicProvider } from "./deterministic";
import { GENERAL_CONVERSATION_INSTRUCTIONS } from "./policy";
import type { ReadOnlyQueries } from "./read-only-tools";
import { ConversationSession } from "./session";
import type { ToolDispatcher } from "./tools";

const sessions: ConversationSession[] = [];
function missionContext(player = 1, generation = 1): ContextSnapshot {
  const binding = {
    core_instance_id: "core",
    generation,
    mission_id: "mission",
    player_revision: player,
  };
  return {
    version: 1,
    context_protocol: 1,
    binding,
    lifecycle: {
      ...binding,
      status: "active",
      producer_epoch: "epoch",
      reason: "confirmed",
      reference_revision: player,
    },
    observation_id: `core:${player}`,
    aircraft: null,
    sources: [],
    reference_revision: player,
  };
}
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
  queries?: ReadOnlyQueries,
) {
  const provider = new DeterministicProvider(true);
  const output = vi.fn(() => true);
  const outputDone = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: send },
    { nativeAudio: output, nativeOutputDone: outputDone },
    10000,
    "dcs",
    undefined,
    queries ? () => queries.snapshot()?.binding : undefined,
    queries,
  );
  sessions.push(session);
  return { provider, session, send, output, outputDone };
}

it("native read-only queries retain observations and cancel when the seat changes", async () => {
  let snap = missionContext();
  snap.aircraft = { id: "F-14B", profile_revision: "profile" };
  const query = vi.fn(
    async (request: import("../contracts/generated-types").QueryRequest) => ({
      version: 1 as const,
      call_id: request.call_id,
      binding: snap.binding,
      observation_id: "core:2",
      status: "unavailable" as const,
      error: null,
      data: null,
      limitations: ["No current indication."],
      omitted_count: 0,
      next_cursor: null,
    }),
  );
  const { provider, session, send } = fixture(undefined, {
    transport: { query },
    snapshot: () => snap,
  });
  session.updateLifecycle(snap);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "read-response")).toBe(true);
  const proposal = {
    operationId: op,
    responseId: "read-response",
    callId: "read",
    name: "query_cockpit",
    arguments: { select: { systems: ["electrical"] } },
  };
  const a = await provider.proposeNative(proposal);
  expect(a?.continueResponse).toBe(true);
  expect(await provider.proposeNative(proposal)).toEqual(a);
  expect(query).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
  query.mockImplementation(() => new Promise(() => {}));
  const pending = provider.proposeNative({ ...proposal, callId: "pending" });
  snap = missionContext(2);
  session.updateLifecycle(snap);
  expect(await pending).toBeNull();
  expect(session.nativeOperationId()).toBe(op);
});

async function start(
  session: ConversationSession,
  provider: DeterministicProvider,
): Promise<string> {
  const id = await session.startNative(provider, true);
  if (!id) throw new Error("fixture Start failed");
  return id;
}

function commit(session: ConversationSession, op: string, utterance = 1) {
  expect(session.nativePress(op, utterance)).toBe(true);
  expect(session.nativeInput(op, utterance, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, utterance, 480)).toBe(true);
}

it("native HTTP-first history seat evidence retires obsolete continuation without adopting the response binding", async () => {
  const snap = missionContext();
  const query = vi.fn(
    async (request: import("../contracts/generated-types").QueryRequest) => ({
      version: 1 as const,
      call_id: request.call_id,
      binding: missionContext(2).binding,
      observation_id: "core:2",
      status: "no_match" as const,
      error: null,
      data: {
        kind: "radio" as const,
        records: [],
        core_instance_id: "core",
        high_watermark: 0,
        oldest_retained_sequence: null,
        evaluated_mono_ms: 0,
        coverage: [],
      },
      limitations: [],
      omitted_count: 0,
      next_cursor: null,
    }),
  );
  const { provider, session, send } = fixture(undefined, {
    transport: { query },
    snapshot: () => snap,
  });
  session.updateLifecycle(snap);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "obsolete-history")).toBe(true);
  expect(
    await provider.proposeNative({
      operationId: op,
      responseId: "obsolete-history",
      callId: "history",
      name: "query_radio_history",
      arguments: {},
    }),
  ).toBeNull();
  expect(session.nativePress(op, 2)).toBe(false);
  expect(
    provider.emitNativeAudio(
      op,
      "obsolete-history",
      "old",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(false);
  expect(send).not.toHaveBeenCalled();
});

it("native radio history uses the same turn budget/cache and rejects a delayed lookup after mission change", async () => {
  let snap = missionContext();
  const query = vi.fn(
    async (request: import("../contracts/generated-types").QueryRequest) => ({
      version: 1 as const,
      call_id: request.call_id,
      binding: snap.binding,
      observation_id: "core:2",
      status: "no_match" as const,
      error: null,
      data: {
        kind: "radio" as const,
        records: [],
        core_instance_id: "core",
        high_watermark: 0,
        oldest_retained_sequence: null,
        evaluated_mono_ms: 0,
        coverage: [],
      },
      limitations: [],
      omitted_count: 0,
      next_cursor: null,
    }),
  );
  const { provider, session, send } = fixture(undefined, {
    transport: { query },
    snapshot: () => snap,
  });
  session.updateLifecycle(snap);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "radio-response")).toBe(true);
  const proposal = {
    operationId: op,
    responseId: "radio-response",
    callId: "radio",
    name: "query_radio_history",
    arguments: {},
  };
  const first = await provider.proposeNative(proposal);
  expect(first?.output).toContain("Last recorded text");
  expect(await provider.proposeNative(proposal)).toEqual(first);
  expect(query).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
  query.mockImplementation(() => new Promise(() => {}));
  const pending = provider.proposeNative({ ...proposal, callId: "pending" });
  snap = missionContext(1, 2);
  session.updateLifecycle(snap);
  expect(await pending).toBeNull();
});

it("native seat changes cancel an obsolete response and queued proposal while retaining the operation", async () => {
  const { provider, session, send, output } = fixture();
  session.updateLifecycle(missionContext());
  const op = await start(session, provider);
  const disconnect = vi.spyOn(provider, "disconnect");
  commit(session, op);
  expect(provider.context?.binding).toEqual(missionContext().binding);
  expect(provider.emitNativeResponse(op, "old-response")).toBe(true);
  const pending = provider.proposeNative({
    operationId: op,
    responseId: "old-response",
    callId: "queued",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  session.updateLifecycle(missionContext(2));
  expect(await pending).toBeNull();
  expect(send).not.toHaveBeenCalled();
  expect(
    provider.emitNativeAudio(
      op,
      "old-response",
      "item",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(false);
  expect(output).not.toHaveBeenCalled();
  expect(disconnect).not.toHaveBeenCalled();
  expect(session.nativeOperationId()).toBe(op);
});

it("admits a fresh turn after a player change without renewing media readiness", async () => {
  const { provider, session } = fixture();
  session.updateLifecycle(missionContext());
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "old-response")).toBe(true);
  expect(
    provider.emitNativeAudio(
      op,
      "old-response",
      "item",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(true);
  expect(session.nativePlayback(op, 1, 240, "playing")).toBe(true);
  let settle!: (value: boolean) => void;
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  const reconcile = vi.spyOn(native, "reconcileNativeHistory").mockReturnValue(
    new Promise<boolean>((resolve) => {
      settle = resolve;
    }),
  );
  const next = missionContext(2);
  next.lifecycle.reason = "player_changed";
  session.updateLifecycle(next);
  expect(session.nativePress(op, 2)).toBe(false);
  await vi.waitFor(() =>
    expect(reconcile).toHaveBeenCalledWith("item", 0, 240),
  );
  expect(session.nativePress(op, 2)).toBe(false);
  settle(true);
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
  expect(session.nativeInput(op, 2, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, 2, 480)).toBe(true);
  expect(provider.context?.binding).toEqual(next.binding);
  expect(provider.nativeCommits).toBe(2);
});
it("closes an unidentified generation on a player change", async () => {
  const { provider, session } = fixture();
  session.updateLifecycle(missionContext());
  const op = await start(session, provider);
  commit(session, op);
  const next = missionContext(2);
  next.lifecycle.reason = "player_changed";
  session.updateLifecycle(next);
  expect(session.nativeOperationId()).toBeNull();
  expect(session.nativePress(op, 2)).toBe(false);
  expect(provider.emitNativeResponse(op, "late")).toBe(false);
});

it("does not restore lost media readiness on a player change", async () => {
  const { provider, session } = fixture();
  session.updateLifecycle(missionContext());
  const op = await start(session, provider);
  expect(session.nativeReady(op, false)).toBe(true);
  const next = missionContext(2);
  next.lifecycle.reason = "player_changed";
  session.updateLifecycle(next);
  session.updateLifecycle(next);
  expect(session.nativePress(op, 1)).toBe(false);
});
it("keeps a player fence closed through reentrant callbacks and pending input discard", async () => {
  const provider = new DeterministicProvider(true);
  const next = missionContext(2);
  next.lifecycle.reason = "player_changed";
  let op = "";
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeInputAborted: () => {
        session.updateLifecycle(next);
        expect(session.nativePress(op, 2)).toBe(false);
      },
    },
  );
  sessions.push(session);
  session.updateLifecycle(missionContext());
  op = await start(session, provider);
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  let finish!: () => void;
  vi.spyOn(native, "discardNativeInput").mockReturnValue(
    new Promise<void>((resolve) => {
      finish = resolve;
    }),
  );
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
  session.updateLifecycle(next);
  expect(session.nativeRelease(op, 1, 480)).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  finish();
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
});
it("native mission changes clear provider history and retain already-sent outcomes without replay", async () => {
  const send = vi.fn<ToolDispatcher["sendToolRequest"]>(
    async (_intent, _args, authority) => {
      authority?.onSent("sent-trace");
      return {
        version: CONTRACT_VERSION,
        executed: true,
        trace_id: "sent-trace",
      };
    },
  );
  const { provider, session } = fixture(send);
  session.updateLifecycle(missionContext());
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  await provider.proposeNative({
    operationId: op,
    responseId: "response",
    callId: "sent",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(send).toHaveBeenCalledOnce();
  const disconnect = vi.spyOn(provider, "disconnect");
  session.updateLifecycle(missionContext(1, 2));
  await vi.waitFor(() => expect(disconnect).toHaveBeenCalledOnce());
  expect(session.nativeOperationId()).toBeNull();
  expect(session.nativeOutcomes(op).records).toHaveLength(1);
  expect(send).toHaveBeenCalledOnce();
});

it.each([
  "general",
  "training",
] as const)("%s never reads DCS binding or reacts to its transitions", async (mode) => {
  const state = vi.fn(() => "DCS state");
  const binding = vi.fn(() => missionContext().binding);
  const provider = new DeterministicProvider(true);
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10_000,
    mode,
    state,
    binding,
  );
  sessions.push(session);
  const op = await start(session, provider);
  const disconnect = vi.spyOn(provider, "disconnect");
  session.updateLifecycle(missionContext());
  session.updateLifecycle(missionContext(2, 2));
  commit(session, op);
  expect(state).not.toHaveBeenCalled();
  expect(binding).not.toHaveBeenCalled();
  expect(disconnect).not.toHaveBeenCalled();
});

it("requires a committed turn and installs current context before synchronous response", async () => {
  const { provider, session } = fixture();
  session.updateState("initial");
  const op = await start(session, provider);
  expect(provider.context?.state).toBe("initial");
  expect(provider.emitNativeResponse(op, "unsolicited")).toBe(false);
  session.updateState("latest");
  vi.spyOn(provider, "commitNativeInput").mockImplementation(() => {
    expect(provider.context?.state).toBe("latest");
    expect(provider.emitNativeResponse(op, "committed")).toBe(true);
  });
  commit(session, op);
  expect(provider.emitNativeResponse(op, "extra")).toBe(false);
});

it("captures native DCS state at release after a held input, leaving continuations unchanged", async () => {
  let baseline = "before hold";
  const source = vi.fn(() => baseline);
  const provider = new DeterministicProvider(true);
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10_000,
    "dcs",
    source,
  );
  sessions.push(session);
  const op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
  baseline = "after hold";
  expect(session.nativeRelease(op, 1, 480)).toBe(true);
  expect(provider.context?.state).toBe("after hold");
  baseline = "later telemetry";
  expect(provider.emitNativeResponse(op, "first")).toBe(true);
  expect(provider.context?.state).toBe("after hold");
  expect(source).toHaveBeenCalledTimes(1);
});

it("does not read DCS context in General mode", async () => {
  const source = vi.fn(() => {
    throw new Error("DCS accessed");
  });
  const provider = new DeterministicProvider(true);
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10_000,
    "general",
    source,
  );
  sessions.push(session);
  const op = await start(session, provider);
  commit(session, op);
  expect(source).not.toHaveBeenCalled();
});

it("holds the original admission while initial response identity is pending", async () => {
  const { provider, session, send } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(session.nativePress(op, 2)).toBe(false);
  expect(provider.nativeCommits).toBe(1);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  expect(
    await provider.proposeNative({
      operationId: op,
      responseId: "r1",
      callId: "c1",
      name: "execute_comm",
      arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
    }),
  ).not.toBeNull();
  expect(send).toHaveBeenCalledTimes(1);
  expect(provider.emitNativeGenerationDone(op, "r1")).toBe(true);
  expect(session.nativePress(op, 2)).toBe(false);
  expect(provider.emitNativeResponse(op, "r2")).toBe(true);
  expect(provider.emitNativeGenerationDone(op, "r2")).toBe(true);
  expect(session.nativePress(op, 2)).toBe(true);
});

it("establishes pending admission before a reentrant provider commit", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  vi.spyOn(provider, "commitNativeInput").mockImplementation(() => {
    expect(session.nativePress(op, 2)).toBe(false);
    expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  });
  commit(session, op);
});

it("bounds missing initial identity and refuses deadline renewal", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  await vi.advanceTimersByTimeAsync(29_999);
  expect(provider.emitNativeResponse(op, "")).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  await vi.advanceTimersByTimeAsync(1);
  expect(session.nativeOperationId()).toBeNull();
  expect(provider.emitNativeResponse(op, "late")).toBe(false);
});

it("starts generation's own deadline when pending identity arrives at its edge", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  await vi.advanceTimersByTimeAsync(29_999);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  await vi.advanceTimersByTimeAsync(1);
  expect(session.nativeOperationId()).toBe(op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(false);
  await vi.advanceTimersByTimeAsync(29_998);
  expect(session.nativeOperationId()).toBe(op);
  expect(provider.emitNativeGenerationDone(op, "r1")).toBe(true);
  expect(session.nativePress(op, 2)).toBe(true);
});

it("closes an unidentified pending response on readiness loss", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(session.nativeReady(op, false)).toBe(true);
  expect(session.nativeOperationId()).toBeNull();
  expect(session.nativeReady(op, true)).toBe(false);
  expect(provider.emitNativeResponse(op, "late")).toBe(false);
  await vi.waitFor(() => expect(provider.getStatus().state).toBe("idle"));
  await vi.waitFor(() =>
    expect(Reflect.get(session, "nativeRetiring")).toBe(false),
  );
  const next = await session.startNative(provider, true);
  expect(next).toBeTruthy();
  expect(next).not.toBe(op);
  expect(provider.emitNativeResponse(op, "stale")).toBe(false);
});

it("grants continuation before reentrant retirement and bounds missing identity", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  const result = await provider.proposeNative({
    operationId: op,
    responseId: "r1",
    callId: "c1",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(result?.continueResponse).toBe(true);
  provider.native!.notifyNativeResponseRetired = () => {
    expect(session.nativePress(op, 2)).toBe(false);
  };
  expect(provider.emitNativeGenerationDone(op, "r1")).toBe(true);
  await vi.advanceTimersByTimeAsync(29_999);
  expect(provider.emitNativeResponse(op, "r1")).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  await vi.advanceTimersByTimeAsync(1);
  expect(session.nativeOperationId()).toBeNull();
  expect(provider.emitNativeResponse(op, "r2")).toBe(false);
});

it("revokes pending authority synchronously on End before disconnect settles", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  let finish!: () => void;
  vi.spyOn(provider, "disconnect").mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  const ending = session.endNative(op);
  expect(session.nativeOperationId()).toBeNull();
  expect(provider.emitNativeResponse(op, "late")).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
  finish();
  expect(await ending).toBe(true);
});

it("rejects missing response identities before admission and still accepts the real response", async () => {
  const { provider, session, send } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  const valid = {
    operationId: op,
    responseId: "r1",
    callId: "c1",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  };
  for (const responseId of [null, undefined, "", 7, "stale"]) {
    const invalid: Record<string, unknown> = { ...valid, responseId };
    if (responseId === undefined) delete invalid.responseId;
    expect(
      await Reflect.apply(provider.proposeNative, provider, [invalid]),
    ).toBeNull();
  }
  expect(send).not.toHaveBeenCalled();
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  expect(await provider.proposeNative(valid)).not.toBeNull();
  expect(send).toHaveBeenCalledTimes(1);
});

it("binds the session operation once before initial context and joins active Start", async () => {
  const { provider, session } = fixture();
  const order: string[] = [];
  const native = provider.native!;
  native.bindNativeOperation = (id) => {
    expect(id).toMatch(/^[a-f0-9]{32}$/);
    order.push(`bind:${id}`);
    expect(provider.emitNativeResponse(id, "early")).toBe(false);
  };
  vi.spyOn(provider, "updateContext").mockImplementation(() =>
    order.push("context"),
  );
  const id = await start(session, provider);
  expect(order).toEqual([`bind:${id}`, "context"]);
  expect(await session.startNative(provider, true)).toBe(id);
  expect(order).toHaveLength(2);
});

it("cleans a binding failure without publishing an operation", async () => {
  const { provider, session } = fixture();
  provider.native!.bindNativeOperation = () => {
    throw new Error("bind");
  };
  expect(await session.startNative(provider, true)).toBeNull();
  expect(session.nativeOperationId()).toBeNull();
  await vi.waitFor(() => expect(provider.getStatus().state).toBe("idle"));
});

it("fences reentrant provider loss while binding before initial context", async () => {
  const { provider, session } = fixture();
  const context = vi.spyOn(provider, "updateContext");
  provider.native!.bindNativeOperation = () => provider.fail();
  expect(await session.startNative(provider, true)).toBeNull();
  expect(context).not.toHaveBeenCalled();
  expect(session.nativeOperationId()).toBeNull();
});

it("completes a text-only generation without output and allows a renewed turn", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "text-only")).toBe(true);
  expect(provider.emitNativeGenerationDone(op, "text-only")).toBe(true);
  expect(session.nativePress(op, 2)).toBe(true);
});

it("keeps a completed 31-second audio response admitted for paced delivery", async () => {
  const { provider, session, outputDone } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "long")).toBe(true);
  expect(
    provider.emitNativeGenerationDone(op, "long", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 744_000,
    }),
  ).toBe(true);
  for (let startSample = 0; startSample < 744_000; startSample += 480) {
    expect(
      provider.emitNativeAudio(
        op,
        "long",
        "item",
        0,
        startSample,
        Buffer.alloc(960),
      ),
    ).toBe(true);
    expect(session.nativePlayback(op, 1, startSample + 480, "playing")).toBe(
      true,
    );
  }
  expect(provider.emitNativeOutputDone(op, "long", 744_000)).toBe(true);
  expect(session.nativePlayback(op, 1, 744_000, "complete")).toBe(true);
  expect(outputDone).toHaveBeenCalledOnce();
});

it("accepts audio generation just before its deadline and keeps delivery open", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "edge")).toBe(true);
  await vi.advanceTimersByTimeAsync(29_999);
  expect(
    provider.emitNativeGenerationDone(op, "edge", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 480,
    }),
  ).toBe(true);
  await vi.advanceTimersByTimeAsync(31_000);
  expect(session.nativeOperationId()).toBe(op);
  expect(
    provider.emitNativeAudio(op, "edge", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  expect(session.nativePlayback(op, 1, 480, "playing")).toBe(true);
  expect(provider.emitNativeOutputDone(op, "edge", 480)).toBe(true);
  expect(session.nativePlayback(op, 1, 480, "complete")).toBe(true);
});

it.each([
  ["empty item", { itemId: "", contentIndex: 0, finalSamples: 1 }],
  [
    "unsafe index",
    {
      itemId: "item",
      contentIndex: Number.MAX_SAFE_INTEGER + 1,
      finalSamples: 1,
    },
  ],
  ["negative index", { itemId: "item", contentIndex: -1, finalSamples: 1 }],
  ["fractional count", { itemId: "item", contentIndex: 0, finalSamples: 1.5 }],
  ["negative count", { itemId: "item", contentIndex: 0, finalSamples: -1 }],
  ["zero count", { itemId: "item", contentIndex: 0, finalSamples: 0 }],
  [
    "over-cap count",
    { itemId: "item", contentIndex: 0, finalSamples: 1_440_001 },
  ],
] as const)("rejects %s generation metadata before clearing its deadline", async (_name, descriptor) => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  expect(provider.emitNativeGenerationDone(op, "r1", descriptor)).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
});

it("rejects a completed audio identity without a descriptor", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "r1", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeGenerationDone(op, "r1")).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
});

it("rejects delivery beyond a confirmed final count", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  expect(
    provider.emitNativeGenerationDone(op, "r1", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 1,
    }),
  ).toBe(true);
  expect(
    provider.emitNativeAudio(op, "r1", "item", 0, 0, Buffer.alloc(4)),
  ).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
});

it("rejects stale, mismatched and duplicate generation completion without advancing another response", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  const output = { itemId: "item", contentIndex: 0, finalSamples: 1 };
  expect(provider.emitNativeGenerationDone("stale", "r1", output)).toBe(false);
  expect(provider.emitNativeGenerationDone(op, "other", output)).toBe(false);
  expect(provider.emitNativeGenerationDone(op, "r1", output)).toBe(true);
  expect(provider.emitNativeGenerationDone(op, "r1", output)).toBe(false);
  expect(
    provider.emitNativeAudio(op, "r1", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "r1", 1)).toBe(true);
  expect(session.nativePlayback(op, 1, 1, "complete")).toBe(true);
  expect(session.nativeOperationId()).toBe(op);
  expect(session.nativePress(op, 2)).toBe(true);
});

it("rejects generation metadata that differs from delivered identity or count", async () => {
  for (const descriptor of [
    { itemId: "other", contentIndex: 0, finalSamples: 2 },
    { itemId: "item", contentIndex: 1, finalSamples: 2 },
    { itemId: "item", contentIndex: 0, finalSamples: 1 },
  ]) {
    const { provider, session } = fixture();
    const op = await start(session, provider);
    commit(session, op);
    expect(provider.emitNativeResponse(op, "r1")).toBe(true);
    expect(
      provider.emitNativeAudio(op, "r1", "item", 0, 0, Buffer.alloc(4)),
    ).toBe(true);
    expect(provider.emitNativeGenerationDone(op, "r1", descriptor)).toBe(false);
    expect(session.nativeOperationId()).toBeNull();
  }
});

it("notifies normal response retirement once after generation and actual playback", async () => {
  const { provider, session } = fixture();
  const notify = vi.fn();
  provider.native!.notifyNativeResponseRetired = notify;
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "played")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "played", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "played", 480)).toBe(true);
  expect(
    provider.emitNativeGenerationDone(op, "played", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 480,
    }),
  ).toBe(true);
  expect(notify).not.toHaveBeenCalled();
  expect(session.nativePlayback(op, 1, 480, "complete")).toBe(true);
  expect(notify).toHaveBeenCalledExactlyOnceWith(op, "played");
  expect(provider.emitNativeGenerationDone(op, "played")).toBe(false);
  expect(notify).toHaveBeenCalledTimes(1);
});

it("notifies after the final pending tool delivery but before its promise resolves", async () => {
  let settle!: (value: InternalToolResponse) => void;
  const send = vi.fn(
    (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ) => {
      hooks?.onSent("late-tool");
      return new Promise<InternalToolResponse>((resolve) => {
        settle = resolve;
      });
    },
  );
  const { provider, session } = fixture(send);
  let delivered = false;
  const notify = vi.fn(() => {
    expect(delivered).toBe(false);
  });
  provider.native!.notifyNativeResponseRetired = notify;
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "tool")).toBe(true);
  const proposal = provider.proposeNative({
    operationId: op,
    responseId: "tool",
    callId: "c1",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  await vi.waitFor(() => expect(send).toHaveBeenCalledTimes(1));
  expect(provider.emitNativeGenerationDone(op, "tool")).toBe(true);
  expect(notify).not.toHaveBeenCalled();
  settle({ version: CONTRACT_VERSION, executed: true, trace_id: "late-tool" });
  expect((await proposal)?.continueResponse).toBe(true);
  delivered = true;
  expect(notify).toHaveBeenCalledExactlyOnceWith(op, "tool");
});

it("ends a current operation when normal retirement notification throws", async () => {
  const provider = new DeterministicProvider(true);
  const ended = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeOperationEnded: ended },
  );
  sessions.push(session);
  provider.native!.notifyNativeResponseRetired = () => {
    throw new Error("unsafe details");
  };
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  provider.emitNativeGenerationDone(op, "r1");
  expect(session.nativeOperationId()).toBeNull();
  expect(ended).toHaveBeenCalledWith(op, "RESPONSE_RETIREMENT_NOTIFY_FAILED");
});

it("does not revive admission after End is called reentrantly from retirement notification", async () => {
  const { provider, session } = fixture();
  let op!: string;
  const notify = vi.fn(() => {
    void session.endNative(op);
  });
  provider.native!.notifyNativeResponseRetired = notify;
  op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  provider.emitNativeGenerationDone(op, "r1");
  expect(notify).toHaveBeenCalledExactlyOnceWith(op, "r1");
  expect(session.nativeOperationId()).toBeNull();
  expect(provider.emitNativeResponse(op, "late")).toBe(false);
});

it("does not notify normal retirement on End or cancellation", async () => {
  const { provider, session } = fixture();
  const notify = vi.fn();
  provider.native!.notifyNativeResponseRetired = notify;
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  expect(session.nativeReady(op, false)).toBe(true);
  await vi.waitFor(() => expect(session.nativeReady(op, true)).toBe(true));
  expect(notify).not.toHaveBeenCalled();
  await session.endNative(op);
  expect(notify).not.toHaveBeenCalled();
});

it("reports identified output completion once and does not time out caught-up playback", async () => {
  vi.useFakeTimers();
  const provider = new DeterministicProvider(true);
  const outputDone = vi.fn();
  let session!: ConversationSession;
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeAudio: (id, outputId, start, pcm) =>
        session.nativePlayback(id, outputId, start + pcm.length / 2, "playing"),
      nativeOutputDone: outputDone,
    },
  );
  sessions.push(session);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "audio")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "audio", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  await vi.advanceTimersByTimeAsync(5_001);
  expect(session.nativeOperationId()).toBe(op);
  expect(provider.emitNativeOutputDone(op, "audio", 480)).toBe(true);
  expect(outputDone).toHaveBeenCalledExactlyOnceWith(op, 1, 480);
  expect(provider.emitNativeOutputDone(op, "audio", 480)).toBe(false);
  expect(outputDone).toHaveBeenCalledTimes(1);
});

it("keeps a sent tool result deliverable after generation completes", async () => {
  let settle!: (response: InternalToolResponse) => void;
  const send = vi.fn(
    (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ) => {
      hooks?.onSent("tool-trace");
      return new Promise<InternalToolResponse>((resolve) => {
        settle = resolve;
      });
    },
  );
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "tool-only")).toBe(true);
  const result = provider.proposeNative({
    operationId: op,
    responseId: "tool-only",
    callId: "tool-call",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  await Promise.resolve();
  expect(provider.emitNativeGenerationDone(op, "tool-only")).toBe(true);
  expect(provider.emitNativeResponse(op, "premature")).toBe(false);
  settle({ version: CONTRACT_VERSION, executed: true, trace_id: "tool-trace" });
  expect((await result)?.continueResponse).toBe(true);
  expect(provider.emitNativeResponse(op, "continued")).toBe(true);
  expect(provider.emitNativeResponse(op, "extra")).toBe(false);
});

it.each([
  ["execute_comm", "INVALID_ARGUMENTS"],
  ["unknown_tool", "UNSUPPORTED_TOOL"],
] as const)("continues once after delivering %s rejection after generation", async (name, reason) => {
  const { provider, session, send } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "rejected-response")).toBe(true);
  const result = provider.proposeNative({
    operationId: op,
    responseId: "rejected-response",
    callId: "invalid-call",
    name,
    arguments: {},
  });
  expect(provider.emitNativeGenerationDone(op, "rejected-response")).toBe(true);
  expect(provider.emitNativeResponse(op, "premature")).toBe(false);
  expect(await result).toEqual({
    output: JSON.stringify({
      success: false,
      outcome: "rejected",
      reason,
    }),
    continueResponse: true,
  });
  expect(send).not.toHaveBeenCalled();
  expect(provider.emitNativeResponse(op, "continued")).toBe(true);
  expect(provider.emitNativeResponse(op, "extra")).toBe(false);
});

it.each([
  "readiness",
  "interruption",
  "End",
] as const)("suppresses rejected proposal delivery after %s", async (revocation) => {
  const { provider, session, send } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  const result = provider.proposeNative({
    operationId: op,
    responseId: "response",
    callId: "invalid-call",
    name: "execute_comm",
    arguments: {},
  });
  expect(provider.emitNativeGenerationDone(op, "response")).toBe(true);
  if (revocation === "readiness")
    expect(session.nativeReady(op, false)).toBe(true);
  if (revocation === "interruption")
    expect(session.nativePress(op, 2)).toBe(false);
  if (revocation === "End") await session.endNative(op);
  expect(await result).toBeNull();
  expect(send).not.toHaveBeenCalled();
  expect(provider.emitNativeResponse(op, "continued")).toBe(false);
});

it("revokes queued tool authority on readiness loss before any audio", async () => {
  const send = vi.fn(async () => ({
    version: CONTRACT_VERSION,
    executed: true,
    trace_id: "unexpected",
  }));
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  const pending = provider.proposeNative({
    operationId: op,
    responseId: "response",
    callId: "queued",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(session.nativeReady(op, false)).toBe(true);
  expect(await pending).toBeNull();
  expect(send).not.toHaveBeenCalled();
  expect(provider.emitNativeGenerationDone(op, "response")).toBe(false);
  expect(provider.emitNativeResponse(op, "late")).toBe(false);
});

it("does not let settled-outcome retention own Node liveness", async () => {
  const { provider, session } = fixture((_intent, _args, hooks) => {
    hooks?.onSent("retained-trace");
    return Promise.resolve({
      version: CONTRACT_VERSION,
      executed: true,
      trace_id: "retained-trace",
    });
  });
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  await provider.proposeNative({
    operationId: op,
    responseId: "response",
    callId: "sent",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  await session.endNative(op);
  expect(session.nativeOutcomes(op).records).toHaveLength(1);
  const entries = (
    session as unknown as {
      outcomes: Map<string, { expires?: NodeJS.Timeout }>;
    }
  ).outcomes;
  expect([...entries.values()][0]?.expires?.hasRef()).toBe(false);
});

it("bounds a missing generation completion after audio final", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 1)).toBe(true);
  expect(session.nativePlayback(op, 1, 1, "complete")).toBe(true);
  await vi.advanceTimersByTimeAsync(30_001);
  expect(session.nativeOperationId()).toBeNull();
});

it("times out newly received unplayed output even after generation completion", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 480)).toBe(true);
  expect(
    provider.emitNativeGenerationDone(op, "response", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 480,
    }),
  ).toBe(true);
  await vi.advanceTimersByTimeAsync(5_001);
  expect(session.nativeOperationId()).toBeNull();
});

it("ends Start when initial context installation throws", async () => {
  const { provider, session } = fixture();
  vi.spyOn(provider, "updateContext").mockImplementation(() => {
    throw new Error("context");
  });
  expect(await session.startNative(provider, true)).toBeNull();
  expect(session.nativeOperationId()).toBeNull();
});

it("does not grant response authority to held, empty or discarded input", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  expect(provider.emitNativeResponse(op, "held")).toBe(false);
  expect(session.nativeRelease(op, 1, 0)).toBe(false);
  expect(provider.emitNativeResponse(op, "empty")).toBe(false);
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
  expect(session.nativeInput(op, 2, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, 2, 479)).toBe(false);
  expect(provider.emitNativeResponse(op, "discarding")).toBe(false);
});

it("does not commit when current context installation fails", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  vi.spyOn(provider, "updateContext").mockImplementation(() => {
    throw new Error("context");
  });
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, 1, 480)).toBe(false);
  expect(provider.nativeCommits).toBe(0);
  expect(provider.emitNativeResponse(op, "late")).toBe(false);
});

it.each([
  "readiness",
  "interruption",
  "End",
  "provider loss",
] as const)("does not restore a turn revoked by %s during context installation", async (revocation) => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  vi.spyOn(provider, "updateContext").mockImplementation(() => {
    if (revocation === "readiness") {
      session.nativeReady(op, false);
      session.nativeReady(op, true);
    }
    if (revocation === "interruption") session.interrupt();
    if (revocation === "End") void session.endNative(op);
    if (revocation === "provider loss") provider.fail();
  });
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, 1, 480)).toBe(false);
  expect(provider.nativeCommits).toBe(0);
  expect(provider.emitNativeResponse(op, "revoked")).toBe(false);
});

it.each([
  "readiness",
  "interruption",
] as const)("discards %s-revoked release input before admitting the next turn", async (revocation) => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  const committed: Buffer[] = [];
  const realCommit = provider.commitNativeInput.bind(provider);
  vi.spyOn(provider, "commitNativeInput").mockImplementation(() => {
    committed.push(Buffer.concat(provider.nativeInput));
    realCommit();
  });
  let finishDiscard!: () => void;
  const realDiscard = provider.discardNativeInput.bind(provider);
  vi.spyOn(provider, "discardNativeInput").mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finishDiscard = () => {
          realDiscard();
          resolve();
        };
      }),
  );
  let revoke = true;
  vi.spyOn(provider, "updateContext").mockImplementation(() => {
    if (!revoke) return;
    revoke = false;
    if (revocation === "readiness") {
      session.nativeReady(op, false);
      session.nativeReady(op, true);
    } else {
      session.interrupt();
    }
  });
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(2, 1))).toBe(true);
  expect(session.nativeRelease(op, 1, 1)).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  expect(committed).toEqual([]);
  finishDiscard();
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
  expect(session.nativeInput(op, 2, 0, Buffer.alloc(2, 2))).toBe(true);
  expect(session.nativeRelease(op, 2, 1)).toBe(true);
  expect(committed).toEqual([Buffer.alloc(2, 2)]);
});

it("ends a context-revoked operation when staged input discard fails", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  let rejectDiscard!: (error: Error) => void;
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  vi.spyOn(native, "discardNativeInput").mockReturnValue(
    new Promise<void>((_, reject) => {
      rejectDiscard = reject;
    }),
  );
  let finishCleanup!: () => void;
  const realDisconnect = provider.disconnect.bind(provider);
  vi.spyOn(provider, "disconnect").mockReturnValue(
    new Promise<void>((resolve) => {
      finishCleanup = () => {
        void realDisconnect().then(resolve);
      };
    }),
  );
  vi.spyOn(provider, "updateContext").mockImplementation(() => {
    session.nativeReady(op, false);
    session.nativeReady(op, true);
  });
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(2, 1))).toBe(true);
  expect(session.nativeRelease(op, 1, 1)).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  rejectDiscard(new Error("discard failed"));
  await vi.waitFor(() => expect(session.nativeOperationId()).toBeNull());
  expect(await session.startNative(provider, true)).toBeNull();
  finishCleanup();
});

it.each([
  "End",
  "provider loss",
] as const)("does not publish Start revoked by %s during initial context installation", async (revocation) => {
  const { provider, session } = fixture();
  vi.spyOn(provider, "updateContext").mockImplementation(() => {
    if (revocation === "End") void session.endNative(null);
    else provider.fail();
  });
  expect(await session.startNative(provider, true)).toBeNull();
  expect(session.nativeOperationId()).toBeNull();
});

it("cleans up Start when initial context throws after synchronous End", async () => {
  const { provider, session } = fixture();
  vi.spyOn(provider, "updateContext").mockImplementation(() => {
    void session.endNative(null);
    throw new Error("context");
  });
  expect(await session.startNative(provider, true)).toBeNull();
  await vi.waitFor(() => expect(provider.getStatus().state).toBe("idle"));
});

it("ignores duplicate output completion after exact playback while generation is pending", async () => {
  const { provider, session, outputDone } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 1)).toBe(true);
  expect(session.nativePlayback(op, 1, 1, "complete")).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 1)).toBe(false);
  expect(outputDone).toHaveBeenCalledExactlyOnceWith(op, 1, 1);
  expect(session.nativeOperationId()).toBe(op);
  expect(
    provider.emitNativeGenerationDone(op, "response", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 1,
    }),
  ).toBe(true);
});

it("keeps an admitted Core result deliverable after duplicate played output completion", async () => {
  let settle!: (response: InternalToolResponse) => void;
  const send = vi.fn(
    (
      _intent: Intent,
      _args: Record<string, unknown>,
      hooks?: DispatchAuthority,
    ) => {
      hooks?.onSent("tool-trace");
      return new Promise<InternalToolResponse>((resolve) => {
        settle = resolve;
      });
    },
  );
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  const result = provider.proposeNative({
    operationId: op,
    responseId: "response",
    callId: "tool-call",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  await Promise.resolve();
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 1)).toBe(true);
  expect(session.nativePlayback(op, 1, 1, "complete")).toBe(true);
  expect(
    provider.emitNativeGenerationDone(op, "response", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 1,
    }),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 1)).toBe(false);
  expect(session.nativeOperationId()).toBe(op);
  settle({ version: CONTRACT_VERSION, executed: true, trace_id: "tool-trace" });
  expect((await result)?.continueResponse).toBe(true);
  expect(provider.emitNativeResponse(op, "continued")).toBe(true);
});

it("fails closed when output completion observation throws", async () => {
  const provider = new DeterministicProvider(true);
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeAudio: () => true,
      nativeOutputDone: () => {
        throw new Error("observer");
      },
    },
  );
  sessions.push(session);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 1)).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
});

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

it("keeps the first cleanup owner when End precedes pending connect setup", async () => {
  const { provider, session } = fixture();
  let finishDisconnect!: () => void;
  const realDisconnect = provider.disconnect.bind(provider);
  const disconnect = vi
    .spyOn(provider, "disconnect")
    .mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          finishDisconnect = () => {
            void realDisconnect().then(resolve);
          };
        }),
    )
    .mockImplementation(realDisconnect);
  const pending = session.startNative(provider, true);
  const ending = session.endNative(null);
  expect(await pending).toBeNull();
  expect(disconnect).toHaveBeenCalledTimes(1);
  expect(await session.startNative(provider, true)).toBeNull();
  finishDisconnect();
  expect(await ending).toBe(true);
});

it("starts cancellation before a pending connect settles and quarantines late allocation", async () => {
  const { provider, session } = fixture();
  const realConnect = provider.connect.bind(provider);
  let finishConnect!: () => void;
  vi.spyOn(provider, "connect").mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finishConnect = () => {
          void realConnect().then(resolve);
        };
      }),
  );
  const disconnect = vi.spyOn(provider, "disconnect");
  const pending = session.startNative(provider, true);
  await Promise.resolve();
  expect(await session.endNative(null)).toBe(true);
  expect(disconnect).toHaveBeenCalledTimes(1);
  expect(await session.startNative(provider, true)).toBeNull();
  finishConnect();
  expect(await pending).toBeNull();
  await vi.waitFor(() => expect(disconnect).toHaveBeenCalledTimes(2));
  await vi.waitFor(() => expect(provider.getStatus().state).toBe("idle"));
  vi.mocked(provider.connect).mockRestore();
  expect(await session.startNative(provider, true)).toMatch(/^[0-9a-f]{32}$/);
});

it("cleans a late connect even when the first disconnect acknowledgement stalls", async () => {
  const { provider, session } = fixture();
  const realConnect = provider.connect.bind(provider);
  const realDisconnect = provider.disconnect.bind(provider);
  let finishConnect!: () => void;
  let finishFirstDisconnect!: () => void;
  vi.spyOn(provider, "connect").mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finishConnect = () => {
          void realConnect().then(resolve);
        };
      }),
  );
  const disconnect = vi
    .spyOn(provider, "disconnect")
    .mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          finishFirstDisconnect = resolve;
        }),
    )
    .mockImplementation(realDisconnect);
  const pending = session.startNative(provider, true);
  await Promise.resolve();
  expect(await session.endNative(null)).toBe(true);
  expect(disconnect).toHaveBeenCalledTimes(1);
  finishConnect();
  expect(await pending).toBeNull();
  await vi.waitFor(() => expect(disconnect).toHaveBeenCalledTimes(2));
  expect(await session.startNative(provider, true)).toBeNull();
  finishFirstDisconnect();
  await vi.waitFor(() => expect(provider.getStatus().state).toBe("idle"));
});

it("reports expired input identity after revocation and discards despite observer failure", async () => {
  vi.useFakeTimers();
  const provider = new DeterministicProvider(true);
  let session!: ConversationSession;
  let releaseAfterAbort: boolean | null = null;
  const aborted = vi.fn((id: string, utterance: number) => {
    releaseAfterAbort = session.nativeRelease(id, utterance, 480);
    throw new Error("observer");
  });
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeInputAborted: aborted },
  );
  sessions.push(session);
  const op = await start(session, provider);
  const discard = vi.spyOn(provider, "discardNativeInput");
  expect(session.nativePress(op, 4)).toBe(true);
  expect(session.nativeInput(op, 4, 0, Buffer.alloc(960))).toBe(true);
  await vi.advanceTimersByTimeAsync(20_001);
  expect(aborted).toHaveBeenCalledExactlyOnceWith(op, 4, "INPUT_TIMEOUT");
  expect(releaseAfterAbort).toBe(false);
  expect(discard).toHaveBeenCalledTimes(1);
  expect(provider.nativeInput).toHaveLength(0);
  expect(provider.nativeCommits).toBe(0);
});

it("retains deferred input discard before a reentrant End can admit Start", async () => {
  const provider = new DeterministicProvider(true);
  let session!: ConversationSession;
  let op!: string;
  let ending!: Promise<boolean>;
  let finishDiscard!: () => void;
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  const discard = vi.spyOn(native, "discardNativeInput").mockReturnValue(
    new Promise<void>((resolve) => {
      finishDiscard = resolve;
    }),
  );
  const sessionObserver = {
    nativeInputAborted: () => {
      ending = session.endNative(op);
    },
  };
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    sessionObserver,
  );
  sessions.push(session);
  op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(2))).toBe(true);
  expect(session.nativeAbortInput(op, 1)).toBe(true);
  expect(discard).toHaveBeenCalledTimes(1);
  expect(await session.startNative(provider, true)).toBeNull();
  finishDiscard();
  expect(await ending).toBe(true);
  await vi.waitFor(async () => {
    expect(await session.startNative(provider, true)).toMatch(/^[0-9a-f]{32}$/);
  });
});

it("retains input retirement before discard synchronously reenters End", async () => {
  const provider = new DeterministicProvider(true);
  let session!: ConversationSession;
  let op!: string;
  let ending!: Promise<boolean>;
  let finishDiscard!: () => void;
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  vi.spyOn(native, "discardNativeInput").mockImplementation(() => {
    ending = session.endNative(op);
    return new Promise<void>((resolve) => {
      finishDiscard = resolve;
    });
  });
  session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeInput(op, 1, 0, Buffer.alloc(2))).toBe(true);
  expect(session.nativeAbortInput(op, 1)).toBe(true);
  expect(await session.startNative(provider, true)).toBeNull();
  finishDiscard();
  expect(await ending).toBe(true);
});

it("rejects stale identified abort without touching a newer utterance", async () => {
  const provider = new DeterministicProvider(true);
  const aborted = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeInputAborted: aborted },
  );
  sessions.push(session);
  const op = await start(session, provider);
  expect(session.nativePress(op, 3)).toBe(true);
  expect(session.nativeRelease(op, 3, 0)).toBe(false);
  await vi.waitFor(() => expect(session.nativePress(op, 4)).toBe(true));
  expect(session.nativeInput(op, 4, 0, Buffer.alloc(2))).toBe(true);
  expect(session.nativeAbortInput(op, 3)).toBe(false);
  expect(session.nativeAbortInput("0".repeat(32), 4)).toBe(false);
  expect(session.nativeAbortInput(op, 4)).toBe(true);
  expect(session.nativeAbortInput(op, 4)).toBe(false);
  expect(aborted).toHaveBeenCalledExactlyOnceWith(op, 4, "INPUT_ABORTED");
  expect(provider.nativeCommits).toBe(0);
  expect(provider.nativeInput).toHaveLength(0);
});

it("retires unplayed output and operation before reentrant observers on provider loss", async () => {
  const provider = new DeterministicProvider(true);
  let op!: string;
  let lateAudioAccepted: boolean | null = null;
  let operationDuringEnd: string | null = null;
  let lateResponseAccepted: boolean | null = null;
  const outputAbort = vi.fn(() => {
    lateAudioAccepted = provider.emitNativeAudio(
      op,
      "response",
      "item",
      0,
      480,
      Buffer.alloc(2),
    );
    throw new Error("observer");
  });
  const ended = vi.fn(() => {
    operationDuringEnd = session.nativeOperationId();
    lateResponseAccepted = provider.emitNativeResponse(op, "late");
    throw new Error("observer");
  });
  const health = vi.fn(() => {
    throw new Error("observer");
  });
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeAudio: () => true,
      nativeOutputAborted: outputAbort,
      nativeOperationEnded: ended,
      health,
    },
  );
  sessions.push(session);
  op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  const disconnect = vi.spyOn(provider, "disconnect");
  provider.fail();
  expect(session.nativeOperationId()).toBeNull();
  expect(outputAbort).toHaveBeenCalledExactlyOnceWith(op, 1, "PROVIDER_LOST");
  expect(ended).toHaveBeenCalledExactlyOnceWith(op, "PROVIDER_LOST");
  expect(lateAudioAccepted).toBe(false);
  expect(operationDuringEnd).toBeNull();
  expect(lateResponseAccepted).toBe(false);
  expect(health).toHaveBeenCalledWith(false, "PROVIDER_LOST");
  await vi.waitFor(() => expect(disconnect).toHaveBeenCalledTimes(1));
});

it("reports backlog retirement without claiming output completion or restoring tools", async () => {
  vi.useFakeTimers();
  const provider = new DeterministicProvider(true);
  let op!: string;
  let lateDoneAccepted: boolean | null = null;
  const abort = vi.fn(() => {
    lateDoneAccepted = provider.emitNativeOutputDone(op, "response", 480);
  });
  const done = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeAudio: () => true,
      nativeOutputDone: done,
      nativeOutputAborted: abort,
    },
  );
  sessions.push(session);
  op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  await vi.advanceTimersByTimeAsync(5_001);
  expect(abort).toHaveBeenCalledExactlyOnceWith(op, 1, "OUTPUT_TIMEOUT");
  expect(lateDoneAccepted).toBe(false);
  expect(done).not.toHaveBeenCalled();
  expect(
    await provider.proposeNative({
      operationId: op,
      responseId: "response",
      callId: "late",
      name: "execute_comm",
      arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
    }),
  ).toBeNull();
});

it("reports invalid output count as the retirement cause", async () => {
  const provider = new DeterministicProvider(true);
  const abort = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeAudio: () => true,
      nativeOutputAborted: abort,
    },
  );
  sessions.push(session);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 2)).toBe(false);
  expect(abort).toHaveBeenCalledExactlyOnceWith(op, 1, "OUTPUT_COUNT_MISMATCH");
});

it("does not report abort for exact completed output or empty input", async () => {
  const provider = new DeterministicProvider(true);
  const inputAbort = vi.fn();
  const outputAbort = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeAudio: () => true,
      nativeInputAborted: inputAbort,
      nativeOutputAborted: outputAbort,
    },
  );
  sessions.push(session);
  const op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeRelease(op, 1, 0)).toBe(false);
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
  expect(session.nativeInput(op, 2, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, 2, 480)).toBe(true);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "response", 1)).toBe(true);
  expect(
    provider.emitNativeGenerationDone(op, "response", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 1,
    }),
  ).toBe(true);
  expect(session.nativePlayback(op, 1, 1, "complete")).toBe(true);
  expect(inputAbort).not.toHaveBeenCalled();
  expect(outputAbort).not.toHaveBeenCalled();
});

it("holds fresh Start until ended response retirement is confirmed", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  let finishCancel!: () => void;
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  vi.spyOn(native, "cancelNativeResponse").mockReturnValue(
    new Promise<void>((resolve) => {
      finishCancel = resolve;
    }),
  );
  const ending = session.endNative(op);
  expect(await session.startNative(provider, true)).toBeNull();
  finishCancel();
  expect(await ending).toBe(true);
  await vi.waitFor(async () => {
    expect(await session.startNative(provider, true)).toMatch(/^[0-9a-f]{32}$/);
  });
});

it("holds fresh Start when an output observer ends an in-flight retirement", async () => {
  const provider = new DeterministicProvider(true);
  let session!: ConversationSession;
  let op!: string;
  let ending!: Promise<boolean>;
  let finishCancel!: () => void;
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  vi.spyOn(native, "cancelNativeResponse").mockReturnValue(
    new Promise<void>((resolve) => {
      finishCancel = resolve;
    }),
  );
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      nativeAudio: () => true,
      nativeOutputAborted: () => {
        ending = session.endNative(op);
      },
    },
  );
  sessions.push(session);
  op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(session.nativePlayback(op, 1, 0, "aborted")).toBe(true);
  expect(await session.startNative(provider, true)).toBeNull();
  finishCancel();
  expect(await ending).toBe(true);
  await vi.waitFor(async () => {
    expect(await session.startNative(provider, true)).toMatch(/^[0-9a-f]{32}$/);
  });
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
  commit(session, op);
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

it("forgets retained outcomes across a fresh Rio session instance", async () => {
  const { provider, session } = fixture(async (_intent, _args, hooks) => {
    hooks?.onSent("trace-before-restart");
    return {
      version: CONTRACT_VERSION,
      executed: true,
      trace_id: "trace-before-restart",
    };
  });
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response-before-restart")).toBe(true);
  await provider.proposeNative({
    operationId: op,
    responseId: "response-before-restart",
    callId: "before-restart",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL", recipient: "Texaco" },
  });
  expect(session.nativeOutcomes(op)).toMatchObject({
    status: "retained",
    records: [{ trace_id: "trace-before-restart", result: "executed" }],
  });
  await session.close();
  const restarted = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(restarted);
  expect(restarted.nativeOutcomes(op)).toEqual({
    status: "not_retained",
    records: [],
  });
});

it("bounds output and refuses impossible played cursors", async () => {
  const { provider, session, output } = fixture();
  const op = await start(session, provider);
  commit(session, op);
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
  commit(session, op);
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
  commit(session, op);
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
  commit(session, op);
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
  commit(session, op);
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
  commit(session, op);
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
  commit(session, op);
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
  expect(session.nativePress(op, 2)).toBe(false);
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
  commit(session, op);
  expect(provider.emitNativeResponse(op, "retired")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "retired", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  expect(session.nativePlayback(op, 1, 240, "aborted")).toBe(true);
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
  expect(session.nativeRelease(op, 2, 0)).toBe(false);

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

it("rejects completed response identity reuse after a renewed committed turn", async () => {
  const { provider, session, output, send } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "completed")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "completed", "item", 0, 0, Buffer.alloc(2)),
  ).toBe(true);
  expect(provider.emitNativeOutputDone(op, "completed", 1)).toBe(true);
  expect(
    provider.emitNativeGenerationDone(op, "completed", {
      itemId: "item",
      contentIndex: 0,
      finalSamples: 1,
    }),
  ).toBe(true);
  expect(session.nativePlayback(op, 1, 1, "complete")).toBe(true);
  commit(session, op, 2);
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
  expect(provider.emitNativeResponse(op, "fresh")).toBe(true);
  expect(output).toHaveBeenCalledTimes(1);
  expect(send).not.toHaveBeenCalled();
});

it("ends an operation before response identity retention can evict old IDs", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  for (let i = 0; i < 128; i++) {
    const id = `response-${i}`;
    commit(session, op, i + 1);
    expect(provider.emitNativeResponse(op, id)).toBe(true);
    expect(
      provider.emitNativeAudio(op, id, `item-${i}`, 0, 0, Buffer.alloc(2)),
    ).toBe(true);
    expect(provider.emitNativeOutputDone(op, id, 1)).toBe(true);
    expect(
      provider.emitNativeGenerationDone(op, id, {
        itemId: `item-${i}`,
        contentIndex: 0,
        finalSamples: 1,
      }),
    ).toBe(true);
    expect(session.nativePlayback(op, i + 1, 1, "complete")).toBe(true);
  }
  commit(session, op, 129);
  expect(provider.emitNativeResponse(op, "response-128")).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
  let fresh: string | null = null;
  await vi.waitFor(async () => {
    fresh = await session.startNative(provider, true);
    expect(fresh).toMatch(/^[0-9a-f]{32}$/);
  });
  expect(fresh).not.toBe(op);
  if (!fresh) throw new Error("fresh native operation not established");
  commit(session, fresh);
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
  commit(session, op);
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
  expect(session.nativePress(op, 2)).toBe(false);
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
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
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
  expect(await session.startNative(provider, true)).toBeNull();
  finishDiscard();
  await vi.advanceTimersByTimeAsync(0);
  expect(await session.startNative(provider, true)).toBeNull();
  expect(session.nativePress(op, 2)).toBe(false);
});

it.each([
  "cancellation",
  "reconciliation",
] as const)("starts shutdown by the bound and keeps late ended %s success quarantined", async (phase) => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response-one")).toBe(true);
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
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  let settle!: () => void;
  const pending = new Promise<void>((resolve) => {
    settle = resolve;
  });
  const reconcile = vi.spyOn(native, "reconcileNativeHistory");
  if (phase === "cancellation")
    vi.spyOn(native, "cancelNativeResponse").mockReturnValue(pending);
  else
    reconcile.mockImplementation(async () => {
      await pending;
      return true;
    });
  const disconnect = vi.spyOn(provider, "disconnect");
  const ended = session.endNative(op);
  expect(disconnect).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(5_001);
  expect(disconnect).toHaveBeenCalledTimes(1);
  expect(await ended).toBe(true);
  expect(await session.startNative(provider, true)).toBeNull();
  settle();
  await vi.advanceTimersByTimeAsync(0);
  expect(await session.startNative(provider, true)).toBeNull();
  if (phase === "cancellation") expect(reconcile).not.toHaveBeenCalled();
});

it.each([
  "discard",
  "cancellation",
  "reconciliation",
] as const)("keeps ended %s failure quarantined after cleanup confirms", async (phase) => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  if (phase === "discard") {
    expect(session.nativePress(op, 1)).toBe(true);
    vi.spyOn(native, "discardNativeInput").mockRejectedValue(
      new Error("discard failed"),
    );
  } else {
    commit(session, op);
    expect(provider.emitNativeResponse(op, "response-one")).toBe(true);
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
    if (phase === "cancellation")
      vi.spyOn(native, "cancelNativeResponse").mockRejectedValue(
        new Error("cancel failed"),
      );
    else vi.spyOn(native, "reconcileNativeHistory").mockResolvedValue(false);
  }
  expect(await session.endNative(op)).toBe(true);
  expect(await session.startNative(provider, true)).toBeNull();
});

it.each([
  ["rejected cancellation", "CANCEL_FAILED"],
  ["thrown cancellation", "CANCEL_FAILED"],
  ["false reconciliation", "UNRELIABLE_HISTORY"],
  ["rejected reconciliation", "UNRELIABLE_HISTORY"],
] as const)("reports the actual %s cause when retirement ends the operation", async (failure, reason) => {
  const provider = new DeterministicProvider(true);
  const ended = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeAudio: () => true, nativeOperationEnded: ended },
  );
  sessions.push(session);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response")).toBe(true);
  expect(
    provider.emitNativeAudio(op, "response", "item", 0, 0, Buffer.alloc(960)),
  ).toBe(true);
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  if (failure === "rejected cancellation")
    vi.spyOn(native, "cancelNativeResponse").mockRejectedValue(
      new Error("provider private cancellation detail"),
    );
  if (failure === "thrown cancellation")
    vi.spyOn(native, "cancelNativeResponse").mockImplementation(() => {
      throw new Error("provider private cancellation detail");
    });
  if (failure === "false reconciliation")
    vi.spyOn(native, "reconcileNativeHistory").mockResolvedValue(false);
  if (failure === "rejected reconciliation")
    vi.spyOn(native, "reconcileNativeHistory").mockRejectedValue(
      new Error("provider private history detail"),
    );

  expect(session.nativePlayback(op, 1, 0, "aborted")).toBe(true);
  await vi.waitFor(() => expect(session.nativeOperationId()).toBeNull());
  expect(ended).toHaveBeenCalledExactlyOnceWith(op, reason);
  expect(await session.startNative(provider, true)).toBeNull();
});

it("does not extend playback deadline with unchanged progress", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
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
  commit(session, op);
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
  const provider = new DeterministicProvider(true);
  const output = vi.fn(() => true);
  const outputAbort = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeAudio: output, nativeOutputAborted: outputAbort },
  );
  sessions.push(session);
  const op = await start(session, provider);
  commit(session, op);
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
  expect(outputAbort).not.toHaveBeenCalled();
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
  commit(session, op);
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
  commit(session, op);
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

it("rejects Rio transcripts without an active response identity", async () => {
  const provider = new DeterministicProvider(true);
  const nativeTranscript = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeTranscript },
  );
  sessions.push(session);
  const op = await start(session, provider);
  expect(
    provider.emitNativeTranscript(op, null, "rio", "Unsolicited", true),
  ).toBe(false);
  expect(nativeTranscript).not.toHaveBeenCalled();
  expect(provider.emitNativeTranscript(op, null, "pilot", "Texaco", true)).toBe(
    true,
  );
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response-one")).toBe(true);
  expect(
    provider.emitNativeTranscript(op, "response-one", "rio", "Cleared", true),
  ).toBe(true);
  expect(provider.emitNativeGenerationDone(op, "response-one")).toBe(true);
  expect(provider.emitNativeTranscript(op, null, "rio", "Retired", true)).toBe(
    false,
  );
  expect(
    provider.emitNativeTranscript(op, "response-one", "rio", "Stale", true),
  ).toBe(false);
  expect(nativeTranscript).toHaveBeenCalledTimes(2);
  expect(session.nativeOperationId()).toBe(op);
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
  expect(nativeTranscript).toHaveBeenCalledWith(
    op,
    "pilot",
    "Texaco",
    true,
    undefined,
  );
  commit(session, op);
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
  commit(session, op);
  provider.emitNativeResponse(op, "response-one");
  provider.emitNativeAudio(
    op,
    "response-one",
    "item-one",
    0,
    0,
    Buffer.alloc(960),
  );
  expect(session.nativePress(op, 2)).toBe(false);
  expect(session.nativeOperationId()).toBeNull();
});

it("reconciles a verified press cursor before admitting successor input", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  commit(session, op);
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
  expect(session.nativePress(op, 2, 1, 240)).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  await vi.waitFor(() =>
    expect(reconcile).toHaveBeenCalledWith("item-one", 0, 240),
  );
  expect(session.nativePress(op, 2)).toBe(true);
});

it("records required deterministic binding and retirement only at the current completed boundary", async () => {
  const { provider, session } = fixture();
  const op = await start(session, provider);
  expect(Reflect.get(provider, "nativeOperationBindings")).toEqual([op]);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  expect(Reflect.get(provider, "nativeResponseRetirements")).toEqual([]);
  expect(provider.emitNativeGenerationDone(op, "r1")).toBe(true);
  expect(Reflect.get(provider, "nativeResponseRetirements")).toEqual([
    { operationId: op, responseId: "r1" },
  ]);
  await session.endNative(op);
  expect(provider.emitNativeGenerationDone(op, "stale")).toBe(false);
  expect(Reflect.get(provider, "nativeOperationBindings")).toEqual([op]);
  expect(Reflect.get(provider, "nativeResponseRetirements")).toHaveLength(1);
});

it.each([
  "execute_comm",
  "unknown_tool",
])("General rejects %s across interruption, End and recovery without domain dispatch", async (name) => {
  const provider = new DeterministicProvider(true);
  const send = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: send },
    {},
    10_000,
    "general",
  );
  sessions.push(session);
  const op = await start(session, provider);
  expect(provider.configuration).toEqual({
    instructions: GENERAL_CONVERSATION_INSTRUCTIONS,
    tools: [],
    profile: expect.objectContaining({ language: "en", turnMode: "ptt" }),
  });
  commit(session, op);
  expect(provider.emitNativeResponse(op, "r1")).toBe(true);
  const proposal = {
    operationId: op,
    responseId: "r1",
    callId: "c1",
    name,
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  };
  const result = await provider.proposeNative(proposal);
  expect(JSON.parse(result!.output)).toEqual({
    success: false,
    outcome: "rejected",
    reason: "TOOLS_DISABLED",
  });
  expect(await provider.proposeNative(proposal)).toBeNull();
  const pending = provider.proposeNative({ ...proposal, callId: "c2" });
  session.interrupt();
  expect(await pending).toBeNull();
  expect(
    await provider.proposeNative({ ...proposal, callId: "c3" }),
  ).toBeNull();
  await session.endNative(op);
  expect(
    await provider.proposeNative({ ...proposal, callId: "c4" }),
  ).toBeNull();
  const fresh = await start(session, provider);
  expect(fresh).not.toBe(op);
  expect(provider.nativeInput).toEqual([]);
  expect(
    await provider.proposeNative({ ...proposal, callId: "c5" }),
  ).toBeNull();
  commit(session, fresh);
  expect(provider.emitNativeResponse(fresh, "fresh-response")).toBe(true);
  provider.fail();
  expect(
    await provider.proposeNative({
      ...proposal,
      operationId: fresh,
      responseId: "fresh-response",
      callId: "c6",
    }),
  ).toBeNull();
  await session.endNative(null);
  let recovered: string | null = null;
  await vi.waitFor(async () => {
    recovered = await session.startNative(provider, true);
    expect(recovered).not.toBeNull();
  });
  expect(recovered).not.toBe(fresh);
  expect(provider.nativeInput).toEqual([]);
  expect(send).not.toHaveBeenCalled();
  expect(session.nativeOutcomes(op).records).toEqual([]);
});

async function completedPlaybackBeforeGeneration() {
  const f = fixture();
  const op = await start(f.session, f.provider);
  commit(f.session, op);
  expect(f.provider.emitNativeResponse(op, "response-one")).toBe(true);
  expect(
    f.provider.emitNativeAudio(
      op,
      "response-one",
      "item-one",
      0,
      0,
      Buffer.alloc(960),
    ),
  ).toBe(true);
  expect(f.provider.emitNativeOutputDone(op, "response-one", 480)).toBe(true);
  expect(f.session.nativePlayback(op, 1, 480, "complete")).toBe(true);
  return { ...f, op };
}

it.each([
  "cancellation",
  "reconciliation",
] as const)("retains completed playback through pending %s without duplicate cursor delivery", async (phase) => {
  const { session, provider, op } = await completedPlaybackBeforeGeneration();
  let settle!: () => void;
  const pending = new Promise<void>((resolve) => {
    settle = resolve;
  });
  const native = provider.native;
  if (!native) throw new Error("fixture native adapter missing");
  const cancel = vi.spyOn(native, "cancelNativeResponse");
  const reconcile = vi.spyOn(native, "reconcileNativeHistory");
  if (phase === "cancellation") cancel.mockReturnValue(pending);
  else
    reconcile.mockImplementation(async () => {
      await pending;
      return true;
    });
  session.interrupt();
  session.interrupt();
  expect(cancel).toHaveBeenCalledTimes(1);
  expect(session.nativePress(op, 2)).toBe(false);
  if (phase === "reconciliation")
    await vi.waitFor(() =>
      expect(reconcile).toHaveBeenCalledWith("item-one", 0, 480),
    );
  else expect(reconcile).not.toHaveBeenCalled();
  // End cannot release a fresh operation until the same retirement settles.
  const ending = session.endNative(op);
  expect(await session.startNative(provider, true)).toBeNull();
  settle();
  expect(await ending).toBe(true);
  await vi.waitFor(() => expect(reconcile).toHaveBeenCalledTimes(1));
  expect(reconcile).toHaveBeenCalledWith("item-one", 0, 480);
  let fresh: string | null = null;
  await vi.waitFor(async () => {
    fresh = await session.startNative(provider, true);
    expect(fresh).toBeTruthy();
  });
  if (!fresh) throw new Error("fixture fresh operation missing");
  expect(fresh).not.toBe(op);
  expect(
    provider.emitNativeGenerationDone(op, "response-one", {
      itemId: "item-one",
      contentIndex: 0,
      finalSamples: 480,
    }),
  ).toBe(false);
  expect(session.nativePress(fresh, 1)).toBe(true);
  expect(reconcile).toHaveBeenCalledTimes(1);
});

it("keeps completed-playback history failure revoked", async () => {
  const { session, provider, op } = await completedPlaybackBeforeGeneration();
  const reconcile = vi
    .spyOn(provider, "reconcileNativeHistory")
    .mockResolvedValue(false);
  session.interrupt();
  await vi.waitFor(() => expect(session.nativeOperationId()).toBeNull());
  expect(reconcile).toHaveBeenCalledExactlyOnceWith("item-one", 0, 480);
  expect(session.nativePress(op, 2)).toBe(false);
  expect(await session.startNative(provider, true)).toBeNull();
});

it("does not reuse completed playback in a later response with no audio history", async () => {
  const { session, provider, op } = await completedPlaybackBeforeGeneration();
  expect(
    provider.emitNativeGenerationDone(op, "response-one", {
      itemId: "item-one",
      contentIndex: 0,
      finalSamples: 480,
    }),
  ).toBe(true);
  commit(session, op, 2);
  expect(provider.emitNativeResponse(op, "response-two")).toBe(true);
  const reconcile = vi.spyOn(provider, "reconcileNativeHistory");
  session.interrupt();
  await vi.waitFor(() => expect(session.nativePress(op, 3)).toBe(true));
  expect(reconcile).not.toHaveBeenCalled();
});

it("keeps late exact cleanup confirmation quarantined after End's existing deadline", async () => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  const op = await start(session, provider);
  let finish!: () => void;
  const disconnect = vi.spyOn(provider, "disconnect").mockReturnValue(
    new Promise<void>((resolve) => {
      finish = resolve;
    }),
  );
  const ending = session.endNative(op);
  await vi.advanceTimersByTimeAsync(4_000);
  expect(session.nativeOperationId()).toBeNull();
  expect(await session.endNative(op)).toBe(false);
  expect(disconnect).toHaveBeenCalledTimes(1);
  await vi.advanceTimersByTimeAsync(1_001);
  expect(await ending).toBe(false);
  finish();
  await vi.advanceTimersByTimeAsync(0);
  expect(await session.startNative(provider, true)).toBeNull();
});

it("retires a prepared empty turn before reusing the native operation", async () => {
  const { provider, session } = fixture();
  const native = provider.native!;
  let prepared:
    | Parameters<NonNullable<typeof native.prepareNativeTurn>>[0]
    | null = null;
  native.prepareNativeTurn = vi.fn((turn) => {
    if (prepared) throw new Error("EXISTING_TRANSCRIPTION_TURN");
    prepared = turn;
  });
  let finishDiscard!: () => void;
  const discard = vi.spyOn(native, "discardNativeInput").mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finishDiscard = () => {
          prepared = null;
          resolve();
        };
      }),
  );
  const op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  const first = prepared!;
  expect(session.nativeRelease(op, 1, 0)).toBe(false);
  expect(provider.nativeCommits).toBe(0);
  expect(provider.emitNativeResponse(op, "empty-late")).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  expect(session.nativeOperationId()).toBe(op);
  expect(native.prepareNativeTurn).toHaveBeenCalledTimes(1);
  expect(discard).toHaveBeenCalledOnce();
  finishDiscard();
  await vi.waitFor(() => expect(session.nativePress(op, 2)).toBe(true));
  expect(session.nativeOperationId()).toBe(op);
  expect(prepared).toMatchObject({ operationId: op, utteranceId: 2 });
  expect(prepared!.authorityEpoch).toBeGreaterThan(first.authorityEpoch);
  expect(session.nativeInput(op, 2, 0, Buffer.alloc(960))).toBe(true);
  expect(session.nativeRelease(op, 2, 480)).toBe(true);
  expect(provider.nativeCommits).toBe(1);
  expect(provider.emitNativeResponse(op, "next-valid")).toBe(true);
});

it.each([
  "reject",
  "timeout",
] as const)("ends empty-input retirement safely on discard %s", async (outcome) => {
  vi.useFakeTimers();
  const { provider, session } = fixture();
  vi.spyOn(provider.native!, "discardNativeInput").mockImplementation(() =>
    outcome === "reject"
      ? Promise.reject(new Error("discard failed"))
      : new Promise<void>(() => {}),
  );
  const op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeRelease(op, 1, 0)).toBe(false);
  expect(session.nativePress(op, 2)).toBe(false);
  await vi.advanceTimersByTimeAsync(outcome === "timeout" ? 5001 : 0);
  expect(session.nativeOperationId()).toBeNull();
  expect(provider.nativeCommits).toBe(0);
  expect(provider.emitNativeResponse(op, "empty-late")).toBe(false);
});

it("keeps empty-input retirement owned while End waits for discard", async () => {
  const { provider, session } = fixture();
  let finishDiscard!: () => void;
  vi.spyOn(provider.native!, "discardNativeInput").mockReturnValue(
    new Promise<void>((resolve) => {
      finishDiscard = resolve;
    }),
  );
  const op = await start(session, provider);
  expect(session.nativePress(op, 1)).toBe(true);
  expect(session.nativeRelease(op, 1, 0)).toBe(false);
  const ended = session.endNative(op);
  expect(session.nativeOperationId()).toBeNull();
  expect(await session.startNative(provider, true)).toBeNull();
  finishDiscard();
  await ended;
  await vi.waitFor(() => expect(provider.getStatus().state).toBe("idle"));
  expect(session.nativePress(op, 2)).toBe(false);
  expect(provider.emitNativeResponse(op, "ended-empty")).toBe(false);
});

it.each([
  "training",
  "general",
  "dcs",
] as const)("admits refined roles only for bound Training (%s)", async (mode) => {
  const provider = new DeterministicProvider(true);
  const nativeTranscript = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeTranscript },
    10000,
    mode,
  );
  sessions.push(session);
  const op = await start(session, provider);
  commit(session, op);
  expect(provider.emitNativeResponse(op, "response-role")).toBe(true);
  expect(
    provider.emitNativeTranscript(
      op,
      "response-role",
      "rio",
      "Cleared",
      true,
      "tower",
    ),
  ).toBe(mode === "training");
  if (mode === "training") {
    expect(nativeTranscript).toHaveBeenCalledWith(
      op,
      "rio",
      "Cleared",
      true,
      "tower",
    );
    expect(
      provider.emitNativeTranscript(
        "stale",
        "response-role",
        "rio",
        "Stale",
        true,
        "instructor",
      ),
    ).toBe(false);
    expect(nativeTranscript).toHaveBeenCalledTimes(1);
  } else {
    expect(nativeTranscript).not.toHaveBeenCalled();
    expect(session.nativeOperationId()).toBeNull();
  }
});

it.each([
  "queued",
  "COMMAND_QUEUE_FULL",
  "COMMAND_QUEUE_CLOSED",
] as const)("preserves admission outcome in provider and native records: %s", async (admission) => {
  const queued = admission === "queued";
  const send = vi.fn(
    async (
      _intent: Intent,
      _payload?: Record<string, unknown>,
      authority?: DispatchAuthority,
    ): Promise<InternalToolResponse> => {
      authority?.onSent?.("admission-trace");
      return {
        version: CONTRACT_VERSION,
        executed: queued,
        outcome: queued ? "queued" : "blocked",
        blocked_reason: queued ? null : admission,
        trace_id: "admission-trace",
      };
    },
  );
  const { provider, session } = fixture(send);
  const op = await start(session, provider);
  commit(session, op);
  provider.emitNativeResponse(op, "admission-response");
  const result = await provider.proposeNative({
    operationId: op,
    responseId: "admission-response",
    callId: "admission-call",
    name: "execute_comm",
    arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL" },
  });
  expect(JSON.parse(result!.output)).toMatchObject({
    success: queued,
    outcome: queued ? "queued" : "rejected",
    trace_id: "admission-trace",
  });
  const snapshot = session.nativeOutcomes(op);
  expect(snapshot.records).toMatchObject([
    {
      result: queued ? "queued" : "rejected",
      reason: queued ? "QUEUED" : admission,
    },
  ]);
  expect(() =>
    encodeNativeClient("server", {
      type: "outcomes_snapshot",
      request_id: 1,
      operation_id: op,
      retention: snapshot.status,
      records: snapshot.records,
    }),
  ).not.toThrow();
  expect(send).toHaveBeenCalledTimes(1);
});
