import Ajv from "ajv";
import {
  CHECKLIST_INTENTS,
  COMMS_INTENTS,
  type Intent,
  JESTER_INTENTS,
} from "../contracts/index";
import type {
  InternalToolResponse,
  RioCoordinator,
} from "../coordinator/coordinator";
import type { ProviderToolProposal } from "./provider";

// Intent identifiers come from generated canonical sources. The audited COMMS
// subset, Jester commands and explicit checklist actions are advertised.
const selected = new Set([
  "COMMS.TANKER_REQUEST_REFUEL",
  "COMMS.AWACS_DECLARE",
  "COMMS.AWACS_PICTURE",
  "COMMS.BALL_CALL",
  "COMMS.MARSHAL_CHECKIN",
  "COMMS.GROUND_POWER_ON",
  "COMMS.ATC_INBOUND",
]);
export const SUPPORTED_COMMS = COMMS_INTENTS.filter((id) => selected.has(id));
const indexedJesterIntents = [
  "JESTER.LANTIRN_TRACK_UNIT",
  "JESTER.LANTIRN_TRACK_ZONE",
];
const tuningJesterIntents = ["JESTER.TUNE_ARC182_PRESET", "JESTER.TUNE_TACAN"];
const parameterKeys = ["index", "channel", "band", "mode"];
function forbidParameters(keys: string[]) {
  return { not: { anyOf: keys.map((key) => ({ required: [key] })) } };
}
export const CONVERSATION_TOOLS: Array<{
  type: "function";
  name: string;
  description: string;
  parameters: {
    type: "object";
    properties: Record<string, unknown>;
    required: string[];
    additionalProperties: boolean;
    anyOf?: unknown[];
  };
}> = [
  {
    type: "function" as const,
    name: "execute_comm",
    description:
      "Request a supported communication. Core validates and queues it. A queued outcome confirms admission only, not execution.",
    parameters: {
      type: "object" as const,
      additionalProperties: false,
      properties: {
        intent: { type: "string", enum: SUPPORTED_COMMS },
        recipient: { type: "string", minLength: 1, maxLength: 128 },
        callsign: { type: "string", maxLength: 128 },
        position: { type: "string", maxLength: 256 },
        fuel_state: { type: "string", maxLength: 64 },
      },
      required: ["intent"],
    },
  },
  {
    type: "function" as const,
    name: "execute_checklist",
    description:
      "Perform one explicit pilot checklist action. Core validates the active checklist and current evidence; only executed=true confirms it.",
    parameters: {
      type: "object" as const,
      additionalProperties: false,
      properties: {
        intent: { type: "string", enum: CHECKLIST_INTENTS },
        action: { type: "string", enum: ["start", "advance", "abort"] },
      },
      required: ["intent", "action"],
    },
  },
  {
    type: "function",
    name: "execute_jester",
    description:
      "Request a catalogued Jester command over ICS. Tracking requires index 1..100 for mission units LantirnTarget01..100 or zones LantirnZone01..100; never infer a missing index. Unit/zone modes are mutually exclusive; LANTIRN_STOP_TRACKING releases both. ARC-182 preset tuning requires channel 1..30. TACAN requires channel 1..126, band X/Y and mode TR/AA. Ask for missing parameters rather than infer them. Queued means admitted, not executed.",
    parameters: {
      type: "object",
      additionalProperties: false,
      properties: {
        intent: { type: "string", enum: JESTER_INTENTS },
        index: { type: "integer", minimum: 1, maximum: 100 },
        channel: { type: "integer", minimum: 1, maximum: 126 },
        band: { type: "string", enum: ["X", "Y"] },
        mode: { type: "string", enum: ["TR", "AA"] },
      },
      required: ["intent"],
      anyOf: [
        {
          properties: { intent: { enum: indexedJesterIntents } },
          required: ["index"],
          ...forbidParameters(["channel", "band", "mode"]),
        },
        {
          properties: {
            intent: { const: "JESTER.TUNE_ARC182_PRESET" },
            channel: { maximum: 30 },
          },
          required: ["channel"],
          ...forbidParameters(["index", "band", "mode"]),
        },
        {
          properties: { intent: { const: "JESTER.TUNE_TACAN" } },
          required: ["channel", "band", "mode"],
          ...forbidParameters(["index"]),
        },
        {
          properties: {
            intent: {
              enum: JESTER_INTENTS.filter(
                (id) =>
                  ![...indexedJesterIntents, ...tuningJesterIntents].includes(
                    id,
                  ),
              ),
            },
          },
          ...forbidParameters(parameterKeys),
        },
      ],
    },
  },
];
const validateJester = new Ajv({ allErrors: true }).compile(
  CONVERSATION_TOOLS[2].parameters,
);
const validateComm = new Ajv({ allErrors: true }).compile(
  CONVERSATION_TOOLS[0].parameters,
);
const validateChecklist = new Ajv({ allErrors: true }).compile(
  CONVERSATION_TOOLS[1].parameters,
);
const validators = new Map([
  ["execute_comm", validateComm],
  ["execute_checklist", validateChecklist],
  ["execute_jester", validateJester],
]);
export type ToolDispatcher = Pick<RioCoordinator, "sendToolRequest">;

export function validateProposal(
  proposal: ProviderToolProposal,
): { intent: Intent; args: Record<string, unknown> } | { reason: string } {
  const validate = validators.get(proposal.name);
  if (!validate) return { reason: "UNSUPPORTED_TOOL" };
  if (!validate(proposal.arguments)) return { reason: "INVALID_ARGUMENTS" };
  const { intent, ...args } = proposal.arguments as { intent: Intent } & Record<
    string,
    unknown
  >;
  return { intent, args };
}

/** Preserve Core admission semantics for both conversation transports. */
export function toolOutcome(response: InternalToolResponse) {
  if (response.outcome === "blocked") return "rejected";
  return response.outcome ?? (response.executed ? "executed" : "rejected");
}

export async function dispatchProposal(
  core: ToolDispatcher,
  proposal: ProviderToolProposal,
  authority?: import("../coordinator/coordinator").DispatchAuthority,
  contextChanged?: () => void,
): Promise<string> {
  const validated = validateProposal(proposal);
  if ("reason" in validated) {
    return JSON.stringify({
      success: false,
      outcome: "rejected",
      reason: validated.reason,
    });
  }
  const response = await (authority
    ? core.sendToolRequest(validated.intent, validated.args, authority)
    : core.sendToolRequest(validated.intent, validated.args));
  if (response.blocked_reason === "context_changed") contextChanged?.();
  return JSON.stringify({
    success: response.executed,
    outcome: toolOutcome(response),
    reason: response.blocked_reason,
    trace_id: response.trace_id,
    suggestions: response.suggestions,
  });
}
