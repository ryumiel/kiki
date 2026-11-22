import { afterEach, describe, expect, it, vi } from "vitest";
import type { ContextSnapshot } from "../contracts/generated-types";
import { CONTRACT_VERSION } from "../contracts/index";
import type { InternalToolResponse } from "../coordinator/coordinator";
import { createToolSchemaValidator } from "../validation/tool-schema";
import { DeterministicProvider } from "./deterministic";
import { CONVERSATION_INSTRUCTIONS, INITIAL_AIRBRIDGE_PROFILE } from "./policy";
import { ConversationSession } from "./session";
import { CONVERSATION_TOOLS } from "./tools";

const proposal = (callId = "call-1") => ({
  callId,
  name: "execute_comm",
  arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL", recipient: "Texaco" },
});
const success = {
  version: CONTRACT_VERSION,
  executed: true,
  trace_id: "core-trace",
};
const sessions: ConversationSession[] = [];

it("fences HTTP-first history seat evidence before continuation and suppresses old compact context until SSE catches up", async () => {
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  let snap = lifecycle();
  let text = "OLD_PILOT_TRAFFIC";
  const stateSource = vi.fn(() => text);
  const query = vi.fn(
    async (request: import("../contracts/generated-types").QueryRequest) => ({
      version: 1 as const,
      call_id: request.call_id,
      binding: lifecycle(2).binding,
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
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10000,
    "dcs",
    stateSource,
    () => snap.binding,
    { transport: { query }, snapshot: () => snap },
  );
  sessions.push(session);
  session.updateLifecycle(snap);
  await session.replace(provider);
  session.submitText("history?");
  expect(stateSource).toHaveBeenCalledOnce();
  expect(
    await provider.propose({
      callId: "history",
      name: "query_radio_history",
      arguments: {},
    }),
  ).toBeNull();
  session.submitText("again before stream catches up");
  expect(provider.context?.state).toContain("waiting for a fresh binding");
  expect(provider.context?.state).not.toContain("OLD_PILOT_TRAFFIC");
  session.updateLifecycle(snap); // old cached telemetry cannot release rejection
  session.submitText("still waiting");
  expect(stateSource).toHaveBeenCalledOnce();
  expect(provider.context?.binding).toBeNull();
  snap = lifecycle(2);
  text = "FRESH_SEAT_2";
  session.updateLifecycle(snap);
  session.submitText("fresh question");
  expect(provider.context?.binding).toEqual(snap.binding);
  expect(provider.context?.state).toBe("FRESH_SEAT_2");
  expect(stateSource).toHaveBeenCalledTimes(2);
});

it("radio history shares cockpit admission/cache, defaults current scope and preserves explicit filters", async () => {
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  const snap = lifecycle();
  const query = vi.fn(
    async (request: import("../contracts/generated-types").QueryRequest) => ({
      version: 1 as const,
      call_id: request.call_id,
      binding: snap.binding,
      observation_id: "core:1",
      status: "no_match" as const,
      error: null,
      data:
        request.query.kind === "radio"
          ? {
              kind: "radio" as const,
              core_instance_id: "core",
              records: [],
              high_watermark: 1,
              oldest_retained_sequence: null,
              evaluated_mono_ms: 10,
              coverage: [],
            }
          : null,
      limitations: [],
      omitted_count: 0,
      next_cursor: null,
    }),
  );
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10000,
    "dcs",
    () => "captured state",
    () => snap.binding,
    { transport: { query }, snapshot: () => snap },
  );
  sessions.push(session);
  session.updateLifecycle(snap);
  await session.replace(provider);
  session.submitText("last traffic?");
  expect(
    provider.configuration?.tools.some((t) => t.name === "query_radio_history"),
  ).toBe(true);
  const radio = { callId: "radio", name: "query_radio_history", arguments: {} };
  const first = await provider.propose(radio);
  expect(query.mock.calls[0][0].query).toEqual({
    kind: "radio",
    scope: { current: true },
    sender_id: null,
    receiver_id: null,
    after_sequence: null,
    before_sequence: null,
    cursor: null,
  });
  expect(first?.output).toContain("No match does not mean no transmission");
  expect(await provider.propose(radio)).toEqual(first);
  const filters = {
    scope: { mission_id: "earlier-mission" },
    sender_id: "vaicom:10",
    receiver_id: "vaicom:20",
    after_sequence: 2,
    before_sequence: 30,
    cursor: "pinned",
  };
  await provider.propose({ ...radio, callId: "filtered", arguments: filters });
  expect(query.mock.calls[1][0].query).toEqual({ kind: "radio", ...filters });
  const invalid = await provider.propose({
    ...radio,
    callId: "invalid",
    arguments: { order: "ascending" },
  });
  expect(JSON.parse(invalid!.output).error).toBe("invalid_request");
  const fourth = await provider.propose({
    callId: "cockpit",
    name: "query_cockpit",
    arguments: { select: { systems: ["radar"] } },
  });
  expect(JSON.parse(fourth!.output).error).toBe("budget_exceeded");
  expect(query).toHaveBeenCalledTimes(2);
});

it.each([
  "seat",
  "mission",
])("cancels radio history during observed %s changes without accepting late results", async (change) => {
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  let snap = lifecycle();
  let complete!: (
    value: import("../contracts/generated-types").QueryResult,
  ) => void;
  const query = vi.fn(
    () =>
      new Promise<import("../contracts/generated-types").QueryResult>(
        (resolve) => {
          complete = resolve;
        },
      ),
  );
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10000,
    "dcs",
    undefined,
    () => snap.binding,
    { transport: { query }, snapshot: () => snap },
  );
  sessions.push(session);
  session.updateLifecycle(snap);
  await session.replace(provider);
  session.submitText("traffic?");
  const pending = provider.propose({
    callId: "history",
    name: "query_radio_history",
    arguments: {},
  });
  await Promise.resolve();
  const old = snap;
  snap = lifecycle(2, change === "mission" ? 2 : 1);
  session.updateLifecycle(snap);
  expect(await pending).toBeNull();
  complete({
    version: 1,
    call_id: "history",
    binding: old.binding,
    observation_id: "old",
    status: "no_match",
    error: null,
    data: null,
    limitations: [],
    omitted_count: 0,
    next_cursor: null,
  });
  expect(await pending).toBeNull();
});

