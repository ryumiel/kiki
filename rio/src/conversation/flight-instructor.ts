import type { OpenAIProvider } from "./openai";
import { INITIAL_AIRBRIDGE_PROFILE } from "./policy";
import { LESSON, TRAINING_ACCEPTANCE_POLICY } from "./training-drill";
export type PrivateAssessment = {
  summary: string;
  result: "correct" | "needs_practice" | "unclear" | "conversation";
};
export interface FlightInstructorAssessment {
  connect(): Promise<void>;
  observe(context: unknown): void;
  assess(context: unknown, signal: AbortSignal): Promise<PrivateAssessment>;
  disconnect(): Promise<void>;
}
/** Private semantic evidence, physically isolated from the audible Instructor session. */
export class RealtimeFlightInstructorAssessment
  implements FlightInstructorAssessment
{
  constructor(private readonly provider: OpenAIProvider) {
    provider.configure({
      profile: INITIAL_AIRBRIDGE_PROFILE,
      textOnly: true,
      reasoningEffort: "minimal",
      tools: [
        {
          type: "function",
          name: "private_assessment",
          description:
            "Privately assess current shared transcript by meaning, without changing the scenario.",
          parameters: {
            type: "object",
            properties: {
              summary: { type: "string", maxLength: 600 },
              result: {
                type: "string",
                enum: ["correct", "needs_practice", "unclear", "conversation"],
              },
            },
            required: ["summary", "result"],
          },
        },
      ],
      instructions: `You are the private Flight Instructor assessor for a training-only Fallon lesson. Assess ONLY the current released shared transcript semantically. You cannot hear pronunciation from this text; do not claim acoustic evaluation. Partial transcripts are provisional, never assessed. Host scene and lesson facts are authoritative. The shared acceptance policy applies to both semantic roles. Local reference evidence is PRIVATE advisory, never a correctness veto or proof of correctness; matched patterns may occur in negated/conflicting speech and missing patterns may be semantic equivalents: ready to depart equals ready for departure, cleared to take off equals cleared for takeoff. Judge one current attempt, never accumulate omitted fields. Questions, help, review and bypass requests are conversation. Unclear transcript is not learner error. Return private_assessment once with concise summary and result. You have no progression authority and cannot undo delivered tower dialogue. Never generate public speech or Core/DCS actions. Lesson: ${JSON.stringify(LESSON)} Shared acceptance policy: ${JSON.stringify(TRAINING_ACCEPTANCE_POLICY)}`,
    });
  }
  connect() {
    return this.provider.connect();
  }
  disconnect() {
    return this.provider.disconnect();
  }
  observe(context: unknown) {
    this.provider.updateContext({
      channel: null,
      state: JSON.stringify(context),
    });
  }
  async assess(
    context: unknown,
    signal: AbortSignal,
  ): Promise<PrivateAssessment> {
    if (signal.aborted) throw new Error("ASSESSMENT_CANCELLED");
    if (this.provider.getStatus().state !== "connected")
      await this.provider.connect();
    if (signal.aborted) throw new Error("ASSESSMENT_CANCELLED");
    const v = JSON.parse(
      await this.provider.requestText(
        JSON.stringify(context),
        signal,
        "private_assessment",
      ),
    ) as Record<string, unknown>;
    if (
      !v ||
      typeof v !== "object" ||
      Array.isArray(v) ||
      Object.keys(v).length !== 2 ||
      typeof v.summary !== "string" ||
      v.summary.length > 600 ||
      !["correct", "needs_practice", "unclear", "conversation"].includes(
        String(v.result),
      )
    )
      throw new Error("ASSESSMENT_INVALID");
    return v as PrivateAssessment;
  }
}
