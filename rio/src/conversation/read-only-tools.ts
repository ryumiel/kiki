import type {
  ContextSnapshot,
  QueryRequest,
  QueryResult,
} from "../contracts/generated-types";
import { missionMatches, playerMatches } from "../core/context";
import type { QueryTransport } from "../core/context-query";
import { MISSION_QUERY_TOOL, parseMissionQuery } from "./mission-query";
import type { ProviderSessionConfig, ProviderToolProposal } from "./provider";

const { loadSchema } = require("../../../scripts/contracts/load-schema.js");
const cockpit = loadSchema("context.schema.json").$defs.cockpitQuery;
const navigation = loadSchema("context.schema.json").$defs.navigationQuery;
const radio = loadSchema("context.schema.json").$defs.radioQuery;

export const READ_ONLY_TOOLS: ProviderSessionConfig["tools"] = [
  MISSION_QUERY_TOOL,
  {
    type: "function",
    name: "query_cockpit",
    description:
      "Read detailed cockpit indications. Select at most two systems or 16 exact controls, or search for up to eight candidates and ask for clarification before selecting ambiguous matches. Settings do not prove operation. Results are observations for this turn only; earlier results are historical. At most three read-only calls across all domains per turn.",
    parameters: {
      type: "object",
      additionalProperties: false,
      properties: { select: cockpit.properties.select },
      required: ["select"],
    } as ProviderSessionConfig["tools"][number]["parameters"],
  },
  {
    type: "function",
    name: "query_navigation",
    description:
      "Read qualified ownship facts, fixed navigation references, or Core-computed horizontal distance in nautical miles and initial TRUE bearing. Use exact reference IDs from a references result; empty IDs list up to 16 stable references. Missing sources or unsupported point labels stay unavailable. Planned points are not current carrier/target locations. Airfield references do not establish runway thresholds, friendliness or landing availability. At most three read-only calls across all domains per turn.",
    parameters: {
      type: "object",
      additionalProperties: false,
      properties: {
        select: navigation.properties.select,
        reference_ids: navigation.properties.reference_ids,
      },
      required: ["select", "reference_ids"],
    } as ProviderSessionConfig["tools"][number]["parameters"],
  },
  {
    type: "function",
    name: "query_radio_history",
    description:
      "Read last recorded captured radio text, including other recipients. Defaults to current mission; optionally filter an explicit mission, namespaced sender/station or receiver/recipient ID, and capture sequence bounds. Newest first; cursor pins the original filters and watermark, so repeat the same filters when paging. At most ten whole records/8192 bytes, sharing three read-only calls across all domains per turn. Partial/gapped capture and no match never prove no transmission. Text does not establish current clearance/world state, heard audio or acknowledgement; uncertain audience and earlier-seat traffic are not current-pilot clearance.",
    parameters: {
      type: "object",
      additionalProperties: false,
      properties: Object.fromEntries(
        Object.entries(radio.properties).filter(([key]) => key !== "kind"),
      ),
      required: [],
    } as ProviderSessionConfig["tools"][number]["parameters"],
  },
];

export interface ReadOnlyQueries {
  transport: QueryTransport;
  snapshot: () => ContextSnapshot | null;
  qualify?: (
    proposal: ProviderToolProposal,
    result: QueryResult,
  ) => QueryResult;
}

export function isReadOnlyTool(name: string): boolean {
  return (
    name === "query_cockpit" ||
    name === "query_navigation" ||
    name === "query_radio_history" ||
    name === MISSION_QUERY_TOOL.name
  );
}

/** Only the turn's captured identity enters the wire request, never model identity. */
export function readOnlyQuery(
  proposal: ProviderToolProposal,
  snapshot: ContextSnapshot,
): unknown {
  if (proposal.name === MISSION_QUERY_TOOL.name)
    return parseMissionQuery(proposal.arguments);
  const args = proposal.arguments;
  const navigation = proposal.name === "query_navigation";
  if (proposal.name === "query_radio_history") {
    if (
      !args ||
      typeof args !== "object" ||
      Array.isArray(args) ||
      Object.keys(args).some(
        (key) =>
          ![
            "scope",
            "sender_id",
            "receiver_id",
            "after_sequence",
            "before_sequence",
            "cursor",
          ].includes(key),
      )
    )
      return null;
    return {
      kind: "radio",
      scope: { current: true },
      sender_id: null,
      receiver_id: null,
      after_sequence: null,
      before_sequence: null,
      cursor: null,
      ...args,
    };
  }
  if (
    !args ||
    typeof args !== "object" ||
    Array.isArray(args) ||
    Object.keys(args).some(
      (k) => k !== "select" && !(navigation && k === "reference_ids"),
    )
  )
    return null;
  if (navigation) {
    return {
      kind: "navigation",
      select: (args as { select?: unknown }).select,
      reference_ids: Array.isArray(
        (args as { reference_ids?: unknown }).reference_ids,
      )
        ? [...(args as { reference_ids: unknown[] }).reference_ids]
        : (args as { reference_ids?: unknown }).reference_ids,
    };
  }
  if (proposal.name !== "query_cockpit") return null;
  return {
    kind: "cockpit",
    aircraft_id: snapshot.aircraft?.id ?? "unknown",
    profile_revision: snapshot.aircraft?.profile_revision ?? "unknown",
    select: (args as { select?: unknown }).select,
  };
}

