import { afterEach, expect, it, vi } from "vitest";
import type {
  ContextSnapshot,
  QueryRequest,
  QueryResult,
} from "../contracts/generated-types";
import { DeterministicProvider } from "./deterministic";
import { qualifyMissionResult } from "./mission-query";
import type { ProviderToolProposal } from "./provider";
import { ConversationSession } from "./session";

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const session of sessions.splice(0)) await session.close();
});

async function fixture(native: boolean, stateSource?: () => string) {
  const binding = {
    core_instance_id: "core",
    mission_id: "mission",
    generation: 1,
    player_revision: 1,
  };
  let snapshot: ContextSnapshot = {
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
    reference_revision: 1,
    aircraft: { id: "F-14B", profile_revision: "profile" },
    sources: [{ source_id: "vaicom_state", connected: true, stale: false }],
  };
  const provider = new DeterministicProvider(native);
  if (!native) vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  const send = vi.fn();
  const query = vi.fn(
    async (request: QueryRequest): Promise<QueryResult> => ({
      version: 1,
      call_id: request.call_id,
      binding: request.binding,
      observation_id: "core:2",
      status: "unavailable",
      error: null,
      data: null,
      limitations: ["No current data"],
      omitted_count: 0,
      next_cursor: null,
    }),
  );
  const qualify = vi.fn(
    (_proposal: ProviderToolProposal, result: QueryResult) =>
      qualifyMissionResult(result, snapshot),
  );
  const session = new ConversationSession(
    { sendToolRequest: send },
    {},
    10000,
    "dcs",
    stateSource,
    () => snapshot.binding,
    { transport: { query }, snapshot: () => snapshot, qualify },
  );
  sessions.push(session);
  session.updateLifecycle(snapshot);
  let operationId = "";
  if (native) {
    operationId = (await session.startNative(provider, true))!;
    expect(operationId).toBeTruthy();
    expect(session.nativePress(operationId, 1)).toBe(true);
    expect(session.nativeInput(operationId, 1, 0, Buffer.alloc(960))).toBe(
      true,
    );
    expect(session.nativeRelease(operationId, 1, 480)).toBe(true);
    expect(provider.emitNativeResponse(operationId, "response")).toBe(true);
  } else {
    await session.replace(provider);
    session.submitText("Read the mission briefing");
  }
  const propose = (proposal: ProviderToolProposal) =>
    native
      ? provider.proposeNative({
          ...proposal,
          operationId,
          responseId: "response",
        })
      : provider.propose(proposal);
  return {
    session,
    provider,
    operationId,
    send,
    query,
    qualify,
    propose,
    snapshot: () => snapshot,
    update: (next: ContextSnapshot) => {
      snapshot = next;
      session.updateLifecycle(snapshot);
    },
  };
}

it.each([
  false,
  true,
])("retires HTTP-first newer-player mission results before old turn continuation (native=%s)", async (native) => {
  const stateSource = vi.fn(() => "OLD_COCKPIT_FACTS");
  const f = await fixture(native, stateSource);
  const initial = structuredClone(f.snapshot());
  const newer = structuredClone(initial);
  newer.binding.player_revision++;
  newer.lifecycle.player_revision++;
  f.query.mockImplementation(async (request) => ({
    version: 1,
    call_id: request.call_id,
    binding: newer.binding,
    observation_id: "core:2",
    status: "ok",
    error: null,
    data: {
      kind: "mission",
      mission_id: "mission",
      reference_revision: 1,
      section: "briefing",
      excerpt: "Still valid mission reference",
      byte_offset: 0,
      excerpt_complete: true,
      meaning: "planned_reference",
    },
    limitations: [],
    omitted_count: 0,
    next_cursor: null,
  }));
  const proposal = {
    callId: "ahead",
    name: "query_mission",
    arguments: { section: "briefing", cursor: null },
  };
  // SSE still reports the original player, but HTTP has newer authoritative
  // evidence. Mission continuity cannot keep the old cockpit-bearing turn alive.
  expect(await f.propose(proposal)).toBeNull();
  expect(await f.propose({ ...proposal, callId: "obsolete" })).toBeNull();
  expect(f.query).toHaveBeenCalledTimes(1);
  expect(f.send).not.toHaveBeenCalled();
  if (native) {
    expect(f.session.nativePress(f.operationId, 2)).toBe(false);
    expect(
      f.provider.emitNativeAudio(
        f.operationId,
        "response",
        "old",
        0,
        0,
        Buffer.alloc(960),
      ),
    ).toBe(false);
  } else {
    f.session.submitText("before SSE catches up");
    expect(f.provider.context?.binding).toBeNull();
    expect(f.provider.context?.state).not.toContain("OLD_COCKPIT_FACTS");
    f.update(initial);
    f.session.submitText("old SSE cannot restore authority");
    expect(f.provider.context?.binding).toBeNull();
    stateSource.mockReturnValue("NEW_COCKPIT_FACTS");
    f.update(newer);
    f.session.submitText("fresh turn after observed update");
    expect(f.provider.context?.binding).toEqual(newer.binding);
    expect(f.provider.context?.state).toBe("NEW_COCKPIT_FACTS");
    expect(await f.propose({ ...proposal, callId: "fresh" })).not.toBeNull();
  }
});

