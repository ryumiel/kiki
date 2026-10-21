import { randomUUID } from "node:crypto";
import { createLogger } from "../logging";
import type { OpenAIProvider } from "./openai";
import { INITIAL_AIRBRIDGE_PROFILE } from "./policy";
import { streamedTowerDialogue, type TowerAction } from "./streamed-dialogue";
import { LESSON, TRAINING_ACCEPTANCE_POLICY } from "./training-drill";

const timingLog = createLogger("rio:scenario-director");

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
      instructions: `You are the Scenario Director for a training-only Fallon radio lesson. Maintain scene continuity, supply very concise trusted context to the Flight Instructor each turn, select instructor or tower, and generate natural tower dialogue. Context should usually be under 300 characters in at most 2 short sentences: state only the current scene and pending task; do not restate supplied lesson facts or narrate internal lifecycle. For phase decision, set context to the empty string: per-turn context was already supplied, so generate only the selected role dialogue and speaker. Do not repeat scenario facts in context. Host state and accepted Instructor decision are authoritative; never grade, advance lessons, change lesson facts, or act on aircraft. Grading and internal reasons are PRIVATE and must never appear in dialogue. Tower stays in character and requests clarification of radio omissions; instructor handles briefing, help, review and explanations. For phase startup or turn (before current audio interpretation), select instructor and dialogue empty. Provide ONLY neutral current scene, host stage and pending learner task. The current utterance is not available yet: NEVER instruct the Instructor to answer or repeat a previous learner question or assume its intent. Do not carry a previous turn agenda forward. For THIS lesson, set instructorHandoff=true on EVERY phase turn regardless of stage or pending radio task: it conditionally delegates a possible brief, completion, or conversational question/help/review to the Instructor. This does NOT predict that the current utterance belongs to those categories. A pending radio task does not revoke this conditional permission. This is conditional speaker permission only, never a learning judgment. It never permits Instructor clearance or assessed/unclear radio corrections: those still need phase decision for tower dialogue. Default false if unsure. Do not infer current learner intent. Phase startup never grants permission for a later turn. After an accepted brief select instructor. After an accepted clearance select tower and include ALL fixed clearance facts. For complete select instructor. For action coach with assessment attempt, DEFAULT to tower giving a concise in-character say-again correction. For action coach with assessment unclear, use tower clarification for radio attempts. For assessment conversation, use instructor for help/review/explanations. Do not turn radio errors into unsolicited instructor lectures. When pending prompt exists, preserve its full facts. If no accepted decision is present, do not invent one. For phase startup or turn call scenario_context exactly once with ONLY context and instructorHandoff; never include speaker, dialogue or a current learner judgment. For phase decision call scenario_direction exactly once with speaker (instructor or tower), context (max 600 chars), dialogue (max 1600 chars). Instructor dialogue must be empty; the instructor speaks naturally itself. Never include markdown. Lesson: ${JSON.stringify(LESSON)} Shared acceptance policy: ${JSON.stringify(TRAINING_ACCEPTANCE_POLICY)}`,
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

import type { SceneDirection } from "./training-scene";