it.each([
  "source",
  "profile",
])("withdraws a delayed cockpit result after same-binding %s change before caching", async (change) => {
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  let snap = lifecycle();
  snap.aircraft = { id: "F-14B", profile_revision: "profile" };
  snap.sources = [{ source_id: "dcs_bios", connected: true, stale: false }];
  let complete!: (
    value: import("../contracts/generated-types").QueryResult,
  ) => void;
  const query = vi.fn(
    () =>
      new Promise<import("../contracts/generated-types").QueryResult>(
        (resolve) => {
          complete = resolve;
        },
      ),
  );
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10000,
    "dcs",
    undefined,
    () => snap.binding,
    { transport: { query }, snapshot: () => snap },
  );
  sessions.push(session);
  session.updateLifecycle(snap);
  await session.replace(provider);
  session.submitText("generator?");
  const proposal = {
    callId: "delayed",
    name: "query_cockpit",
    arguments: { select: { systems: ["electrical"] } },
  };
  const pending = provider.propose(proposal);
  await Promise.resolve();
  snap = structuredClone(snap);
  if (change === "source") snap.sources[0].connected = false;
  else snap.aircraft!.profile_revision = "replacement";
  session.updateLifecycle(snap);
  complete({
    version: 1,
    call_id: "delayed",
    binding: snap.binding,
    observation_id: "core:1",
    status: "ok",
    error: null,
    data: {
      kind: "cockpit",
      aircraft_id: "F-14B",
      profile_revision: "profile",
      candidates: [],
      readings: [
        {
          id: "LAMP",
          output_index: 0,
          label: "Lamp",
          unit: null,
          value: true,
          quality: "available",
        },
      ],
    },
    limitations: [],
    omitted_count: 0,
    next_cursor: null,
  });
  const first = await pending;
  expect(JSON.parse(first!.output).data).toBeNull();
  expect(JSON.parse(first!.output).status).toBe(
    change === "source" ? "unavailable" : "error",
  );
  expect(await provider.propose(proposal)).toEqual(first);
  expect(query).toHaveBeenCalledOnce();
});

it("discovers read-only tools after provider startup and withdraws them without version-1 context", async () => {
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  let snap: ContextSnapshot | null = null;
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10000,
    "dcs",
    undefined,
    () => snap?.binding,
    { transport: { query: vi.fn() }, snapshot: () => snap },
  );
  sessions.push(session);
  await session.replace(provider);
  expect(
    provider.configuration?.tools.some((t) => t.name === "query_cockpit"),
  ).toBe(false);
  snap = lifecycle();
  session.updateLifecycle(snap);
  session.submitText("cockpit?");
  expect(
    provider.context?.readOnlyTools?.some((t) => t.name === "query_cockpit"),
  ).toBe(true);
  snap = null;
  session.updateLifecycle(null);
  session.submitText("status?");
  expect(provider.context?.readOnlyTools).toEqual([]);
});

it("read-only calls stay separate from actions, retain duplicates and refresh later turns", async () => {
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  const snap = lifecycle();
  snap.aircraft = { id: "F-14B", profile_revision: "profile" };
  let observation = 1;
  const query = vi.fn(
    async (request: import("../contracts/generated-types").QueryRequest) => ({
      version: 1 as const,
      call_id: request.call_id,
      binding: snap.binding,
      observation_id: `core:${observation++}`,
      status: "unavailable" as const,
      error: null,
      data: null,
      limitations: ["Cockpit readings unavailable."],
      omitted_count: 0,
      next_cursor: null,
    }),
  );
  const send = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: send },
    {},
    10000,
    "dcs",
    () => "Fresh baseline; earlier readings historical",
    () => snap.binding,
    { transport: { query }, snapshot: () => snap },
  );
  sessions.push(session);
  session.updateLifecycle(snap);
  await session.replace(provider);
  expect(
    provider.configuration?.tools.some((t) => t.name === "query_cockpit"),
  ).toBe(true);
  const proposal = {
    callId: "read",
    name: "query_cockpit",
    arguments: { select: { systems: ["electrical"] } },
  };
  session.submitText("generator indications?");
  const a = await provider.propose(proposal);
  expect(await provider.propose(proposal)).toEqual(a);
  expect(query).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
  session.submitText("and now?");
  const b = await provider.propose(proposal);
  expect(JSON.parse(a!.output).observation_id).not.toBe(
    JSON.parse(b!.output).observation_id,
  );
  expect(provider.context?.state).toContain("historical");
});