it.each([
  false,
  true,
])("qualifies first mission results once before caching and suppresses canceled continuations (native=%s)", async (native) => {
  const f = await fixture(native);
  let complete!: (result: QueryResult) => void;
  f.query.mockImplementation(
    () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  );
  const proposal = {
    callId: "mission",
    name: "query_mission",
    arguments: { section: "briefing", cursor: null },
  };
  const pending = f.propose(proposal);
  await Promise.resolve();
  const initial = structuredClone(f.snapshot());
  f.update({
    ...initial,
    reference_revision: 2,
    lifecycle: { ...initial.lifecycle, reference_revision: 2 },
  });
  complete({
    version: 1,
    call_id: "mission",
    binding: initial.binding,
    observation_id: "core:2",
    status: "partial",
    error: null,
    data: {
      kind: "mission",
      mission_id: "mission",
      reference_revision: 1,
      section: "briefing",
      excerpt: "Untrusted old plan",
      byte_offset: 0,
      excerpt_complete: false,
      meaning: "planned_reference",
    },
    limitations: [],
    omitted_count: 1,
    next_cursor: "old-cursor",
  });
  const first = await pending;
  expect(first?.continueResponse).toBe(true);
  expect(JSON.parse(first!.output)).toMatchObject({
    status: "error",
    error: "cursor_expired",
    data: null,
    next_cursor: null,
  });
  const lost = structuredClone(f.snapshot());
  lost.sources[0].connected = false;
  f.update(lost);
  expect(await f.propose(proposal)).toEqual(first);
  expect(f.query).toHaveBeenCalledTimes(1);
  expect(f.qualify).toHaveBeenCalledTimes(1);
  const canceled = f.propose({ ...proposal, callId: "pending" });
  const changed = structuredClone(f.snapshot());
  changed.binding.player_revision++;
  changed.lifecycle.player_revision++;
  f.update(changed);
  expect(await canceled).toBeNull();
  expect(f.send).not.toHaveBeenCalled();
});

it.each([
  false,
  true,
])("shares budget across mission/cockpit/invalid attempts (native=%s)", async (native) => {
  const f = await fixture(native);
  const mission = {
    callId: "mission",
    name: "query_mission",
    arguments: { section: "summary", cursor: null },
  };
  expect(await f.propose(mission)).not.toBeNull();
  const invalid = await f.propose({
    ...mission,
    callId: "invalid",
    arguments: { section: "summary", cursor: null, path: "forbidden" },
  });
  expect(JSON.parse(invalid!.output).error).toBe("invalid_request");
  expect(
    await f.propose({
      callId: "cockpit",
      name: "query_cockpit",
      arguments: { select: { systems: ["electrical"] } },
    }),
  ).not.toBeNull();
  const fourth = await f.propose({ ...mission, callId: "fourth" });
  expect(JSON.parse(fourth!.output).error).toBe("budget_exceeded");
  expect(f.query).toHaveBeenCalledTimes(2);
  expect(f.send).not.toHaveBeenCalled();
});

it.each([
  false,
  true,
])("admits mission, cockpit and radio through one turn budget (native=%s)", async (native) => {
  const f = await fixture(native);
  const proposals = [
    {
      callId: "mission",
      name: "query_mission",
      arguments: { section: "summary", cursor: null },
    },
    {
      callId: "cockpit",
      name: "query_cockpit",
      arguments: { select: { systems: ["electrical"] } },
    },
    {
      callId: "radio",
      name: "query_radio_history",
      arguments: {},
    },
  ];
  for (const proposal of proposals) {
    const result = await f.propose(proposal);
    expect(JSON.parse(result!.output).error).toBeNull();
  }
  expect(f.query.mock.calls.map(([request]) => request.query.kind)).toEqual([
    "mission",
    "cockpit",
    "radio",
  ]);
  const fourth = await f.propose({ ...proposals[0], callId: "fourth" });
  expect(JSON.parse(fourth!.output).error).toBe("budget_exceeded");
  expect(f.query).toHaveBeenCalledTimes(3);
  expect(f.send).not.toHaveBeenCalled();
});

it.each([
  false,
  true,
])("withdraws source-lost mission text before first completion (native=%s)", async (native) => {
  const f = await fixture(native);
  let complete!: (result: QueryResult) => void;
  f.query.mockImplementation(
    () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  );
  const pending = f.propose({
    callId: "lost",
    name: "query_mission",
    arguments: { section: "details", cursor: null },
  });
  await Promise.resolve();
  const lost = structuredClone(f.snapshot());
  lost.sources[0].stale = true;
  f.update(lost);
  complete({
    version: 1,
    call_id: "lost",
    binding: lost.binding,
    observation_id: "core:2",
    status: "ok",
    error: null,
    data: {
      kind: "mission",
      mission_id: "mission",
      reference_revision: 1,
      section: "details",
      excerpt: "Unavailable plan",
      byte_offset: 0,
      excerpt_complete: true,
      meaning: "planned_reference",
    },
    limitations: [],
    omitted_count: 0,
    next_cursor: null,
  });
  const result = await pending;
  expect(JSON.parse(result!.output)).toMatchObject({
    status: "unavailable",
    error: null,
    data: null,
    next_cursor: null,
  });
});