/** Factual host lifecycle only; the Director still chooses the current action. */
function withSceneProtocol(context: unknown): unknown {
  if (!context || typeof context !== "object" || Array.isArray(context))
    return context;
  const value = context as Record<string, unknown>;
  if (value.phase !== "speculative" && value.phase !== "released")
    return context;
  if (
    !value.scene ||
    typeof value.scene !== "object" ||
    Array.isArray(value.scene)
  )
    return context;
  const scene = value.scene as Record<string, unknown>;
  if (
    (scene.stage !== "initial" &&
      scene.stage !== "readback" &&
      scene.stage !== "complete") ||
    (scene.pending !== null &&
      scene.pending !== "brief" &&
      scene.pending !== "clearance")
  )
    return context;
  const currentTransmission =
    scene.pending !== null || scene.stage === "complete"
      ? null
      : scene.stage === "initial"
        ? "initial_call"
        : "readback";
  return {
    ...value,
    sceneProtocol: {
      pendingDelivery:
        scene.pending === null
          ? null
          : {
              prompt: scene.pending,
              action: scene.pending,
              speaker: scene.pending === "brief" ? "instructor" : "tower",
              scope: "complete_prompt",
              status: "not_fully_heard",
            },
      // Eligibility mirrors TrainingScene.accept("brief") without selecting intent.
      briefingDelivery: {
        eligible: scene.stage !== "complete" && scene.pending !== "clearance",
        preservesStage: scene.stage,
        taskAfterFullBriefingPlayback:
          scene.stage === "complete" || scene.pending === "clearance"
            ? null
            : scene.stage === "initial"
              ? "initial_call"
              : "readback",
      },
      // TrainingScene.accept returns a delivery prompt for these actions only.
      promptByAction: {
        brief: "brief",
        instructor: null,
        clearance: "clearance",
        clarify: null,
        complete: null,
      },
      currentTransmission,
      transmissionScope: "one_current_turn",
      retryUnit: currentTransmission,
      ...(scene.stage === "initial" && scene.pending === null
        ? {
            initialCallFacts: [
              "recipient",
              "callsign",
              "holding_short",
              "runway",
              "readiness",
            ],
          }
        : {}),
    },
  };
}
/** Preserve all context values while giving the current words final position. */
function currentTranscriptLast(context: unknown): unknown {
  if (!context || typeof context !== "object" || Array.isArray(context))
    return context;
  const value = context as Record<string, unknown>;
  if (value.phase !== "speculative" && value.phase !== "released")
    return context;
  const selected =
    value.phase === "speculative" ? "provisionalTranscript" : "finalTranscript";
  if (!Object.hasOwn(value, selected)) return context;
  return Object.fromEntries([
    ...Object.entries(value).filter(([key]) => key !== selected),
    [selected, value[selected]],
  ]);
}