it.each([
  "cancel",
  "supersede",
  "seat",
  "loss",
])("read-only %s suppresses obsolete continuation", async (change) => {
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  let snap = lifecycle();
  snap.aircraft = { id: "F-14B", profile_revision: "profile" };
  const query = vi.fn(
    () =>
      new Promise<import("../contracts/generated-types").QueryResult>(() => {}),
  );
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {},
    10000,
    "dcs",
    undefined,
    () => snap.binding,
    { transport: { query }, snapshot: () => snap },
  );
  sessions.push(session);
  session.updateLifecycle(snap);
  await session.replace(provider);
  session.submitText("read cockpit");
  const pending = provider.propose({
    callId: "read",
    name: "query_cockpit",
    arguments: { select: { systems: ["electrical"] } },
  });
  if (change === "cancel") session.interrupt();
  else if (change === "supersede") session.submitText("new request");
  else {
    snap = lifecycle(2);
    if (change === "loss") {
      snap.lifecycle.status = "unknown";
      snap.binding.mission_id = null;
      snap.lifecycle.mission_id = null;
    }
    session.updateLifecycle(snap);
  }
  expect(await pending).toBeNull();
  expect(provider.results).toHaveLength(0);
});

function lifecycle(player = 1, generation = 1): ContextSnapshot {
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

it("seat invalidation cancels pending continuation and unsent actions without replacing discussion", async () => {
  let complete!: (response: InternalToolResponse) => void;
  const { session, provider, send } = await setup(
    vi.fn(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    ),
    false,
  );
  const disconnect = vi.spyOn(provider, "disconnect");
  session.updateLifecycle(lifecycle());
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  session.submitText("request refueling");
  const pending = provider.propose(proposal("bound-turn"));
  expect(send).toHaveBeenCalledTimes(1);
  const authority = (send.mock.calls as unknown as unknown[][])[0]?.[2] as {
    expectedContext: unknown;
    authorized: () => boolean;
  };
  expect(authority.expectedContext).toEqual(lifecycle().binding);
  session.updateLifecycle(lifecycle(2));
  expect(authority.authorized()).toBe(false);
  expect(await pending).toBeNull();
  expect(await provider.propose(proposal("obsolete"))).toBeNull();
  expect(disconnect).not.toHaveBeenCalled();
  complete(success);
  await Promise.resolve();
  expect(provider.results).toHaveLength(0);
});

it("mission generation changes replace provider history without replaying a request", async () => {
  const { session, provider, send } = await setup(undefined, false);
  const disconnect = vi.spyOn(provider, "disconnect");
  const connect = vi.spyOn(provider, "connect");
  const submit = vi.spyOn(provider, "submitTurn");
  session.updateLifecycle(lifecycle());
  session.updateLifecycle(lifecycle(1, 2));
  await vi.waitFor(() => expect(connect).toHaveBeenCalledOnce());
  expect(disconnect).toHaveBeenCalledOnce();
  expect(submit).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
});

it.each([
  "drained",
  "playing",
] as const)("Integration lifecycle changes reset history with %s audio", async (playback) => {
  const actions: string[] = [];
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      isCurrent: vi.fn(() => true),
      retire: vi.fn(async () => false),
    },
  });
  const abort = vi.spyOn(provider, "abortInput").mockImplementation(() => {
    actions.push("reset");
  });
  const submit = vi.spyOn(provider, "submitTurn");
  const sendToolRequest = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest },
    {
      interruption: () => actions.push("fence"),
    },
  );
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.updateLifecycle(lifecycle());
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "1");
  if (playback === "drained")
    session.onOwnedAudioEvent({
      type: "terminal",
      connectionId: "runtime-1",
      token: "1",
      outcome: "drained",
      reason: "completed",
    });

  session.updateLifecycle(
    playback === "drained" ? lifecycle(1, 2) : lifecycle(2),
  );

  expect(actions).toEqual(
    playback === "drained" ? ["reset"] : ["fence", "reset"],
  );
  expect(abort).toHaveBeenCalledOnce();
  expect(submit).not.toHaveBeenCalled();
  expect(sendToolRequest).not.toHaveBeenCalled();
});

