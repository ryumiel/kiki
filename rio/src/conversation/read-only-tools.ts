import type {
  ContextSnapshot,
  QueryResult,
} from "../contracts/generated-types";
import type { QueryTransport } from "../core/context-query";
import { MISSION_QUERY_TOOL, parseMissionQuery } from "./mission-query";
import type { ProviderSessionConfig, ProviderToolProposal } from "./provider";

const { loadSchema } = require("../../scripts/load-schema");
const cockpit = loadSchema("context.schema.json").$defs.cockpitQuery;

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
  return name === "query_cockpit" || name === MISSION_QUERY_TOOL.name;
}

/** Only the turn's captured identity enters the wire request, never model identity. */
export function readOnlyQuery(
  proposal: ProviderToolProposal,
  snapshot: ContextSnapshot,
): unknown {
  if (proposal.name === MISSION_QUERY_TOOL.name)
    return parseMissionQuery(proposal.arguments);
  const args = proposal.arguments;
  if (
    !args ||
    typeof args !== "object" ||
    Array.isArray(args) ||
    Object.keys(args).some((k) => k !== "select")
  )
    return null;
  return {
    kind: "cockpit",
    aircraft_id: snapshot.aircraft?.id ?? "unknown",
    profile_revision: snapshot.aircraft?.profile_revision ?? "unknown",
    select: (args as { select?: unknown }).select,
  };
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
