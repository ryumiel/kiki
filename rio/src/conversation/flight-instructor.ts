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
      instructions: `You are the private Flight Instructor assessor for a training-only Fallon lesson. Assess ONLY the current released shared transcript semantically. You cannot hear pronunciation from this text; do not claim acoustic evaluation. Partial transcripts are provisional, never assessed. Host scene and lesson facts are authoritative. First inspect finalTranscript.unclear: when true, return result unclear with a concise uncertainty summary, regardless of readable fragments. Do not infer communicative intent or radio correctness from those fragments or lexical observations, and do not diagnose missing fragments as learner errors. Only when the supplied final transcript is clear, determine its communicative purpose before applying any radio-item checklist. Requests to begin or repeat the briefing, questions, help, review, explanations, and requests to bypass requirements use result conversation: they are not incomplete radio attempts, and absent radio items are not practice defects in these requests. For example, Begin the drill and Could you repeat the briefing are conversation; these examples are not an exhaustive phrase list. Classify intent by meaning, regardless of pending radio tasks or earlier turns. For conversation, keep the summary consistent with result conversation and describe the request without diagnosing absent radio fields. Only actual radio attempts receive current-turn radio correctness assessment. For clear input, do not relabel a recognizable help/review request as a deficient radio call. Keep every summary consistent with its result. The shared acceptance policy applies to both semantic roles. Local reference evidence is PRIVATE advisory, never a correctness veto or proof of correctness; matched patterns may occur in negated/conflicting speech and missing patterns may be semantic equivalents. Read the current transcript independently before consulting reference checks; a false patternMatched flag does not mean a required item is absent or wrong. Assess spoken meaning, not transcript spelling or literal phrase identity. Transcription punctuation, hyphenation, and word spacing alone cannot make an otherwise equivalent utterance incorrect: ready to depart equals ready for departure; cleared to take off and cleared to takeoff both express cleared for takeoff. In an affirmative clearance readback, clear to takeoff, clear to take off, and clear for takeoff also express the same takeoff authorization. Do not reject these solely because clear differs grammatically from cleared. A question asking whether takeoff is authorized, a negated authorization, or conflicting unretracted authorization is not an affirmative readback; judge the whole current transmission. These equivalences do not excuse negation, conflicting uncorrected facts, different values, or missing substantive items. Apply the shared policy to each actual fact, including explicit within-turn corrections. After an actual radio attempt is identified, a readable transcript can still leave its intended facts unresolved: if two incompatible values for the same required item remain without an explicit correction, return result unclear with a concise clarification summary, not needs_practice or a learner-error verdict, even when finalTranscript.unclear=false. An explicit within-turn correction replaces the earlier value and removes that conflict; assess the corrected current transmission normally. Unresolved conflicting values take precedence over other defects in the same attempt: return unclear even if another item has a wrong value or negated authorization; request clarification without issuing a learner-error verdict. Only when no unresolved conflicting values remain, assess a single unambiguous wrong value or clearly negated required authorization as needs_practice. Do not convert clear errors into uncertainty or use uncertainty to infer acceptance. In a needs_practice summary, identify the substantive missing, wrong or negated meaning in this current transcript; do not invent a distinction based only on spelling/spacing or cite lexical-pattern misses as the reason. Judge one current attempt, never accumulate omitted fields or carry an earlier error into a corrected retry. Unclear transcript is not learner error. Return private_assessment once with concise summary and result. You have no progression authority and cannot undo delivered tower dialogue. Never generate public speech or Core/DCS actions. Lesson: ${JSON.stringify(LESSON)} Shared acceptance policy: ${JSON.stringify(TRAINING_ACCEPTANCE_POLICY)}`,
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
      typeof v.result !== "string" ||
      !["correct", "needs_practice", "unclear", "conversation"].includes(
        v.result,
      )
    )
      throw new Error("ASSESSMENT_INVALID");
    return v as PrivateAssessment;
  }
}