it("Core context rejection cancels the turn before Rio receives its lifecycle event", async () => {
  const send = vi.fn(
    async (): Promise<InternalToolResponse> => ({
      version: CONTRACT_VERSION,
      executed: false,
      blocked_reason: "context_changed",
    }),
  );
  const { session, provider } = await setup(send, false);
  session.updateLifecycle(lifecycle());
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  session.submitText("request refuel");
  const interrupt = vi.spyOn(provider, "interrupt");
  const disconnect = vi.spyOn(provider, "disconnect");
  expect(await provider.propose(proposal("rejected-context"))).toBeNull();
  expect(interrupt).toHaveBeenCalledOnce();
  expect(disconnect).not.toHaveBeenCalled();
  expect(provider.results).toHaveLength(0);
  session.updateLifecycle(lifecycle());
  session.submitText("another explicit question");
  expect(provider.context?.state).toContain("unavailable");
  expect(await provider.propose(proposal("still-old"))).toBeNull();
  expect(send).toHaveBeenCalledOnce();
});

it("a late context rejection cannot cancel a newer seat's turn", async () => {
  let complete!: (response: InternalToolResponse) => void;
  const send = vi.fn(
    () =>
      new Promise<InternalToolResponse>((resolve) => {
        complete = resolve;
      }),
  );
  const { session, provider } = await setup(send, false);
  session.updateLifecycle(lifecycle());
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  session.submitText("old seat request");
  const pending = provider.propose(proposal("old-seat"));
  session.updateLifecycle(lifecycle(2));
  expect(await pending).toBeNull();
  session.submitText("new seat request");
  const interrupt = vi.spyOn(provider, "interrupt");
  complete({
    version: CONTRACT_VERSION,
    executed: false,
    blocked_reason: "context_changed",
  });
  await Promise.resolve();
  await Promise.resolve();
  expect(interrupt).not.toHaveBeenCalled();
  expect(provider.context?.binding).toEqual(lifecycle(2).binding);
});
it.each([
  "unknown",
  "rejected",
] as const)("delivers fresh unavailable answers after %s while denying DCS actions", async (transition) => {
  const provider = new DeterministicProvider(false);
  const responseRegistration = vi.spyOn(provider, "onResponseText");
  const transcript = vi.fn();
  const send = vi.fn(
    async (): Promise<InternalToolResponse> => ({
      version: CONTRACT_VERSION,
      executed: false,
      blocked_reason: "context_changed",
    }),
  );
  const session = new ConversationSession(
    { sendToolRequest: send },
    { transcript },
  );
  sessions.push(session);
  await session.replace(provider);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  const respond = (text: string, final: boolean) => {
    const callback = responseRegistration.mock.lastCall?.[0];
    if (!callback) throw new Error("Response callback not registered");
    callback(text, final);
  };
  session.updateLifecycle(lifecycle());
  session.submitText("old request");
  if (transition === "unknown") {
    const unknown = lifecycle();
    unknown.binding.mission_id = null;
    unknown.lifecycle.mission_id = null;
    unknown.lifecycle.status = "unknown";
    unknown.lifecycle.producer_epoch = null;
    session.updateLifecycle(unknown);
    await vi.waitFor(() =>
      expect(provider.getStatus().state).toBe("connected"),
    );
  } else {
    expect(await provider.propose(proposal("rejected"))).toBeNull();
  }
  respond("retired cockpit response", true);
  expect(transcript).not.toHaveBeenCalled();
  session.submitText("what is available now?");
  expect(provider.context?.state).toContain("unavailable");
  expect(provider.context?.binding).toBeNull();
  respond("Current DCS state is unavailable.", true);
  expect(transcript).toHaveBeenCalledExactlyOnceWith(
    "Current DCS state is unavailable.",
    "kiki",
    true,
  );
  const sentBefore = send.mock.calls.length;
  expect(await provider.propose(proposal("no-authority"))).toBeNull();
  expect(send).toHaveBeenCalledTimes(sentBefore);
  session.interrupt();
  respond("late unavailable response", true);
  expect(transcript).toHaveBeenCalledTimes(1);
});

async function setup(
  send = vi.fn(async (): Promise<InternalToolResponse> => success),
  native = true,
) {
  const transcript = vi.fn();
  const provider = new DeterministicProvider(native);
  const session = new ConversationSession(
    { sendToolRequest: send },
    { transcript },
    100,
  );
  sessions.push(session);
  await session.replace(provider, {
    instructions: CONVERSATION_INSTRUCTIONS,
    tools: CONVERSATION_TOOLS,
    profile: INITIAL_AIRBRIDGE_PROFILE,
  });
  return { session, provider, send, transcript };
}
afterEach(async () => {
  for (const session of sessions.splice(0)) await session.close();
  vi.useRealTimers();
});

