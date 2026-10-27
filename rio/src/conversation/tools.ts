import Ajv from "ajv";
import {
  CHECKLIST_INTENTS,
  COMMS_INTENTS,
  type Intent,
} from "../contracts/index";
import type {
  InternalToolResponse,
  RioCoordinator,
} from "../coordinator/coordinator";
import type { ProviderToolProposal } from "./provider";

// Intent identifiers come from generated canonical sources. The audited COMMS
// subset and explicit checklist actions are advertised; system actions are not.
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
export const CONVERSATION_TOOLS = [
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
];
const validateComm = new Ajv({ allErrors: true }).compile(
  CONVERSATION_TOOLS[0].parameters,
);
const validateChecklist = new Ajv({ allErrors: true }).compile(
  CONVERSATION_TOOLS[1].parameters,
);
export type ToolDispatcher = Pick<RioCoordinator, "sendToolRequest">;

export function validateProposal(
  proposal: ProviderToolProposal,
): { intent: Intent; args: Record<string, unknown> } | { reason: string } {
  const validate =
    proposal.name === "execute_comm"
      ? validateComm
      : proposal.name === "execute_checklist"
        ? validateChecklist
        : null;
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
): Promise<string> {
  const validated = validateProposal(proposal);
  if ("reason" in validated) {
    return JSON.stringify({
      success: false,
      outcome: "rejected",
      reason: validated.reason,
    });
  }
  const response = await core.sendToolRequest(validated.intent, validated.args);
  return JSON.stringify({
    success: response.executed,
    outcome: toolOutcome(response),
    reason: response.blocked_reason,
    trace_id: response.trace_id,
    suggestions: response.suggestions,
  });
}
