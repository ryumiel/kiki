import { afterEach, expect, it, vi } from "vitest";
import type {
  ContextSnapshot,
  QueryRequest,
  QueryResult,
} from "../contracts/generated-types";
import { DeterministicProvider } from "./deterministic";
import { ConversationSession } from "./session";

const sessions: ConversationSession[] = [];
afterEach(async () => {
  for (const session of sessions.splice(0)) await session.close();
});

function snapshot(): ContextSnapshot {
  const binding = {
    core_instance_id: "core",
    generation: 1,
    mission_id: "mission",
    player_revision: 1,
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
      reference_revision: 3,
    },
    observation_id: "core:1",
    aircraft: { id: "F-14B", profile_revision: "profile" },
    reference_revision: 3,
    sources: [{ source_id: "ownship_route", connected: true, stale: false }],
  };
}

function navigationResult(request: QueryRequest): QueryResult {
  return {
    version: 1,
    call_id: request.call_id,
    binding: request.binding,
    observation_id: "core:2",
    status: "ok",
    error: null,
    data: {
      kind: "navigation",
      ownship: null,
      geometry: [],
      references: [
        {
          id: "route:1",
          label: "WAY PT 1",
          kind: "waypoint",
          meaning: "planned_location",
          provenance: "ownship_route",
          reference_revision: 3,
          position: {
            latitude_deg: 36.2,
            longitude_deg: -115.0,
            altitude_m: null,
          },
        },
      ],
    },
    limitations: [],
    omitted_count: 0,
    next_cursor: null,
  };
}

it.each([
  "revision",
  "source",
])("withdraws delayed navigation after %s changes and retains its first duplicate outcome", async (change) => {
  let current = snapshot();
  let complete!: (value: QueryResult) => void;
  let request!: QueryRequest;
  const query = vi.fn((value: QueryRequest) => {
    request = value;
    return new Promise<QueryResult>((resolve) => {
      complete = resolve;
    });
  });
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  const send = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: send },
    {},
    10000,
    "dcs",
    undefined,
    () => current.binding,
    { transport: { query }, snapshot: () => current },
  );
  sessions.push(session);
  session.updateLifecycle(current);
  await session.replace(provider);
  session.submitText("Where is waypoint one?");
  expect(
    provider.context?.readOnlyTools?.some(
      (tool) => tool.name === "query_navigation",
    ),
  ).toBe(true);
  const proposal = {
    callId: "navigation",
    name: "query_navigation",
    arguments: { select: "references", reference_ids: ["route:1"] },
  };
  const pending = provider.propose(proposal);
  await Promise.resolve();
  expect(request.query).toEqual({
    kind: "navigation",
    select: "references",
    reference_ids: ["route:1"],
  });
  current = structuredClone(current);
  if (change === "revision") current.reference_revision++;
  else current.sources[0].connected = false;
  session.updateLifecycle(current);
  complete(navigationResult(request));
  const first = await pending;
  if (!first) throw new Error("Expected a qualified navigation result");
  expect(JSON.parse(first.output).status).toBe("unavailable");
  expect(JSON.parse(first.output).data).toBeNull();
  current = snapshot();
  session.updateLifecycle(current);
  expect(await provider.propose(proposal)).toEqual(first);
  expect(query).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
});

it("shares the three-call budget across navigation, cockpit and radio without dispatching actions", async () => {
  const current = snapshot();
  const query = vi.fn(
    async (request: QueryRequest): Promise<QueryResult> => ({
      ...navigationResult(request),
      status: "unavailable",
      data: null,
    }),
  );
  const provider = new DeterministicProvider(false);
  vi.spyOn(provider, "submitTurn").mockImplementation(() => {});
  const send = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: send },
    {},
    10000,
    "dcs",
    undefined,
    () => current.binding,
    { transport: { query }, snapshot: () => current },
  );
  sessions.push(session);
  session.updateLifecycle(current);
  await session.replace(provider);
  session.submitText("Read navigation and cockpit");
  await provider.propose({
    callId: "cockpit",
    name: "query_cockpit",
    arguments: { select: { systems: ["electrical"] } },
  });
  expect(provider.context?.readOnlyTools?.map((tool) => tool.name)).toEqual(
    expect.arrayContaining([
      "query_cockpit",
      "query_navigation",
      "query_radio_history",
    ]),
  );
  await provider.propose({
    callId: "nav-1",
    name: "query_navigation",
    arguments: { select: "ownship", reference_ids: [] },
  });
  await provider.propose({
    callId: "radio",
    name: "query_radio_history",
    arguments: {},
  });
  const fourth = await provider.propose({
    callId: "nav-3",
    name: "query_navigation",
    arguments: { select: "references", reference_ids: [] },
  });
  if (!fourth) throw new Error("Expected a shared-budget rejection");
  expect(JSON.parse(fourth.output).error).toBe("budget_exceeded");
  expect(query).toHaveBeenCalledTimes(3);
  expect(query.mock.calls.map(([request]) => request.query.kind)).toEqual([
    "cockpit",
    "navigation",
    "radio",
  ]);
  expect(send).not.toHaveBeenCalled();
});
