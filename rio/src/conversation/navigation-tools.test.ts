import { afterEach, expect, it, vi } from "vitest";
import type {
  ContextSnapshot,
  QueryRequest,
  QueryResult,
} from "../contracts/generated-types";
import { DeterministicProvider } from "./deterministic";
import { qualifyNavigationResult } from "./read-only-tools";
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

it.each([
  ["references", "disconnected"],
  ["references", "stale"],
  ["relative_geometry", "disconnected"],
  ["relative_geometry", "stale"],
  ["references", "missing"],
])("qualifies delayed empty %s absence after selected source is %s", async (select, loss) => {
  let current = snapshot();
  current.sources.push({ source_id: "dcs_lua", connected: true, stale: false });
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
  session.submitText("Find a reference");
  const proposal = {
    callId: "absence",
    name: "query_navigation",
    arguments: { select, reference_ids: ["route:missing"] },
  };
  const pending = provider.propose(proposal);
  await Promise.resolve();
  proposal.arguments.reference_ids[0] = "unknown:changed";
  expect(request.query).toMatchObject({ reference_ids: ["route:missing"] });
  current = structuredClone(current);
  if (loss === "missing")
    current.sources = current.sources.filter(
      (source) => source.source_id !== "ownship_route",
    );
  else if (loss === "stale") current.sources[0].stale = true;
  else current.sources[0].connected = false;
  session.updateLifecycle(current);
  const response = navigationResult(request);
  response.status = "no_match";
  if (response.data?.kind !== "navigation")
    throw new Error("Expected navigation");
  response.data.references = [];
  if (select === "relative_geometry") {
    response.data.ownship = {
      position: { latitude_deg: 36.2, longitude_deg: -115, altitude_m: null },
      magnetic_heading_deg: null,
      position_quality: "available",
      heading_quality: "unavailable",
    };
  }
  complete(response);
  const first = await pending;
  if (!first) throw new Error("Expected a result");
  expect(JSON.parse(first.output)).toMatchObject({
    status: "unavailable",
    data: null,
  });
  current = snapshot();
  session.updateLifecycle(current);
  proposal.arguments.reference_ids[0] = "route:missing";
  expect(await provider.propose(proposal)).toEqual(first);
  expect(query).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
});

it.each([
  [
    "references",
    [],
    ["ownship_route", "own_coalition_bullseye", "terrain_airfield"],
    "no_match",
  ],
  ["references", ["route:missing"], ["ownship_route"], "no_match"],
  ["references", ["unknown:1"], [], "no_match"],
  ["references", ["unknown:1", "route:missing"], ["ownship_route"], "no_match"],
  ["references", ["unknown:1", "route:missing"], [], "unavailable"],
  ["references", [], ["ownship_route"], "unavailable"],
  ["ownship", [], ["dcs_lua"], "ok"],
  [
    "relative_geometry",
    ["route:missing"],
    ["ownship_route", "dcs_lua"],
    "no_match",
  ],
])("qualifies %s absence for %j using selected family health", (select, ids, healthy, expected) => {
  const captured = snapshot();
  const latest = structuredClone(captured);
  latest.sources = healthy.map((source_id) => ({
    source_id,
    connected: true,
    stale: false,
  }));
  const request: QueryRequest = {
    version: 1,
    call_id: "selection",
    binding: captured.binding,
    query: {
      kind: "navigation",
      select: select as "references" | "ownship" | "relative_geometry",
      reference_ids: ids,
    },
  };
  const result = navigationResult(request);
  result.status = select === "ownship" ? "ok" : "no_match";
  if (result.data?.kind !== "navigation")
    throw new Error("Expected navigation");
  result.data.references = [];
  if (select === "ownship") {
    result.data.ownship = {
      position: { latitude_deg: 36.2, longitude_deg: -115, altitude_m: null },
      magnetic_heading_deg: 90,
      position_quality: "available",
      heading_quality: "available",
    };
  }
  if (select === "relative_geometry") {
    result.data.ownship = {
      position: { latitude_deg: 36.2, longitude_deg: -115, altitude_m: null },
      magnetic_heading_deg: null,
      position_quality: "available",
      heading_quality: "unavailable",
    };
  }
  expect(
    qualifyNavigationResult(
      result,
      captured,
      latest,
      request.query as Extract<QueryRequest["query"], { kind: "navigation" }>,
    ).status,
  ).toBe(expected);
});

it("preserves partial navigation results and their returned source qualification", () => {
  const captured = snapshot();
  const latest = structuredClone(captured);
  latest.sources = [
    { source_id: "own_coalition_bullseye", connected: true, stale: false },
  ];
  const request: QueryRequest = {
    version: 1,
    call_id: "partial",
    binding: captured.binding,
    query: { kind: "navigation", select: "references", reference_ids: [] },
  };
  const result = navigationResult(request);
  result.status = "partial";
  if (result.data?.kind !== "navigation")
    throw new Error("Expected navigation");
  result.data.references[0].provenance = "own_coalition_bullseye";
  result.data.references[0].id = "bullseye:1";
  result.data.references[0].label = "BULLSEYE";
  result.data.references[0].kind = "bullseye";
  result.data.references[0].meaning = "fixed_reference";
  expect(
    qualifyNavigationResult(
      result,
      captured,
      latest,
      request.query as Extract<QueryRequest["query"], { kind: "navigation" }>,
    ),
  ).toEqual(result);
  result.data.references = [];
  result.omitted_count = 1;
  expect(
    qualifyNavigationResult(
      result,
      captured,
      latest,
      request.query as Extract<QueryRequest["query"], { kind: "navigation" }>,
    ),
  ).toEqual(result);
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