/** First-completion qualification uses the shared turn's captured observation;
 * it never retries, recomputes geometry or refreshes a cached duplicate result. */
export function qualifyNavigationResult(
  result: QueryResult,
  captured: ContextSnapshot,
  latest: ContextSnapshot | null,
  selection: Extract<QueryRequest["query"], { kind: "navigation" }>,
): QueryResult {
  if (result.data?.kind !== "navigation") return result;
  const { select, reference_ids: ids } = selection;
  const data = result.data;
  const unavailable = (reason: string): QueryResult => ({
    ...result,
    status: "unavailable",
    error: null,
    data: null,
    omitted_count: 0,
    next_cursor: null,
    limitations: [reason],
  });
  const matches = select === "references" ? missionMatches : playerMatches;
  if (
    latest?.lifecycle.status !== "active" ||
    !matches(captured.binding, latest.binding)
  ) {
    return {
      ...result,
      status: "error",
      error: "binding_changed",
      data: null,
      omitted_count: 0,
      next_cursor: null,
    };
  }
  const live = (id: string) =>
    latest.sources.some(
      (source) => source.source_id === id && source.connected && !source.stale,
    );
  if (
    select !== "ownship" &&
    (latest.reference_revision !== captured.reference_revision ||
      result.data.references.some(
        (row) => row.reference_revision !== captured.reference_revision,
      ) ||
      result.data.geometry.some(
        (row) => row.reference_revision !== captured.reference_revision,
      ))
  ) {
    return unavailable(
      "Fixed navigation references changed; earlier results are historical.",
    );
  }
  const families = [
    ["route:", "ownship_route"],
    ["bullseye:", "own_coalition_bullseye"],
    ["airfield:", "terrain_airfield"],
  ] as const;
  if (
    select !== "ownship" &&
    result.status === "no_match" &&
    data.references.length === 0 &&
    data.geometry.length === 0 &&
    families.some(
      ([prefix, source]) =>
        (ids.length === 0 || ids.some((id) => id.startsWith(prefix))) &&
        !live(source),
    )
  ) {
    return unavailable(
      "Navigation source became unavailable; earlier results are historical.",
    );
  }
  if (
    result.data.references.some((row) => !live(row.provenance)) ||
    (select !== "references" &&
      result.data.ownship !== null &&
      !live("dcs_lua"))
  ) {
    return unavailable(
      "Navigation source became unavailable; earlier results are historical.",
    );
  }
  if (
    data.geometry.some(
      (geometry) =>
        !data.references.some(
          (row) =>
            row.id === geometry.reference_id &&
            row.reference_revision === geometry.reference_revision,
        ),
    )
  ) {
    return unavailable("Navigation geometry inputs could not be qualified.");
  }
  return result;
}

/** A delayed cockpit observation cannot restore a profile or source withdrawn
 * after Core captured it but before Rio accepted its first completion. */
export function qualifyCockpitResult(
  result: QueryResult,
  captured: ContextSnapshot,
  latest: ContextSnapshot | null,
): QueryResult {
  if (result.data?.kind !== "cockpit") return result;
  if (
    !latest?.aircraft ||
    latest.aircraft.id !== captured.aircraft?.id ||
    latest.aircraft.profile_revision !== captured.aircraft?.profile_revision
  ) {
    return {
      ...result,
      status: "error",
      error: "profile_changed",
      data: null,
      next_cursor: null,
      omitted_count: 0,
    };
  }
  if (
    result.data.readings.length > 0 &&
    !latest.sources.some(
      (source) =>
        source.source_id === "dcs_bios" && source.connected && !source.stale,
    )
  ) {
    return {
      ...result,
      status: "unavailable",
      error: null,
      data: null,
      next_cursor: null,
      omitted_count: 0,
      limitations: [
        "Current cockpit indications became unavailable; earlier readings are historical.",
      ],
    };
  }
  return result;
}