describe("provider-independent conversation and native endpoint test double", () => {
  it("reports session call-ID exhaustion and recovers only after replacement", async () => {
    vi.useFakeTimers();
    let complete!: (response: InternalToolResponse) => void;
    const pending = new Promise<InternalToolResponse>((resolve) => {
      complete = resolve;
    });
    const send = vi.fn(() => pending);
    const health = vi.fn();
    const transcript = vi.fn();
    const provider = new DeterministicProvider(true);
    const session = new ConversationSession(
      { sendToolRequest: send },
      { health, transcript },
    );
    sessions.push(session);
    await session.replace(provider);
    health.mockClear();
    expect(session.press({ channel: null })).toBe(true);
    const calls = Array.from({ length: 1024 }, (_, id) =>
      provider.propose(proposal(`capacity-${id}`)),
    );
    expect(send).toHaveBeenCalledTimes(32);
    expect(await provider.propose(proposal("overflow"))).toBeNull();
    expect(health).toHaveBeenCalledExactlyOnceWith(
      false,
      "Conversation call-ID capacity exhausted; restart Rio",
    );
    expect(provider.getStatus().state).toBe("idle");
    expect(session.isPressed()).toBe(false);
    expect(session.press({ channel: null })).toBe(false);
    expect(() => session.submitText("next turn")).toThrow("Provider not ready");
    complete(success);
    await Promise.all(calls);
    await vi.advanceTimersByTimeAsync(60_000);
    provider.emitTranscript("stale transcript");
    expect(await provider.propose(proposal("after-close"))).toBeNull();
    expect(send).toHaveBeenCalledTimes(32);
    expect(provider.results).toHaveLength(0);
    expect(transcript).not.toHaveBeenCalled();
    expect(health).toHaveBeenCalledTimes(1);
    const replacement = new DeterministicProvider(true);
    await session.replace(replacement);
    expect(health).toHaveBeenLastCalledWith(true);
    expect(session.press({ channel: null })).toBe(true);
    expect(await replacement.propose(proposal("capacity-0"))).not.toBeNull();
    expect(send).toHaveBeenCalledTimes(33);
  });

  it("delivers configuration, context, transcript and correlated Core result without PCM", async () => {
    const { session, provider, send, transcript } = await setup();
    expect(provider.configuration?.profile).toEqual(INITIAL_AIRBRIDGE_PROFILE);
    expect(provider.capabilities.media).toBe("native");
    session.updateContext({ channel: null, state: "Core snapshot" });
    expect(provider.context?.state).toBe("Core snapshot");
    provider.emitTranscript("Texaco, request refuel");
    const result = await provider.propose(proposal());
    expect(send).toHaveBeenCalledWith("COMMS.TANKER_REQUEST_REFUEL", {
      recipient: "Texaco",
    });
    expect(JSON.parse(result?.output ?? "{}")).toMatchObject({
      success: true,
      outcome: "executed",
      trace_id: "core-trace",
    });
    expect(transcript).toHaveBeenCalledWith(
      "Texaco, request refuel",
      "pilot",
      true,
    );
    expect(provider.results[0].callId).toBe("call-1");
  });
  it("validates malformed, unsupported and incomplete proposals before dispatch", async () => {
    const { provider, send } = await setup();
    for (const [i, p] of [
      { ...proposal(), name: "system_action" },
      { ...proposal(), arguments: { intent: "COMMS.DOES_NOT_EXIST" } },
      { ...proposal(), arguments: null },
      { ...proposal(), arguments: {} },
      {
        ...proposal(),
        arguments: { intent: "COMMS.TANKER_REQUEST_REFUEL", recipient: 42 },
      },
    ].entries()) {
      const result = await provider.propose({ ...p, callId: String(i) });
      expect(JSON.parse(result?.output ?? "{}").success).toBe(false);
    }
    expect(send).not.toHaveBeenCalled();
  });
  it("dispatches an explicit checklist pilot action through the coordinator", async () => {
    const { provider, send } = await setup();
    const result = await provider.propose({
      callId: "checklist-start",
      name: "execute_checklist",
      arguments: { intent: "CHK.LANDING", action: "start" },
    });

    expect(send).toHaveBeenCalledWith("CHK.LANDING", { action: "start" });
    expect(JSON.parse(result?.output ?? "{}")).toMatchObject({
      success: true,
      outcome: "executed",
    });
  });
  it("validates strict canonical and legacy checklist actions before Core dispatch", () => {
    const validator = createToolSchemaValidator();
    for (const intent of ["CHK.LANDING", "CHECKLIST.LANDING"]) {
      expect(
        validator.validateRequest({
          version: CONTRACT_VERSION,
          intent,
          context_id: "rio-conversation",
          payload: { action: "advance" },
        }),
      ).toBe(true);
    }
    expect(
      validator.validateRequest({
        version: CONTRACT_VERSION,
        intent: "CHK.LANDING",
        context_id: "rio-conversation",
        payload: { action: "start", extra: true },
      }),
    ).toBe(false);
  });
  it("suppresses duplicate calls while pending and after completion", async () => {
    let resolve!: (response: InternalToolResponse) => void;
    const { provider, send } = await setup(
      vi.fn(
        () =>
          new Promise((r) => {
            resolve = r;
          }),
      ),
    );
    const pending = provider.propose(proposal());
    expect(await provider.propose(proposal())).toBeNull();
    resolve(success);
    await pending;
    expect(await provider.propose(proposal())).toBeNull();
    expect(send).toHaveBeenCalledTimes(1);
  });
  it("reports Core rejection and uncertain execution separately without replay", async () => {
    const { provider, send } = await setup(
      vi.fn(async () => ({
        version: CONTRACT_VERSION,
        executed: false,
        blocked_reason: "TIMEOUT",
        outcome: "unknown",
      })),
    );
    expect(
      JSON.parse((await provider.propose(proposal()))?.output ?? "{}"),
    ).toMatchObject({ success: false, outcome: "unknown" });
    await provider.propose(proposal());
    expect(send).toHaveBeenCalledTimes(1);
  });
  it("times out a silent dispatcher and ignores its late result", async () => {
    vi.useFakeTimers();
    let resolve!: (response: InternalToolResponse) => void;
    const { provider } = await setup(
      vi.fn(
        () =>
          new Promise((r) => {
            resolve = r;
          }),
      ),
    );
    const pending = provider.propose(proposal());
    await vi.advanceTimersByTimeAsync(101);
    expect(JSON.parse((await pending)?.output ?? "{}").outcome).toBe("unknown");
    resolve(success);
    await Promise.resolve();
    expect(provider.results).toHaveLength(1);
    expect(await provider.propose(proposal())).toBeNull();
  });
  it("interrupts speech without claiming to cancel a dispatched command", async () => {
    let resolve!: (response: InternalToolResponse) => void;
    const { session, provider, transcript } = await setup(
      vi.fn(
        () =>
          new Promise((r) => {
            resolve = r;
          }),
      ),
    );
    const pending = provider.propose(proposal());
    session.interrupt();
    resolve(success);
    const result = await pending;
    expect(result?.continueResponse).toBe(false);
    expect(JSON.parse(result?.output ?? "{}").success).toBe(true);
    expect(transcript).not.toHaveBeenCalled();
  });
  it("replacement discards old proposals, transcripts and late dispatched results", async () => {
    let resolve!: (response: InternalToolResponse) => void;
    const { session, provider, transcript, send } = await setup(
      vi.fn(
        () =>
          new Promise((r) => {
            resolve = r;
          }),
      ),
    );
    const pending = provider.propose(proposal());
    const replacement = new DeterministicProvider(true);
    await session.replace(replacement);
    expect(await pending).toBeNull();
    provider.emitTranscript("late old transcript");
    expect(await provider.propose(proposal("late"))).toBeNull();
    resolve(success);
    await Promise.resolve();
    expect(provider.results).toHaveLength(0);
    expect(transcript).not.toHaveBeenCalled();
    expect(send).toHaveBeenCalledTimes(1);
  });
  it("provider failure and shutdown settle pending work without event consumers", async () => {
    const { provider, session } = await setup(
      vi.fn(() => new Promise(() => {})),
    );
    const pending = provider.propose(proposal());
    provider.fail();
    expect(await pending).toBeNull();
    await session.close();
    expect(await provider.propose(proposal("late"))).toBeNull();
  });
  it("bounds concurrent work and cleans up held PTT on its deadline", async () => {
    vi.useFakeTimers();
    const { provider, send, session } = await setup(
      vi.fn(() => new Promise(() => {})),
    );
    const pending = Array.from({ length: 32 }, (_, i) =>
      provider.propose(proposal(String(i))),
    );
    const busy = await provider.propose(proposal("overflow"));
    expect(JSON.parse(busy?.output ?? "{}").reason).toBe("BUSY");
    expect(send).toHaveBeenCalledTimes(32);
    expect(session.press({ channel: null })).toBe(true);
    expect(session.press({ channel: null })).toBe(false);
    await vi.advanceTimersByTimeAsync(20_001);
    expect(session.press({ channel: null })).toBe(true);
    await session.close();
    await Promise.all(pending);
    expect(vi.getTimerCount()).toBe(0);
  });
});