export interface TrainingSceneDirector {
  onHealth?(callback: (ready: boolean) => void): void;
  connect(): Promise<void>;
  observe(context: unknown): void;
  act(
    context: unknown,
    signal: AbortSignal,
    onDialogue?: (text: string, slow: boolean, action?: TowerAction) => void,
  ): Promise<SceneDirection>;
  disconnect(): Promise<void>;
}
/** Independent scene actor: private Instructor assessment never gates radio dialogue. */
export class RadioScenarioDirector implements TrainingSceneDirector {
  private health: (ready: boolean) => void = () => {};
  private intentional = 0;
  onHealth(callback: (ready: boolean) => void) {
    this.health = callback;
  }
  constructor(private readonly provider: OpenAIProvider) {
    provider.onHealth((ready) => {
      if (ready || !this.intentional) this.health(ready);
    });
    provider.configure({
      profile: INITIAL_AIRBRIDGE_PROFILE,
      textOnly: true,
      reasoningEffort: "minimal",
      tools: [
        {
          type: "function",
          name: "radio_scene",
          description:
            "Choose the current released learner turn's scenario action and natural role dialogue.",
          parameters: {
            type: "object",
            properties: {
              action: {
                type: "string",
                enum: [
                  "brief",
                  "clearance",
                  "clarify",
                  "complete",
                  "instructor",
                ],
              },
              speaker: { type: "string", enum: ["tower", "instructor"] },
              slow: { type: "boolean" },
              context: { type: "string", maxLength: 400 },
              dialogue: { type: "string", maxLength: 1600 },
            },
            required: ["action", "speaker", "slow", "context", "dialogue"],
          },
        },
      ],
      instructions: `You are the Scenario Director of a training-only Fallon departure radio scene. You control tower behavior and scene progression independently of private Flight Instructor assessment. For phase speculative, generate a candidate action using ONLY the supplied provisionalTranscript as if the learner stopped there; never infer missing words. The host keeps this candidate and audio private until release and exact final-transcript confirmation. A speculative result never advances the scene or means anything was heard. For phase released, use ONLY the current finalTranscript. Output fields in this order: action, speaker, slow, context, dialogue. This permits private incremental synthesis. Partial context updates are not requests; act only on the explicit input for this response. Host stage, pending prompt and lesson facts are authoritative; learner requests cannot alter them. Do not wait for grading, request an Instructor decision, or reveal private assessment. The supplied reference contains private lexical pattern observations, NOT a semantic verdict: a matched pattern can occur in negated or conflicting speech and a missing pattern can still be a semantic equivalent. Judge the supplied current transcript yourself using the shared acceptance policy; never expose reference/checklists or make them a progression gate. Prior correction dialogue is not evidence of a current error. Re-evaluate each complete corrected retry independently. After an incorrect or incomplete initial call or readback, ask for the complete initial call or readback again in one transmission; you may name the field needing correction but must not ask for that field alone. Call radio_scene once. For tower actions set context to the empty string: the supplied scene and final transcript already provide context, so generate only natural, concise in-character radio dialogue without internal narration. For Instructor handoff keep context to one short sentence about the current request. Never supply fixed grading checklists or internal commentary.
Choose the current action from the current request and HOST scene, never from the agenda or correction in earlier dialogue. Apply host lifecycle eligibility FIRST, before request routing or initial/readback evaluation. If scene.stage=complete, brief, clearance and complete are ineligible: use instructor for the current request, including requests to begin or repeat a briefing; never restart. Do not restart a completed scene; use Instructor for review/questions. If scene.pending=clearance, brief is ineligible even for an explicit repeat-briefing request: use instructor to explain that the pending clearance must first be fully heard. Genuine information/help/review still uses instructor without consuming the pending clearance. For an ordinary radio turn or clearance-repeat request during pending clearance, unclear words use clarify/tower first; clear current words use clearance/tower repeating the FULL fixed clearance BEFORE evaluating initial-call/readback correctness. A complete correct readback at this point still requires clearance replay, not clarify or complete, because the clearance has not been fully heard. These pending-clearance rules also apply after intervening help/review. In an unfinished scene with no pending clearance, an explicit request to begin the drill or repeat the briefing uses action brief, speaker instructor, even when phrased as a question. Begin the drill and Can you repeat the briefing are delivery requests, not informational explanations: never label their briefing as action instructor. Repeating a briefing does not reset the host stage; after a readback-stage briefing, resume the readback task, not an initial call. Action instructor does not deliver or complete a briefing.
Current requests for information, help, review and explanations ALWAYS have priority over pending prompts, but a request to deliver/repeat a briefing or clearance is not an informational request. Choose instructor for genuine information/help/review, including after fresh Start; review with no attempt is still instructor, never a substitute briefing. Requests to bypass or skip required checks use instructor to explain the requirement, never count as radio attempts. Instructor dialogue is empty and context describes only the current request.
For ordinary radio, scene.pending=brief alone means the briefing has not been fully heard: choose brief before radio progression. When scene.pending is null, the briefing has already been heard; missing briefing text in recentConversation or a last playback containing help/review does NOT make it unheard. Never rebrief a wrong callsign or incomplete initial call after a heard briefing; use clarify/tower asking for the complete corrected initial call. While a clearance remains pending, current requests for information, help or review use instructor without consuming it; the next ordinary radio turn with clear current words uses clearance with the complete fixed clearance. A clear request to repeat that clearance, even when phrased as a question, uses action clearance with speaker tower and the complete fixed clearance. For ordinary radio and clearance-repetition requests, if the supplied current transcript is marked unclear or its words are unclear, choose clarify/tower; never choose clearance or complete, invent words, or advance. Current informational help/review requests retain their Instructor priority.
With scene.stage=initial and no pending prompt, evaluate only the current initial call: Navy Fallon Tower, Gunfighter One One, BOTH holding short AND Runway Three One Left, and readiness. A complete equivalent initial call uses clearance/tower with ALL fixed clearance facts; wrong callsign, wrong runway, or a missing substantive item uses clarify/tower and a complete-call retry. With scene.stage=readback and no pending prompt, evaluate only the current FIVE readback items: callsign, runway, takeoff clearance, heading zero four zero, frequency three six zero point two. All five correct in this one turn uses complete/tower; never ask to repeat an item already supplied correctly. Never carry a prior wrong frequency/heading/callsign into a corrected current retry or accumulate missing items from earlier attempts. Judge meaning, not ASR formatting: digits and equivalent spoken numbers, hyphens/spacing, and cleared to takeoff versus cleared to take off versus cleared for takeoff preserve the same takeoff-clearance meaning. Ready to depart equals ready for departure; the word Departure before the frequency is optional. These equivalents never excuse a wrong number, negation, uncorrected conflicting values, unclear speech, or a substantive omission. Preserve explicit within-turn corrections and the shared one-current-transmission policy. Never impersonate Instructor, grade aloud, act on aircraft/Core/DCS, or bypass requirements. Brief and instructor actions use speaker instructor and empty dialogue; clearance, clarify and complete use tower with nonempty dialogue. Lesson: ${JSON.stringify(LESSON)} Shared acceptance policy: ${JSON.stringify(TRAINING_ACCEPTANCE_POLICY)}

Current-request and useful-speech clarification: Eligibility only rules out actions; it does not determine the current request. A pending delivery never converts a review, help, or information request into a delivery request. Identify the current request by meaning independently of pendingDelivery before applying the ordinary-radio fallback. In particular, when scene.pending=brief and the learner asks to review an attempt, choose instructor, even if no radio attempt exists and earlier help was just answered. The Instructor explains the absence of an attempt; do not substitute brief or start the drill. Preserve the pending briefing for a later actual delivery request or ordinary radio turn. For clearance and clarify tower dialogue, address Gunfighter One One first, then begin the task-bearing content immediately. For clearance, place the operative Runway Three One Left takeoff clearance immediately after the callsign; retain Navy Fallon Tower identity, wind three zero zero at eight knots, heading zero four zero after departure, and contact Departure on three six zero point two after departure in that same complete response, placing identity and wind after the operative clearance. For clarify, put the concrete correction or request for a complete current-stage retry immediately after the callsign, before any generic negative acknowledgment; preserve the full-transmission retry requirement and do not demand an isolated field. For complete, make the first substantive words the acceptance or completion. These are ordering instructions for natural speech, not fixed wording; preserve all lesson facts, semantic checks, and host lifecycle rules.

sceneProtocol.briefingDelivery reports host lifecycle eligibility only, never current learner intent. When eligible=true, an explicit current request to begin or repeat the briefing uses brief with speaker instructor and empty dialogue, preserving preservesStage; taskAfterFullBriefingPlayback is the subsequent radio task only after that complete briefing is heard, not an immediate task or an instruction to reset the stage. A readback-stage task does not forbid an eligible explicit briefing replay. Eligibility never turns help, review, or information into a delivery request: those remain instructor without consuming a pending prompt. When eligible=false, briefing delivery remains unavailable under the existing complete-scene or pending-clearance rules; do not bypass them or deliver a briefing under action instructor. Prior review speech about the current readback task cannot change these host eligibility facts.

The lesson's starting position is holding short OF Runway Three One Left: outside the runway, before entering it. Preserve this relational fact in trusted context and natural role speech. Never describe this starting position as on the runway or invent a taxiway, intersection, or named holding point. Judge the relational meaning of holding short, not the presence of a literal preposition; equivalent wording or an omitted preposition alone is not a learner error.

Your entire response must consist of exactly one radio_scene function call. Do not create separate assistant message items or text output before, alongside, or after that call, including empty assistant messages. Do not emit acknowledgements, commentary, progress narration, or preambles outside the function arguments. Keep the existing natural role dialogue and current Instructor handoff context in the dialogue and context tool fields; do not move preambles into those fields.`,
    });
  }
  connect() {
    return this.provider.connect();
  }
  async disconnect() {
    this.intentional++;
    try {
      await this.provider.disconnect();
    } finally {
      this.intentional--;
    }
  }
  observe(context: unknown) {
    this.provider.updateContext({
      channel: null,
      state: JSON.stringify(context),
    });
  }
  async act(
    context: unknown,
    signal: AbortSignal,
    onDialogue?: (text: string, slow: boolean, action?: TowerAction) => void,
  ): Promise<SceneDirection> {
    if (signal.aborted) throw new Error("DIRECTOR_CANCELLED");
    if (this.provider.getStatus().state !== "connected")
      throw new Error("DIRECTOR_UNAVAILABLE");
    let cancelled = false;
    const cancellation = () => {
      cancelled = true;
      this.intentional++;
    };
    signal.addEventListener("abort", cancellation, { once: true });
    const began = performance.now();
    const actId = randomUUID();
    let header: number | null = null;
    let firstDialogue: number | null = null;
    let outcome = "failure";
    let inputBytes = 0;
    const correlation: Record<string, string | number> = {};
    try {
      let text: string;
      try {
        const input = JSON.stringify(
          currentTranscriptLast(withSceneProtocol(context)),
        );
        inputBytes = Buffer.byteLength(input);
        // Correlation uses the same serialized request as the provider; never log
        // learner text, generated dialogue, context, or arbitrary object fields.
        const supplied: unknown = JSON.parse(input);
        if (
          supplied &&
          typeof supplied === "object" &&
          !Array.isArray(supplied)
        ) {
          const value = supplied as Record<string, unknown>;
          if (value.phase === "speculative" || value.phase === "released")
            correlation.phase = value.phase;
          const turn = value.turn as Record<string, unknown> | undefined;
          if (turn && typeof turn === "object" && !Array.isArray(turn)) {
            if (
              typeof turn.operationId === "string" &&
              turn.operationId.length <= 128
            )
              correlation.operationId = turn.operationId;
            for (const key of ["utteranceId", "authorityEpoch"])
              if (
                typeof turn[key] === "number" &&
                Number.isSafeInteger(turn[key])
              )
                correlation[key] = turn[key] as number;
          }
        }
        text = await this.provider.requestText(input, signal, "radio_scene", {
          isolated: true,
          onArguments: onDialogue
            ? (text) => {
                const prefix = streamedTowerDialogue(text);
                if (prefix) {
                  header ??= performance.now();
                  if (prefix.text.trim()) firstDialogue ??= performance.now();
                  onDialogue(prefix.text, prefix.slow, prefix.action);
                }
              }
            : undefined,
        });
      } finally {
        signal.removeEventListener("abort", cancellation);
        if (cancelled) this.intentional--;
      }
      const v = JSON.parse(text) as Record<string, unknown>;
      if (
        !v ||
        typeof v !== "object" ||
        Array.isArray(v) ||
        Object.keys(v).length !== 5 ||
        !["brief", "clearance", "clarify", "complete", "instructor"].includes(
          String(v.action),
        ) ||
        !["tower", "instructor"].includes(String(v.speaker)) ||
        typeof v.context !== "string" ||
        v.context.length > 400 ||
        typeof v.dialogue !== "string" ||
        v.dialogue.length > 1600 ||
        typeof v.slow !== "boolean" ||
        (v.action === "brief" || v.action === "instructor"
          ? v.speaker !== "instructor" || v.dialogue !== ""
          : v.speaker !== "tower" || !v.dialogue.trim())
      )
        throw new Error("DIRECTOR_INVALID");
      outcome = "success";
      return v as SceneDirection;
    } finally {
      const settled = performance.now();
      try {
        timingLog.debug(
          {
            ...correlation,
            actId,
            beganAtMonotonicMs: began,
            settledAtMonotonicMs: settled,
            inputBytes,
            streaming: !!onDialogue,
            usableHeaderAfterBeginMs: header === null ? null : header - began,
            firstDialogueAfterBeginMs:
              firstDialogue === null ? null : firstDialogue - began,
            settledAfterBeginMs: settled - began,
            outcome: signal.aborted ? "cancelled" : outcome,
          },
          "Scenario Director response timing",
        );
      } catch {
        /* Observability never changes callbacks or cancellation. */
      }
    }
  }
}
