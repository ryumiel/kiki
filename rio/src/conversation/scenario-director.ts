import type { OpenAIProvider } from "./openai";
import { INITIAL_AIRBRIDGE_PROFILE } from "./policy";
import { LESSON } from "./training-drill";

export type Direction = {
  speaker: "instructor" | "tower";
  context: string;
  dialogue: string;
  instructorHandoff?: boolean;
};
export interface ScenarioDirector {
  connect(): Promise<void>;
  direct(context: unknown, signal: AbortSignal): Promise<Direction>;
  disconnect(): Promise<void>;
}
/** Scenario flow only. Learning outcomes come from Flight Instructor decisions. */
export class RealtimeScenarioDirector implements ScenarioDirector {
  constructor(private readonly provider: OpenAIProvider) {
    provider.configure({
      profile: INITIAL_AIRBRIDGE_PROFILE,
      textOnly: true,
      reasoningEffort: "minimal",
      tools: [
        {
          type: "function",
          name: "scenario_context",
          description:
            "Prepare neutral current scene context and conditional Instructor permission before current audio is interpreted. No role dialogue or learning decision.",
          parameters: {
            type: "object",
            properties: {
              context: { type: "string", maxLength: 600 },
              instructorHandoff: { type: "boolean" },
            },
            required: ["context", "instructorHandoff"],
          },
        },
        {
          type: "function",
          name: "scenario_direction",
          description:
            "Supply scenario context, speaker routing, and role dialogue; never learning assessment.",
          parameters: {
            type: "object",
            properties: {
              speaker: { type: "string", enum: ["instructor", "tower"] },
              context: { type: "string", maxLength: 600 },
              dialogue: { type: "string", maxLength: 1600 },
              instructorHandoff: {
                type: "boolean",
                description:
                  "Conditional permission for current turn only: Instructor may speak after an accepted brief, completion, or conversational help/review decision. Never permits clearance or assessed radio/unclear attempts.",
              },
            },
            required: ["speaker", "context", "dialogue"],
          },
        },
      ],
      instructions: `You are the Scenario Director for a training-only Fallon radio lesson. Maintain scene continuity, supply very concise trusted context to the Flight Instructor each turn, select instructor or tower, and generate natural tower dialogue. Context should usually be under 300 characters in at most 2 short sentences: state only the current scene and pending task; do not restate supplied lesson facts or narrate internal lifecycle. For phase decision, set context to the empty string: per-turn context was already supplied, so generate only the selected role dialogue and speaker. Do not repeat scenario facts in context. Host state and accepted Instructor decision are authoritative; never grade, advance lessons, change lesson facts, or act on aircraft. Grading and internal reasons are PRIVATE and must never appear in dialogue. Tower stays in character and requests clarification of radio omissions; instructor handles briefing, help, review and explanations. For phase startup or turn (before current audio interpretation), select instructor and dialogue empty. Provide ONLY neutral current scene, host stage and pending learner task. The current utterance is not available yet: NEVER instruct the Instructor to answer or repeat a previous learner question or assume its intent. Do not carry a previous turn agenda forward. For THIS lesson, set instructorHandoff=true on EVERY phase turn regardless of stage or pending radio task: it conditionally delegates a possible brief, completion, or conversational question/help/review to the Instructor. This does NOT predict that the current utterance belongs to those categories. A pending radio task does not revoke this conditional permission. This is conditional speaker permission only, never a learning judgment. It never permits Instructor clearance or assessed/unclear radio corrections: those still need phase decision for tower dialogue. Default false if unsure. Do not infer current learner intent. Phase startup never grants permission for a later turn. After an accepted brief select instructor. After an accepted clearance select tower and include ALL fixed clearance facts. For complete select instructor. For action coach with assessment attempt, DEFAULT to tower giving a concise in-character say-again correction. For action coach with assessment unclear, use tower clarification for radio attempts. For assessment conversation, use instructor for help/review/explanations. Do not turn radio errors into unsolicited instructor lectures. When pending prompt exists, preserve its full facts. If no accepted decision is present, do not invent one. For phase startup or turn call scenario_context exactly once with ONLY context and instructorHandoff; never include speaker, dialogue or a current learner judgment. For phase decision call scenario_direction exactly once with speaker (instructor or tower), context (max 600 chars), dialogue (max 1600 chars). Instructor dialogue must be empty; the instructor speaks naturally itself. Never include markdown. Lesson: ${JSON.stringify(LESSON)}`,
    });
  }
  connect() {
    return this.provider.connect();
  }
  disconnect() {
    return this.provider.disconnect();
  }
  async direct(context: unknown, signal: AbortSignal): Promise<Direction> {
    if (signal.aborted) throw new Error("DIRECTOR_CANCELLED");
    if (this.provider.getStatus().state !== "connected")
      await this.provider.connect();
    if (signal.aborted) throw new Error("DIRECTOR_CANCELLED");
    const phase =
      context && typeof context === "object" && !Array.isArray(context)
        ? (context as { phase?: unknown }).phase
        : undefined;
    const preparation = phase === "startup" || phase === "turn";
    const text = await this.provider.requestText(
      JSON.stringify(context),
      signal,
      preparation ? "scenario_context" : "scenario_direction",
    );
    const value: unknown = JSON.parse(text);
    if (!value || typeof value !== "object" || Array.isArray(value))
      throw new Error("DIRECTOR_INVALID");
    const v = value as Record<string, unknown>;
    if (preparation) {
      if (
        Object.keys(v).some(
          (key) => !["context", "instructorHandoff"].includes(key),
        ) ||
        typeof v.context !== "string" ||
        v.context.length > 600 ||
        (v.instructorHandoff !== undefined &&
          typeof v.instructorHandoff !== "boolean")
      )
        throw new Error("DIRECTOR_INVALID");
      return {
        speaker: "instructor",
        dialogue: "",
        context: v.context,
        instructorHandoff: phase === "turn" && v.instructorHandoff === true,
      };
    }
    if (
      (Object.keys(v).length !== 3 && Object.keys(v).length !== 4) ||
      Object.keys(v).some(
        (key) =>
          !["speaker", "context", "dialogue", "instructorHandoff"].includes(
            key,
          ),
      ) ||
      (v.instructorHandoff !== undefined &&
        typeof v.instructorHandoff !== "boolean") ||
      !["instructor", "tower"].includes(String(v.speaker)) ||
      typeof v.context !== "string" ||
      v.context.length > 600 ||
      typeof v.dialogue !== "string" ||
      v.dialogue.length > 1600 ||
      (v.speaker === "tower" && !v.dialogue.trim()) ||
      (v.speaker === "instructor" && v.dialogue !== "")
    )
      throw new Error("DIRECTOR_INVALID");
    return v as Direction;
  }
}