it("PTT release submits once and native failure has terminal cleanup", async () => {
  const { provider, session } = await setup();
  const submit = vi.spyOn(provider, "submitTurn");
  expect(session.press({ channel: null })).toBe(true);
  session.release();
  session.release();
  expect(submit).toHaveBeenCalledTimes(1);
  provider.fail();
  expect(session.press({ channel: null })).toBe(false);
  expect(() => session.submitText("text")).toThrow("Provider not ready");
});

it("a provider readiness failure closes its native endpoint", async () => {
  const { session } = await setup();
  const failed = new DeterministicProvider(true);
  vi.spyOn(failed, "connect").mockRejectedValue(new Error("not ready"));
  const close = vi.spyOn(failed, "disconnect");
  await expect(session.replace(failed)).rejects.toThrow("not ready");
  expect(close).toHaveBeenCalledTimes(1);
  expect(await failed.propose(proposal())).toBeNull();
});

it("a throwing operation retirement hook cannot skip End cleanup or allow fresh attachment", async () => {
  const provider = new DeterministicProvider(true);
  if (!provider.native) throw new Error("missing native fixture");
  provider.native.retireNativeOperation = () => {
    throw new Error("injected retirement failure");
  };
  const disconnect = vi.spyOn(provider, "disconnect");
  const ended = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeOperationEnded: ended },
  );
  sessions.push(session);
  const op = await session.startNative(provider, true);
  expect(op).toBeTruthy();
  await expect(session.endNative(op)).resolves.toBe(true);
  expect(disconnect).toHaveBeenCalled();
  expect(session.nativeOperationId()).toBeNull();
  expect(ended).toHaveBeenCalledWith(op, "OPERATION_ENDED");
  expect(
    await session.startNative(new DeterministicProvider(true), true),
  ).toBeNull();
});

it("deduplicates the same input interruption without interrupting a successor", async () => {
  const { session, provider } = await setup(undefined, false);
  const interrupt = vi.spyOn(provider, "interrupt");
  expect(session.interrupt("input-a")).toBe(true);
  expect(session.interrupt("input-b")).toBe(true);
  expect(session.interrupt("input-a")).toBe(false);
  expect(interrupt).toHaveBeenCalledTimes(2);
  expect(session.press({ channel: null }, "input-a")).toBe(false);
  expect(session.press({ channel: null }, "input-c")).toBe(true);
  expect(interrupt).toHaveBeenCalledTimes(3);
});

it("recovers an older owned output's unexpected abort after a newer output starts", async () => {
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire: vi.fn(async () => true),
      isCurrent: vi.fn(() => true),
    },
  });
  const abort = vi.spyOn(provider, "abortInput");
  vi.spyOn(provider, "submitTurn");
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "older");
  session.integrationOutputStarted("runtime-1", "newer");
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from([1, 2]));
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "runtime-1",
    token: "older",
    outcome: "aborted",
    reason: "device_reset",
  });
  expect(session.release()).toBe(false);
  expect(provider.submitTurn).not.toHaveBeenCalled();
  expect(abort).toHaveBeenCalledOnce();
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "runtime-1",
    token: "older",
    outcome: "aborted",
    reason: "device_reset",
  });
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "stale",
    token: "newer",
    outcome: "aborted",
    reason: "device_reset",
  });
  expect(abort).toHaveBeenCalledOnce();
});

it("uses unknown playback for multiple outstanding outputs", async () => {
  const retire = vi.fn(async () => false);
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire,
      isCurrent: vi.fn(() => true),
    },
  });
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "older");
  session.integrationOutputStarted("runtime-1", "newer");
  session.integrationOutputSubmitted("newer", 100);
  expect(session.press({ channel: null })).toBe(true);
  expect(retire).toHaveBeenCalledWith(null, null);
});

it("does not fence a replacement runtime on account of old playback owners", async () => {
  const provider = new DeterministicProvider(false);
  const fence = vi.fn();
  const reset = vi.spyOn(provider, "abortInput");
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { interruption: fence },
  );
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("old-runtime");
  session.integrationOutputStarted("old-runtime", "sealed");
  session.integrationOutputStarted("old-runtime", "current");

  session.setIntegrationConnection("new-runtime");

  expect(reset).toHaveBeenCalledOnce();
  expect(fence).not.toHaveBeenCalled();
});

it("retains a reentrant terminal checkpoint until retirement consumes it", async () => {
  const retire = vi.fn(
    async (_token: string | null, evidence: unknown) =>
      (await evidence) === 2880,
  );
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire,
      isCurrent: vi.fn(() => true),
    },
    pcm: {
      append: vi.fn(),
      onRequest: vi.fn(),
      onAudio: vi.fn(),
      onAudioDone: vi.fn(),
      onGenerationDone: vi.fn(),
    },
  });
  const submit = vi.spyOn(provider, "submitTurn");
  let session: ConversationSession;
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      interruption: () =>
        session.onOwnedAudioEvent({
          type: "terminal",
          connectionId: "runtime-1",
          token: "current",
          outcome: "aborted",
          reason: "interrupted",
          playedSamples: 2880,
        }),
    },
  );
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "current");
  session.integrationOutputSubmitted("current", 2880);
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from([1, 2]));
  session.release();
  await vi.waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
  expect(retire).toHaveBeenCalledOnce();
});

it("discards buffered input when the output is replaced during retirement", async () => {
  let finish!: (confirmed: boolean) => void;
  const retire = vi.fn(
    () =>
      new Promise<boolean>((resolve) => {
        finish = resolve;
      }),
  );
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire,
      isCurrent: vi.fn(() => true),
    },
    pcm: {
      append: vi.fn(),
      onRequest: vi.fn(),
      onAudio: vi.fn(),
      onAudioDone: vi.fn(),
      onGenerationDone: vi.fn(),
    },
  });
  const submit = vi.spyOn(provider, "submitTurn");
  const abort = vi.spyOn(provider, "abortInput");
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "old");
  session.integrationOutputSubmitted("old", 2880);
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "runtime-1",
    token: "old",
    outcome: "drained",
    reason: "completed",
    playedSamples: 2880,
  });
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from([1, 2]));
  session.release();
  session.integrationOutputStarted("runtime-1", "new");
  finish(true);
  await Promise.resolve();
  expect(submit).not.toHaveBeenCalled();
  expect(abort).toHaveBeenCalledOnce();
});

it("uses the current drained checkpoint on a later press", async () => {
  const retire = vi.fn(
    async (_token: string | null, evidence: unknown) =>
      (await evidence) === 2880,
  );
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire,
      isCurrent: vi.fn(() => true),
    },
    pcm: {
      append: vi.fn(),
      onRequest: vi.fn(),
      onAudio: vi.fn(),
      onAudioDone: vi.fn(),
      onGenerationDone: vi.fn(),
    },
  });
  const submit = vi.spyOn(provider, "submitTurn");
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "current");
  session.integrationOutputSubmitted("current", 2880);
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "runtime-1",
    token: "current",
    outcome: "drained",
    reason: "completed",
    playedSamples: 2880,
  });
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from([1, 2]));
  session.release();
  await vi.waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
  expect(retire.mock.calls[0][0]).toBe("current");
});

it.each([
  "release-first",
  "ack-first",
])("submits once when %s", async (order) => {
  let finish!: (confirmed: boolean) => void;
  const retire = vi.fn(
    () =>
      new Promise<boolean>((resolve) => {
        finish = resolve;
      }),
  );
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire,
      isCurrent: vi.fn(() => true),
    },
    pcm: {
      append: vi.fn(),
      onRequest: vi.fn(),
      onAudio: vi.fn(),
      onAudioDone: vi.fn(),
      onGenerationDone: vi.fn(),
    },
  });
  const submit = vi.spyOn(provider, "submitTurn");
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "current");
  session.integrationOutputSubmitted("current", 2880);
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "runtime-1",
    token: "current",
    outcome: "drained",
    reason: "completed",
    playedSamples: 2880,
  });
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from([1, 2]));
  if (order === "release-first") session.release();
  finish(true);
  await Promise.resolve();
  await Promise.resolve();
  if (order === "ack-first") session.release();
  await vi.waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
  session.release();
  expect(submit).toHaveBeenCalledTimes(1);
});

it("route loss defeats a late retirement acknowledgement before release", async () => {
  let finish!: (confirmed: boolean) => void;
  const retire = vi.fn(
    () =>
      new Promise<boolean>((resolve) => {
        finish = resolve;
      }),
  );
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire,
      isCurrent: vi.fn(() => true),
    },
    pcm: {
      append: vi.fn(),
      onRequest: vi.fn(),
      onAudio: vi.fn(),
      onAudioDone: vi.fn(),
      onGenerationDone: vi.fn(),
    },
  });
  const submit = vi.spyOn(provider, "submitTurn");
  const abort = vi.spyOn(provider, "abortInput");
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "current");
  session.integrationOutputSubmitted("current", 2880);
  session.onOwnedAudioEvent({
    type: "terminal",
    connectionId: "runtime-1",
    token: "current",
    outcome: "drained",
    reason: "completed",
    playedSamples: 2880,
  });
  expect(session.press({ channel: null })).toBe(true);
  session.appendAudio(Buffer.from([1, 2]));
  session.onOwnedAudioEvent({ type: "lost", connectionId: "runtime-1" });
  finish(true);
  await Promise.resolve();
  expect(session.release()).toBe(false);
  expect(submit).not.toHaveBeenCalled();
  expect(abort).toHaveBeenCalledOnce();
});

it("recovers when provider retirement throws synchronously", async () => {
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      isCurrent: vi.fn(() => true),
      retire: vi.fn(() => {
        throw new Error("failure");
      }),
    },
  });
  const abort = vi.spyOn(provider, "abortInput");
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "current");
  expect(() => session.press({ channel: null })).not.toThrow();
  expect(abort).toHaveBeenCalledOnce();
  expect(session.release()).toBe(false);
});

it("does not start provider retirement after reentrant route loss during the fence", async () => {
  const retire = vi.fn(async () => false);
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire,
      isCurrent: vi.fn(() => true),
    },
  });
  let session: ConversationSession;
  session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    {
      interruption: () =>
        session.onOwnedAudioEvent({ type: "lost", connectionId: "runtime-1" }),
    },
  );
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  session.integrationOutputStarted("runtime-1", "current");
  session.press({ channel: null });
  expect(retire).not.toHaveBeenCalled();
});

it("keeps the provider when an empty input has no retirement to abandon", async () => {
  const provider = Object.assign(new DeterministicProvider(false), {
    integrationRetirement: {
      enable: vi.fn(),
      retire: vi.fn(async () => false),
      isCurrent: vi.fn(() => false),
    },
  });
  const abort = vi.spyOn(provider, "abortInput");
  const session = new ConversationSession({ sendToolRequest: vi.fn() });
  sessions.push(session);
  session.enableIntegrationRetirement();
  await session.replace(provider);
  session.setIntegrationConnection("runtime-1");
  expect(session.press({ channel: null })).toBe(true);
  expect(session.release()).toBe(false);
  expect(session.press({ channel: null })).toBe(true);
  session.cancelInput();
  expect(abort).not.toHaveBeenCalled();
  expect(provider.getStatus().state).toBe("connected");
});
