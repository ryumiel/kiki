import { randomUUID } from "node:crypto";
import { createLogger } from "../logging";
import type {
  FlightInstructorAssessment,
  PrivateAssessment,
} from "./flight-instructor";
import type { LiveTranscription } from "./live-transcription";
import { PcmPacer } from "./pcm-pacer";
import type {
  ConversationProvider,
  NativeAudioEvent,
  NativeConversationProvider,
  NativeTranscriptEvent,
  NativeTurnIdentity,
  ProviderContext,
  ProviderSessionConfig,
} from "./provider";
import { RoleAudioPrefetch } from "./role-audio-prefetch";
import type { RoleVoiceProvider } from "./role-voice";
import type { TrainingSceneDirector } from "./scenario-director";
import {
  LESSON,
  TRAINING_ACCEPTANCE_POLICY,
  type TrainingAdvisoryEvidence,
  trainingAdvisoryEvidence,
} from "./training-drill";
import {
  type SceneDirection,
  type TowerSceneAction,
  TrainingScene,
} from "./training-scene";

const log = createLogger("rio:training-directed");

type DirectorJob = {
  controller: AbortController;
  text: string;
  settled: boolean;
  audio: RoleAudioPrefetch;
  result: Promise<SceneDirection | null>;
  header: { action: TowerSceneAction; slow: boolean } | null;
  armed: boolean;
  admitted: boolean;
  earlyHeader: { action: TowerSceneAction; slow: boolean } | null;
  earlyPlayback: Promise<void> | null;
};
/** Preserve numeric tokens verbatim: signed/decimal values must not collapse. */
export function normalizeSpeculativeTranscript(text: string): string {
  return text
    .toLowerCase()
    .split(/\s+/)
    .map((token) =>
      /\p{N}/u.test(token) ? token : token.replace(/[^\p{L}\s]/gu, " "),
    )
    .join(" ")
    .replace(/\s+/g, " ")
    .trim();
}

/** A scheduling hint only: unusual/unfinished words still receive final inference.
 * Wait for an ASR sentence boundary or a plausible conversational ending.
 * Never use field correctness or reference grading to admit speculation.
 */
function completeLookingPartial(text: string): boolean {
  const normalized = normalizeSpeculativeTranscript(text);
  if (/^(?:begin|start) (?:the )?drill(?: please)?$/.test(normalized))
    return true;
  if (/^(?:help|review|repeat|say again|speak slower)(?:\s|$)/.test(normalized))
    return /[.!?]["'”’)]*\s*$/u.test(text);
  if (text.split(/\s+/).length < 5) return false;
  const readyEnding =
    /\bready (?:for (?:departure|takeoff)|to depart)(?: please)?$/.test(
      normalized,
    );
  // ASR can punctuate each radio clause separately. A recipient/callsign or
  // runway clause ending in a period is not a useful complete candidate.
  if (
    /\b(?:tower|runway|holding short|cleared for takeoff|heading)\b/.test(
      normalized,
    )
  ) {
    return (
      readyEnding ||
      /(?:\b(?:point|decimal)\s+(?:\d+|[a-z]+)|\b\d{2,3}\.\d{1,3})[.!?]?$/i.test(
        text,
      )
    );
  }
  return readyEnding || /[.!?]["'”’)]*\s*$/u.test(text);
}

type Turn = {
  identity: NativeTurnIdentity;
  controller: AbortController;
  released: boolean;
  beganMonotonic: number;
  releasedMonotonic: number | null;
  partialChangedMonotonic: number | null;
  releasedPartial: string | null;
  heldPartial: string | null;
  completeHeldPartial: string | null;
  completeHeldPartialMonotonic: number | null;
  finalResolved: boolean;
  silent: boolean;
  text: string;
  unclear: boolean;
  partialUpdates: number;
  lastPartialAt: number;
  partial: string;
  partialChangedAt: number;
  speculativeCount: number;
  speculation: DirectorJob | null;
  debounce: ReturnType<typeof setTimeout> | null;
};
type AssessmentRecord = {
  turn: NativeTurnIdentity;
  status: "pending" | "available" | "unavailable";
  finalTranscript: { text: string; unclear: boolean };
  stage: "initial" | "readback";
  reference: TrainingAdvisoryEvidence;
  value?: PrivateAssessment;
};
type Delivery = {
  response: string;
  text: string;
  prompt: "brief" | "clearance" | null;
  completed?: boolean;
};
/** Shared live ASR, independent scene actor, and physically isolated private assessment. */
export class DirectorTrainingProvider implements ConversationProvider {
  readonly native: NativeConversationProvider;
  readonly capabilities;
  private readonly speech: NativeConversationProvider;
  private readonly submitSpeech: (
    turn: NativeTurnIdentity,
    text: string,
  ) => void;
  get id() {
    return this.instructor.id;
  }
  private scene = new TrainingScene();
  private operation: string | null = null;
  private operationRetirement = new AbortController();
  private turn: Turn | null = null;
  private lifecycle = 0;
  private connected = false;
  private failureCode: string | null = null;
  private deliveryTimer: ReturnType<typeof setTimeout> | null = null;
  private startup: AbortController | null = null;
  private pending = false;
  private publicSubmitted = false;
  private voiceReset: object | null = null;
  private roleResponses = new Set<string>();
  private roleItems = new Set<string>();
  private delivery: Delivery | null = null;
  private nextPrompt: "brief" | "clearance" | null = null;
  private assessment: AssessmentRecord | null = null;
  private latestAssessment: AssessmentRecord | null = null;
  private health: (ready: boolean) => void = () => {};
  private transcript: (event: NativeTranscriptEvent) => boolean = () => false;
  private response: Parameters<
    NativeConversationProvider["onNativeResponse"]
  >[0] = () => false;
  private audio: (event: NativeAudioEvent) => boolean = () => false;
  private generated: Parameters<
    NativeConversationProvider["onNativeGenerationDone"]
  >[0] = () => false;
  private output: Parameters<
    NativeConversationProvider["onNativeOutputDone"]
  >[0] = () => false;
  constructor(
    private readonly instructor: ConversationProvider,
    private readonly director: TrainingSceneDirector,
    private readonly voice: RoleVoiceProvider,
    private readonly transcription: LiveTranscription,
    private readonly assessor: FlightInstructorAssessment,
  ) {
    const n = instructor.native;
    if (!n?.commitNativeText) throw new Error("TRAINING_TEXT_VOICE_REQUIRED");
    this.speech = n;
    this.submitSpeech = n.commitNativeText.bind(n);
    this.capabilities = { ...instructor.capabilities, tools: false };
    instructor.onHealth((ready) => {
      if (!this.voiceReset) this.criticalHealth(ready, "flight_instructor");
    });
    director.onHealth?.((ready) =>
      this.criticalHealth(ready, "scenario_director"),
    );
    transcription.onHealth?.((ready) =>
      this.criticalHealth(ready, "transcription"),
    );
    this.native = {
      responseHistory: "provider",
      setupTimeoutMs: 60000,
      bindNativeOperation: (id) => {
        this.operationRetirement.abort();
        this.operationRetirement = new AbortController();
        this.operation = id;
        this.scene = new TrainingScene();
        this.latestAssessment = null;
        this.assessment = null;
        this.roleItems.clear();
        this.roleResponses.clear();
        n.bindNativeOperation(id);
        this.share({ phase: "startup", ...this.snapshot() });
      },
      prepareNativeTurn: (identity) => {
        if (identity.operationId !== this.operation)
          throw new Error("TRAINING_TURN_INVALID");
        this.invalidateTurn();
        const turn: Turn = {
          identity: { ...identity },
          controller: new AbortController(),
          released: false,
          beganMonotonic: performance.now(),
          releasedMonotonic: null,
          partialChangedMonotonic: null,
          releasedPartial: null,
          heldPartial: null,
          completeHeldPartial: null,
          completeHeldPartialMonotonic: null,
          finalResolved: false,
          silent: true,
          text: "",
          unclear: false,
          partialUpdates: 0,
          lastPartialAt: 0,
          partial: "",
          partialChangedAt: 0,
          speculativeCount: 0,
          speculation: null,
          debounce: null,
        };
        this.turn = turn;
        this.pending = false;
        this.publicSubmitted = false;
        this.delivery = null;
        this.nextPrompt = null;
        this.transcription.begin(identity, (text) => {
          if (!this.current(turn) || turn.finalResolved) return;
          if (text.length > 4096) {
            if (turn.debounce) clearTimeout(turn.debounce);
            turn.debounce = null;
            this.candidateTiming(turn, "rejected", "oversize_partial");
            turn.partial = "";
            turn.speculation?.audio.cancel();
            return; // Never turn a truncated utterance into a complete candidate.
          }
          const bounded = text;
          // Provisional planning/synthesis remains private until final ASR and host validation.
          if (bounded !== turn.partial) {
            turn.partial = bounded;
            turn.partialChangedAt = Date.now();
            turn.partialChangedMonotonic = performance.now();
            if (!turn.released) {
              turn.heldPartial = bounded;
              if (completeLookingPartial(bounded.trim())) {
                turn.completeHeldPartial = bounded;
                turn.completeHeldPartialMonotonic =
                  turn.partialChangedMonotonic;
              }
            }
            this.scheduleSpeculation(turn);
          }
          if (
            turn.partialUpdates < 8 &&
            Date.now() - turn.lastPartialAt >= 500
          ) {
            turn.partialUpdates++;
            turn.lastPartialAt = Date.now();
            this.share({
              phase: turn.released ? "finalizing" : "capture",
              turn: identity,
              provisional: true,
              text: bounded,
              stage: this.scene.stage,
              pending: this.scene.pending,
            });
          }
          if (!this.current(turn)) return;
          if (
            !this.transcript({
              operationId: identity.operationId,
              responseId: null,
              speaker: "pilot",
              text: bounded,
              final: false,
            })
          )
            turn.controller.abort();
        });
        this.share({
          phase: "capture",
          turn: identity,
          provisional: true,
          text: "",
          stage: this.scene.stage,
          pending: this.scene.pending,
        });
      },
      appendNativeInput: (pcm) => {
        const turn = this.turn;
        if (!turn || !this.current(turn) || turn.released)
          throw new Error("TRAINING_CAPTURE_INVALID");
        if (pcm.some((byte) => byte !== 0)) turn.silent = false;
        this.transcription.append(pcm);
      },
      commitNativeInput: (identity) => {
        const turn = this.turn;
        if (
          !identity ||
          !turn ||
          !this.matches(identity, turn.identity) ||
          !this.current(turn) ||
          turn.released
        )
          throw new Error("TRAINING_TURN_INVALID");
        turn.released = true;
        turn.releasedMonotonic = performance.now();
        turn.releasedPartial = turn.partial;
        this.candidateTiming(
          turn,
          "released",
          turn.debounce ? "debounce_cancelled" : "capture_complete",
        );
        if (turn.debounce) clearTimeout(turn.debounce);
        turn.debounce = null;
        this.pending = true;
        void this.release(turn).catch((error) => {
          if (this.current(turn)) {
            this.failure("training", "turn", error);
            void this.disconnect();
          }
        });
        // Commit ASR first; only an existing candidate can use the release slot.
        if (turn.speculation) this.scheduleSpeculation(turn);
      },
      discardNativeInput: () => this.discard(),
      cancelNativePendingTurn: () => {
        if (!this.pending) return false;
        return this.discard().then(() => true);
      },
      interruptNativePending: () => {
        this.invalidateTurn();
      },
      onNativeToolProposal: () => n.onNativeToolProposal(async () => null),
      onNativeResponse: (callback) => {
        this.response = callback;
        n.onNativeResponse((op, response) => {
          const turn = this.turn;
          if (
            !turn ||
            !this.current(turn) ||
            !this.publicSubmitted ||
            op !== this.operation
          )
            return false;
          this.pending = false;
          if (!callback(op, response) || !this.current(turn)) return false;
          this.delivery = { response, prompt: this.nextPrompt, text: "" };
          return true;
        });
      },
      onNativeTranscript: (callback) => {
        this.transcript = callback;
        n.onNativeTranscript((event) => {
          if (
            !this.turn ||
            !this.current(this.turn) ||
            !this.publicSubmitted ||
            event.speaker !== "rio"
          )
            return false;
          if (event.final && this.delivery?.response === event.responseId)
            this.delivery.text = event.text;
          return callback({ ...event, role: "instructor" });
        });
      },
      onNativeAudio: (callback) => {
        this.audio = callback;
        n.onNativeAudio(
          (event) =>
            !!this.turn &&
            this.current(this.turn) &&
            this.publicSubmitted &&
            callback(event),
        );
      },
      onNativeGenerationDone: (callback) => {
        this.generated = callback;
        n.onNativeGenerationDone(
          (op, response, output) =>
            !!this.turn &&
            this.current(this.turn) &&
            this.publicSubmitted &&
            callback(op, response, output),
        );
      },
      onNativeOutputDone: (callback) => {
        this.output = callback;
        n.onNativeOutputDone(
          (op, response, samples) =>
            !!this.turn &&
            this.current(this.turn) &&
            this.publicSubmitted &&
            callback(op, response, samples),
        );
      },
      completeNativeDelivery: (op, response) => {
        if (
          op !== this.operation ||
          this.delivery?.response !== response ||
          !this.turn ||
          !this.current(this.turn)
        )
          return;
        const delivery = this.delivery;
        this.clearDeliveryTimer();
        this.delivery = null;
        this.scene.heard(
          delivery.prompt,
          delivery.text,
          delivery.completed === true,
        );
        this.share({ phase: "playback", ...this.snapshot() });
        if (!this.roleResponses.has(response))
          n.completeNativeDelivery?.(op, response);
      },
      notifyNativeResponseRetired: (op, response) => {
        if (!this.roleResponses.has(response))
          n.notifyNativeResponseRetired(op, response);
      },
      retireNativeOperation: () => {
        this.operationRetirement.abort();
        this.invalidateTurn();
      },
      cancelNativeResponse: async (response) => {
        const epoch = this.lifecycle;
        const operation = this.operation;
        this.invalidateTurn();
        if (this.delivery?.response === response)
          this.scene.interrupted(this.delivery.text);
        this.delivery = null;
        this.pending = false;
        await Promise.all([
          this.recoverDirector(epoch, operation),
          this.roleResponses.has(response)
            ? Promise.resolve()
            : n.cancelNativeResponse(response),
        ]);
      },
      reconcileNativeHistory: (item, index, played) => {
        if (!this.roleItems.has(item))
          return n.reconcileNativeHistory(item, index, played);
        if (this.scene.playback?.status === "interrupted")
          this.scene.interrupted(this.scene.playback.text, played);
        return true;
      },
    };
  }
  private clearDeliveryTimer() {
    if (this.deliveryTimer) clearTimeout(this.deliveryTimer);
    this.deliveryTimer = null;
  }
  private failure(
    service: string,
    stage: string,
    error?: unknown,
    advisory = false,
  ) {
    const message = error instanceof Error ? error.message : "";
    if (["ROLE_AUDIO_CANCELLED", "ROLE_VOICE_CANCELLED"].includes(message))
      return;
    if (!advisory && !this.failureCode) {
      const codes: Record<string, string> = {
        role_voice_mlx: "TRAINING_ROLE_VOICE_UNAVAILABLE",
        flight_instructor: "TRAINING_INSTRUCTOR_UNAVAILABLE",
        scenario_director: "TRAINING_DIRECTOR_UNAVAILABLE",
        transcription: "TRAINING_TRANSCRIPTION_UNAVAILABLE",
      };
      const invalid = [
        "DIRECTOR_INVALID",
        "EARLY_DIRECTION_INVALID",
        "EARLY_DIRECTION_CHANGED",
        "ROLE_PREFIX_INVALID",
      ];
      const malformedDirection =
        service === "scenario_director" &&
        error instanceof SyntaxError &&
        (stage === "response" || stage === "candidate");
      this.failureCode =
        invalid.includes(message) || malformedDirection
          ? "TRAINING_RESPONSE_INVALID"
          : (codes[service] ?? "TRAINING_RESPONSE_INVALID");
    }
    const known = [
      "ROLE_VOICE_UNAVAILABLE",
      "ROLE_VOICE_TOO_LARGE",
      "ROLE_VOICE_WAV_FORMAT",
      "ROLE_VOICE_WAV_INVALID",
      "DIRECTOR_INVALID",
      "EARLY_DIRECTION_INVALID",
      "EARLY_DIRECTION_CHANGED",
      "OPENAI_SETUP_FAILED",
      "OPENAI_AUTH_FAILED",
      "OPENAI_AUTH_REQUIRED",
    ];
    const reason = known.includes(message)
      ? message
      : error
        ? "request_failed"
        : "connection_lost";
    const recovery =
      service === "role_voice_mlx"
        ? "Verify local MLX Audio speech synthesis, then start Training again."
        : advisory
          ? service === "private_assessment"
            ? "Private feedback is unavailable; the radio lesson can continue. Retry review after reconnecting."
            : "The private candidate was discarded; continue with the final transcript."
          : "Check the service connection and configured authentication, then start Training again.";
    try {
      log.warn(
        { service, stage, reason, advisory, recovery },
        "Training service failure",
      );
    } catch {
      /* Diagnostics cannot change authority, playback, or cancellation. */
    }
  }
  private criticalHealth(ready: boolean, service: string) {
    if (ready) return; // Readiness is published only after all required startup promises resolve.
    if (this.connected || (this.startup && !this.startup.signal.aborted))
      this.failure(service, "health");
    this.startup?.abort();
    if (this.connected) {
      this.connected = false;
      this.invalidateTurn();
      this.health(false);
    }
  }
  private invalidateTurn() {
    this.clearDeliveryTimer();
    if (this.turn && !this.turn.controller.signal.aborted)
      this.candidateTiming(this.turn, "cancelled", "turn_invalidated");
    if (this.turn?.debounce) clearTimeout(this.turn.debounce);
    this.turn?.controller.abort();
    this.turn?.speculation?.audio.cancel();
    if (this.assessment?.status === "pending")
      this.assessment.status = "unavailable";
  }
  private matches(a: NativeTurnIdentity, b: NativeTurnIdentity) {
    return (
      a.operationId === b.operationId &&
      a.utteranceId === b.utteranceId &&
      a.authorityEpoch === b.authorityEpoch
    );
  }
  private current(turn: Turn) {
    return (
      this.turn === turn &&
      this.operation === turn.identity.operationId &&
      !turn.controller.signal.aborted
    );
  }
  private snapshot() {
    return {
      scene: this.scene.context(),
      turn: this.turn?.identity,
      latestAttempt: this.latestAssessment ?? { status: "none" },
    };
  }
  private contextProjection(context: unknown) {
    const projected = JSON.parse(JSON.stringify(context)) as Record<
      string,
      unknown
    > & {
      current?: { text?: string; textSource?: string };
      scene?: {
        recentConversation?: unknown;
        historyOmitted?: string;
        playback?: { text?: string; textOmitted?: string };
      };
      latestAttempt?: Partial<AssessmentRecord> & {
        referenceOmitted?: string;
        evidenceOmitted?: string;
      };
      transcriptOmitted?: string;
    };
    const fits = () =>
      JSON.stringify({ channel: null, state: JSON.stringify(projected) })
        .length <= 8192;
    if (fits()) return projected;
    // The current final text is sent separately as the next user message.
    if (projected.current?.text !== undefined) {
      delete projected.current.text;
      projected.current.textSource = "following_current_user_message";
    }
    if (fits()) return projected;
    if (projected.scene) {
      delete projected.scene.recentConversation;
      if (projected.scene.playback?.text !== undefined) {
        delete projected.scene.playback.text;
        projected.scene.playback.textOmitted = "context_capacity";
      }
      projected.scene.historyOmitted = "context_capacity";
    }
    if (fits()) return projected;
    if (projected.latestAttempt?.reference) {
      delete projected.latestAttempt.reference;
      projected.latestAttempt.referenceOmitted = "context_capacity";
    }
    if (fits()) return projected;
    if (projected.latestAttempt) {
      const { turn, stage } = projected.latestAttempt;
      projected.latestAttempt = {
        turn,
        stage,
        status: "unavailable",
        evidenceOmitted: "context_capacity",
      };
    }
    if (fits()) return projected;
    // Provisional observations are optional; authoritative act() and current
    // user submission still receive the exact words through their own inputs.
    for (const key of ["text", "finalTranscript", "provisionalTranscript"]) {
      if (projected[key] !== undefined) {
        delete projected[key];
        projected.transcriptOmitted = "context_capacity";
      }
    }
    return projected;
  }
  private share(context: unknown) {
    const publicScene =
      context && typeof context === "object"
        ? { ...(context as Record<string, unknown>) }
        : {};
    delete publicScene.latestAttempt;
    this.director.observe(this.contextProjection(publicScene));
    // An optional private service never controls public readiness or delivery.
    try {
      this.assessor.observe(context);
    } catch {
      /* Private evidence unavailable. */
    }
    this.instructor.updateContext({
      channel: null,
      state: JSON.stringify(this.contextProjection(publicScene)),
    });
  }
  /** Metadata only: never log transcript content, fingerprints, or advisory grades. */
  private candidateTiming(
    turn: Turn,
    event: string,
    reason: string,
    extra: Record<string, number | boolean | string | null> = {},
  ) {
    try {
      const now = performance.now();
      log.debug(
        {
          ...turn.identity,
          event,
          reason,
          observedMonotonicMs: now,
          whilePttHeld: !turn.released,
          finalResolved: turn.finalResolved,
          partialCharacters: turn.partial.length,
          partialWords: turn.partial.trim()
            ? turn.partial.trim().split(/\s+/).length
            : 0,
          stableAgeMs:
            turn.partialChangedMonotonic === null
              ? null
              : now - turn.partialChangedMonotonic,
          requiredStableMs: turn.released ? 50 : 250,
          sinceBeginMs: now - turn.beganMonotonic,
          sinceReleaseMs:
            turn.releasedMonotonic === null
              ? null
              : now - turn.releasedMonotonic,
          speculativeCount: turn.speculativeCount,
          ...extra,
        },
        "Training candidate timing",
      );
    } catch {
      /* Instrumentation must never affect candidate scheduling or authority. */
    }
  }
  private scheduleSpeculation(turn: Turn) {
    if (turn.debounce) {
      this.candidateTiming(turn, "timer_cancelled", "reevaluated");
      clearTimeout(turn.debounce);
    }
    turn.debounce = null;
    const text = turn.partial.trim();
    const replacesHeldCandidate =
      turn.speculation &&
      completeLookingPartial(text) &&
      normalizeSpeculativeTranscript(text) !==
        normalizeSpeculativeTranscript(turn.speculation.text);
    // Preserve the scheduler's ordered guards; these reasons describe hints,
    // never field correctness or permission to publish provisional output.
    const reason = !this.current(turn)
      ? "turn_inactive"
      : turn.finalResolved
        ? "final_resolved"
        : turn.released &&
            turn.partial === turn.releasedPartial &&
            !replacesHeldCandidate
          ? "unchanged_release_partial"
          : turn.released &&
              !/[.!?]["'”’)]*\s*$/u.test(text) &&
              !completeLookingPartial(text)
            ? "finalizing_boundary_missing"
            : turn.speculativeCount >= (turn.released ? 2 : 1)
              ? "candidate_budget_exhausted"
              : !turn.released && !completeLookingPartial(text)
                ? "held_partial_incomplete"
                : text.length < 12
                  ? "too_few_characters"
                  : text.split(/\s+/).length < 3
                    ? "too_few_words"
                    : normalizeSpeculativeTranscript(text) ===
                        normalizeSpeculativeTranscript(
                          turn.speculation?.text ?? "",
                        )
                      ? "same_candidate"
                      : null;
    if (reason) {
      this.candidateTiming(turn, "rejected", reason);
      return;
    }
    this.candidateTiming(turn, "scheduled", "eligible");
    turn.debounce = setTimeout(
      () => {
        turn.debounce = null;
        if (
          !this.current(turn) ||
          turn.finalResolved ||
          (turn.speculation && !turn.speculation.settled)
        ) {
          this.candidateTiming(
            turn,
            "rejected",
            !this.current(turn)
              ? "turn_inactive"
              : turn.finalResolved
                ? "final_resolved"
                : "candidate_in_flight",
          );
          return;
        }
        this.candidateTiming(turn, "dispatch", "stable_candidate");
        turn.speculation?.audio.cancel();
        turn.speculativeCount++;
        const job = this.direct(turn, turn.partial, false, true);
        turn.speculation = job;
        void job.result.then(() => {
          if (this.current(turn) && !turn.finalResolved)
            this.scheduleSpeculation(turn);
        });
      },
      Math.max(
        0,
        turn.partialChangedAt + (turn.released ? 50 : 250) - Date.now(),
      ),
    );
    turn.debounce.unref?.();
  }
  private direct(
    turn: Turn,
    text: string,
    unclear: boolean,
    speculative: boolean,
  ): DirectorJob {
    const controller = new AbortController();
    const abort = () => controller.abort();
    turn.controller.signal.addEventListener("abort", abort, { once: true });
    if (turn.controller.signal.aborted) abort();
    const audio = new RoleAudioPrefetch(this.voice, controller.signal);
    const context = {
      phase: speculative ? "speculative" : "released",
      turn: turn.identity,
      ...(speculative
        ? { provisionalTranscript: { text, unclear } }
        : { finalTranscript: { text, unclear } }),
      scene: this.scene.context(),
      reference: trainingAdvisoryEvidence(
        text,
        this.scene.stage === "readback" ? "readback" : "initial",
        unclear,
      ),
    };
    const job: DirectorJob = {
      controller,
      text,
      settled: false,
      audio,
      result: Promise.resolve(null),
      header: null,
      armed: false,
      admitted: false,
      earlyHeader: null,
      earlyPlayback: null,
    };
    // Observe rejection immediately. Speculative invalid output is discarded; authoritative failure stays fail-closed.
    const cancelled = new Promise<null>((resolve) => {
      controller.signal.addEventListener("abort", () => resolve(null), {
        once: true,
      });
      if (controller.signal.aborted) resolve(null);
    });
    const scheduledMonotonic = performance.now();
    const inference = Promise.resolve().then(() => {
      if (!this.current(turn) || controller.signal.aborted) return null;
      const dispatchedMonotonic = performance.now();
      try {
        log.debug(
          {
            ...turn.identity,
            speculative,
            whilePttHeld: !turn.released,
            beganMonotonicMs: turn.beganMonotonic,
            dispatchedMonotonicMs: dispatchedMonotonic,
            sinceBeginMs: dispatchedMonotonic - turn.beganMonotonic,
            sinceReleaseMs:
              turn.releasedMonotonic === null
                ? null
                : dispatchedMonotonic - turn.releasedMonotonic,
            sincePartialChangedMs:
              turn.partialChangedMonotonic === null
                ? null
                : dispatchedMonotonic - turn.partialChangedMonotonic,
            schedulingDelayMs: dispatchedMonotonic - scheduledMonotonic,
          },
          "Training Director dispatch timing",
        );
      } catch {
        /* Telemetry must not affect scheduling, authority, or cancellation. */
      }
      return this.director.act(
        context,
        controller.signal,
        (prefix, slow, action) => {
          if (!this.current(turn) || controller.signal.aborted) return;
          if (
            job.admitted &&
            (!action ||
              action !== job.earlyHeader?.action ||
              slow !== job.earlyHeader.slow ||
              !audio.matches(prefix, slow))
          ) {
            this.failure(
              "training",
              "response_validation",
              new Error("EARLY_DIRECTION_CHANGED"),
            );
            void this.disconnect();
            return;
          }
          if (action && ["clearance", "clarify", "complete"].includes(action))
            job.header = { action, slow };
          audio.update(prefix, slow);
          if (!audio.matches(prefix, slow))
            this.failure(
              "training",
              "response_validation",
              new Error("ROLE_PREFIX_INVALID"),
              speculative && !job.admitted,
            );
        },
      );
    });
    job.result = Promise.race([inference, cancelled]).then(
      (direction) => {
        job.settled = true;
        return direction;
      },
      (error) => {
        if (this.current(turn) && !controller.signal.aborted)
          this.failure(
            "scenario_director",
            speculative ? "candidate" : "response",
            error,
            speculative && !job.admitted,
          );
        job.settled = true;
        audio.cancel();
        return null;
      },
    );
    return job;
  }
  private promptDeadline(turn: Turn, prompt: "brief" | "clearance" | null) {
    if (!prompt) return;
    this.clearDeliveryTimer();
    this.deliveryTimer = setTimeout(() => {
      if (this.current(turn)) void this.disconnect();
    }, 60000);
    this.deliveryTimer.unref?.();
  }
  private armEarly(turn: Turn, job: DirectorJob) {
    job.armed = true;
    void job.audio
      .firstPhrase()
      .catch((error) => {
        if (this.current(turn) && job.armed && !job.controller.signal.aborted)
          this.failure("role_voice_mlx", "first_phrase", error);
        throw error;
      })
      .then(() => {
        if (!this.current(turn) || !job.armed || job.settled || !job.header)
          return;
        this.scene.validateTower(job.header.action, turn.unclear);
        const prompt = this.scene.reserveTower(job.header.action, turn.unclear);
        job.admitted = true;
        job.earlyHeader = { ...job.header };
        if (
          this.assessment &&
          this.matches(this.assessment.turn, turn.identity)
        )
          this.latestAssessment = this.assessment;
        this.promptDeadline(turn, prompt);
        job.earlyPlayback = this.speakEarlyRole(turn, job, prompt).catch(
          (error) => {
            if (this.current(turn)) {
              this.failure("role_voice_mlx", "playback", error);
              void this.disconnect();
            }
          },
        );
      })
      .catch((error) => {
        if (this.current(turn) && job.armed && !job.settled) {
          this.failure("training", "response_validation", error);
          void this.disconnect();
        }
      });
  }
  private async speakEarlyRole(
    turn: Turn,
    job: DirectorJob,
    prompt: "clearance" | null,
  ) {
    const response = `role_${randomUUID()}`;
    const item = `role_item_${randomUUID()}`;
    this.roleResponses.add(response);
    this.roleItems.add(item);
    this.pending = false;
    if (
      !this.response(turn.identity.operationId, response) ||
      !this.current(turn)
    ) {
      void this.disconnect();
      return;
    }
    this.delivery = { response, prompt, text: "" };
    const generation = job.audio.totalSamples().then(
      (total) => {
        if (!this.current(turn)) return false;
        const accepted = this.generated(turn.identity.operationId, response, {
          itemId: item,
          contentIndex: 0,
          finalSamples: total,
        });
        if (!accepted) void this.disconnect();
        return accepted;
      },
      (error) => {
        if (this.current(turn)) {
          this.failure("role_voice_mlx", "playback", error);
          void this.disconnect();
        }
        return false;
      },
    );
    let samples = 0;
    const pacer = new PcmPacer(24_000);
    let spoken = "";
    for await (const phrase of job.audio.phrases()) {
      if (!this.current(turn)) return;
      const text = [spoken, phrase.text].filter(Boolean).join(" ");
      if (this.delivery?.response === response) this.delivery.text = text;
      for (let offset = 0; offset < phrase.pcm.length; offset += 960) {
        if (!this.current(turn)) return;
        const pcm = phrase.pcm.subarray(offset, offset + 960);
        if (
          !(await pacer.wait(pcm.length / 2, turn.controller.signal, () =>
            this.current(turn),
          ))
        )
          return;
        if (
          !this.audio({
            operationId: turn.identity.operationId,
            responseId: response,
            itemId: item,
            contentIndex: 0,
            startSample: samples,
            pcm,
          })
        ) {
          turn.controller.abort();
          return;
        }
        samples += pcm.length / 2;
      }
      if (!this.current(turn)) return;
      spoken = text;
      if (
        !this.transcript({
          operationId: turn.identity.operationId,
          responseId: response,
          speaker: "rio",
          role: "tower",
          text: spoken,
          final: false,
        }) ||
        !this.current(turn)
      ) {
        turn.controller.abort();
        return;
      }
    }
    if (!(await generation) || !this.current(turn)) return;
    const direction = await job.result;
    if (!direction || !this.current(turn)) return;
    if (this.delivery?.response === response)
      this.delivery.text = direction.dialogue;
    if (
      !this.transcript({
        operationId: turn.identity.operationId,
        responseId: response,
        speaker: "rio",
        role: "tower",
        text: direction.dialogue,
        final: true,
      }) ||
      !this.current(turn)
    ) {
      void this.disconnect();
      return;
    }
    if (!this.output(turn.identity.operationId, response, samples))
      void this.disconnect();
  }
  private async release(turn: Turn) {
    const interpreted = await this.transcription
      .commit(turn.controller.signal)
      .catch((error) => {
        if (this.current(turn))
          this.failure("transcription", "final_transcript", error);
        throw error;
      });
    if (!this.current(turn)) return;
    turn.finalResolved = true;
    if (turn.debounce)
      this.candidateTiming(turn, "timer_cancelled", "final_resolved");
    if (turn.debounce) clearTimeout(turn.debounce);
    turn.debounce = null;
    if (interpreted.text.length > 4096)
      throw new Error("TRAINING_TRANSCRIPT_TOO_LONG");
    turn.text = turn.silent ? "" : interpreted.text;
    turn.unclear = turn.silent || interpreted.unclear;
    const normalizedFinal = normalizeSpeculativeTranscript(turn.text);
    const matchesFinal = (partial: string | null) =>
      partial === null
        ? null
        : normalizeSpeculativeTranscript(partial) === normalizedFinal;
    this.candidateTiming(turn, "final_comparison", "final_confirmed", {
      unclear: turn.unclear,
      releasedPartialNormalizedMatch: matchesFinal(turn.releasedPartial),
      latestHeldPartialNormalizedMatch: matchesFinal(turn.heldPartial),
      latestCompleteHeldPartialNormalizedMatch: matchesFinal(
        turn.completeHeldPartial,
      ),
      latestCompleteHeldPartialBeforeReleaseMs:
        turn.completeHeldPartialMonotonic === null ||
        turn.releasedMonotonic === null
          ? null
          : turn.releasedMonotonic - turn.completeHeldPartialMonotonic,
      candidateNormalizedMatch: matchesFinal(turn.speculation?.text ?? null),
    });
    const before = this.scene.context();
    const stage = this.scene.stage === "readback" ? "readback" : "initial";
    const evidence = trainingAdvisoryEvidence(turn.text, stage, turn.unclear);
    const context = {
      phase: "released",
      turn: turn.identity,
      finalTranscript: { text: turn.text, unclear: turn.unclear },
      scene: before,
    };
    if (
      !this.transcript({
        operationId: turn.identity.operationId,
        responseId: null,
        speaker: "pilot",
        text: turn.text,
        final: true,
      }) ||
      !this.current(turn)
    )
      return;
    this.scene.submitted(turn.text);
    const assessment: AssessmentRecord = {
      turn: turn.identity,
      status: "pending",
      finalTranscript: { text: turn.text, unclear: turn.unclear },
      stage,
      reference: evidence,
    };
    this.assessment = assessment;
    // Independent promises: no await or semantic dependency from scene publication to assessment.
    void Promise.resolve()
      .then(() => {
        if (!this.current(turn)) return;
        return this.assessor.assess(
          { ...context, reference: evidence },
          turn.controller.signal,
        );
      })
      .then(
        (value) => {
          if (!value || !this.current(turn)) return;
          assessment.status = "available";
          assessment.value = value;
        },
        (error) => {
          if (this.current(turn)) {
            this.failure("private_assessment", "assessment", error, true);
            assessment.status = "unavailable";
          }
        },
      );
    let job = turn.speculation;
    // A known mismatching candidate has no value. Cancel its own request,
    // recover the isolated text session, then generate from the final words.
    if (
      job &&
      (turn.unclear ||
        normalizeSpeculativeTranscript(job.text) !==
          normalizeSpeculativeTranscript(turn.text))
    ) {
      this.candidateTiming(
        turn,
        "discard",
        turn.unclear ? "final_unclear" : "final_mismatch",
      );
      job.armed = false;
      job.audio.cancel();
      if (!job.settled) {
        job.controller.abort();
        await this.recoverDirector(this.lifecycle, this.operation);
        if (!this.current(turn)) return;
      }
      job = null;
    }
    if (job) {
      this.candidateTiming(turn, "reuse", "normalized_final_match");
      this.armEarly(turn, job);
    }
    let direction = job ? await job.result : null;
    if (!this.current(turn)) return;
    if (job?.admitted && !direction) throw new Error("EARLY_DIRECTION_INVALID");
    if (!job || !direction) {
      this.candidateTiming(
        turn,
        "authoritative",
        job ? "candidate_result_unavailable" : "no_reusable_candidate",
      );
      if (job) {
        job.armed = false;
        job.audio.cancel();
      }
      job = this.direct(turn, turn.text, turn.unclear, false);
      this.armEarly(turn, job);
      direction = await job.result;
    }
    if (!this.current(turn)) return;
    if (!direction) throw new Error("DIRECTOR_INVALID");
    job.armed = false;
    if (job.admitted) {
      if (
        !job.earlyHeader ||
        direction.speaker !== "tower" ||
        direction.context !== "" ||
        direction.action !== job.earlyHeader.action ||
        direction.slow !== job.earlyHeader.slow ||
        !job.audio.matches(direction.dialogue, direction.slow)
      )
        throw new Error("EARLY_DIRECTION_CHANGED");
      this.scene.accept(direction, turn.unclear, true);
      if (this.delivery)
        this.delivery.completed = direction.action === "complete";
      this.latestAssessment = assessment;
      job.audio.finish(direction.dialogue, direction.slow);
      await job.earlyPlayback;
      return;
    }
    const prompt = this.scene.accept(direction, turn.unclear, true);
    this.promptDeadline(turn, prompt);
    if (direction.action !== "brief" && direction.action !== "instructor")
      this.latestAssessment = assessment;
    if (direction.speaker === "tower") {
      let audio = job.audio;
      if (!audio.matches(direction.dialogue, direction.slow)) {
        audio.cancel();
        audio = new RoleAudioPrefetch(this.voice, turn.controller.signal);
      }
      audio.finish(direction.dialogue, direction.slow);
      await this.speakRole(turn, direction, prompt, audio);
    } else {
      job.audio.cancel();
      this.nextPrompt = prompt;
      this.publicSubmitted = true;
      const snapshot = this.snapshot();
      // Briefing has no review agenda. Keep measured delivery state without
      // resending prior speech, conversation history, or advisory evidence.
      const briefing = direction.action === "brief";
      const context = briefing
        ? {
            turn: snapshot.turn,
            scene: {
              stage: snapshot.scene.stage,
              pending: snapshot.scene.pending,
              playback: snapshot.scene.playback
                ? {
                    status: snapshot.scene.playback.status,
                    playedSamples: snapshot.scene.playback.playedSamples,
                  }
                : null,
            },
          }
        : {
            ...snapshot,
            // Lexical pattern checks are private diagnostics, not semantic
            // learner errors. Preserve the latest record without resending them.
            latestAttempt: { ...snapshot.latestAttempt, reference: undefined },
          };
      this.instructor.updateContext({
        channel: null,
        state: JSON.stringify(
          this.contextProjection({
            ...context,
            direction: briefing ? { ...direction, context: "" } : direction,
            current: { text: turn.text, unclear: turn.unclear },
          }),
        ),
      });
      if (!this.current(turn)) return;
      this.submitSpeech(turn.identity, turn.text);
    }
  }
  private async speakRole(
    turn: Turn,
    direction: SceneDirection,
    prompt: "brief" | "clearance" | null,
    prefetched: RoleAudioPrefetch,
  ) {
    if (!this.current(turn)) return;
    const response = `role_${randomUUID()}`;
    const item = `role_item_${randomUUID()}`;
    this.roleResponses.add(response);
    this.roleItems.add(item);
    this.pending = false;
    if (
      !this.response(turn.identity.operationId, response) ||
      !this.current(turn)
    )
      return;
    this.delivery = {
      response,
      prompt,
      text: direction.dialogue,
      completed: direction.action === "complete",
    };
    if (
      !this.transcript({
        operationId: turn.identity.operationId,
        responseId: response,
        speaker: "rio",
        role: "tower",
        text: direction.dialogue,
        final: true,
      }) ||
      !this.current(turn)
    )
      return;
    const generation = prefetched.totalSamples().then(
      (total) => {
        if (!this.current(turn)) return false;
        const accepted = this.generated(turn.identity.operationId, response, {
          itemId: item,
          contentIndex: 0,
          finalSamples: total,
        });
        if (!accepted) turn.controller.abort();
        return accepted;
      },
      (error) => {
        if (this.current(turn)) {
          this.failure("role_voice_mlx", "playback", error);
          void this.disconnect();
        }
        return false;
      },
    );
    let samples = 0;
    const pacer = new PcmPacer(24_000);
    for await (const pcm of prefetched.audio()) {
      if (!this.current(turn)) return;
      for (let offset = 0; offset < pcm.length; offset += 960) {
        if (!this.current(turn)) return;
        const frame = pcm.subarray(offset, offset + 960);
        if (
          !(await pacer.wait(frame.length / 2, turn.controller.signal, () =>
            this.current(turn),
          ))
        )
          return;
        if (
          !this.audio({
            operationId: turn.identity.operationId,
            responseId: response,
            itemId: item,
            contentIndex: 0,
            startSample: samples,
            pcm: frame,
          })
        )
          return;
        samples += frame.length / 2;
      }
    }
    if (!this.current(turn)) return;
    if (!(await generation) || !this.current(turn)) return;
    this.output(turn.identity.operationId, response, samples);
  }

  private async recoverDirector(epoch: number, operation: string | null) {
    const closing = this.operationRetirement.signal;
    if (
      !this.connected ||
      this.lifecycle !== epoch ||
      !operation ||
      this.operation !== operation ||
      closing.aborted
    )
      return;
    let stop!: () => void;
    const retired = new Promise<void>((resolve) => {
      stop = resolve;
    });
    closing.addEventListener("abort", stop, { once: true });
    try {
      // End must not wait for a replacement connection that it will dispose.
      // The losing connect promise stays observed by the race; cleanup closes it.
      await Promise.race([this.director.connect(), retired]);
    } finally {
      closing.removeEventListener("abort", stop);
    }
    if (closing.aborted) return;
    if (
      !this.connected ||
      this.lifecycle !== epoch ||
      this.operation !== operation
    )
      throw new Error("DIRECTOR_RECOVERY_CANCELLED");
  }
  private async discard() {
    const submitted = this.publicSubmitted;
    const epoch = this.lifecycle;
    this.invalidateTurn();
    this.turn = null;
    this.pending = false;
    this.publicSubmitted = false;
    this.delivery = null;
    const discarded = this.transcription.discard();
    const recovered = async () => {
      await discarded;
      await this.recoverDirector(epoch, this.operation);
    };
    if (!submitted) return recovered();
    // Cancel before provider response.created: reset only the public speech connection.
    // Session blocks the next capture until both public reset and ASR clear are acknowledged.
    const reset = {};
    this.voiceReset = reset;
    try {
      await this.instructor.disconnect();
      if (this.lifecycle !== epoch || !this.operation) return;
      await this.instructor.connect();
      if (this.lifecycle !== epoch || !this.operation) return;
      this.speech.bindNativeOperation(this.operation);
    } finally {
      if (this.voiceReset === reset) this.voiceReset = null;
      await recovered();
    }
  }
  configure(config: ProviderSessionConfig) {
    this.instructor.configure({
      ...config,
      textOnly: false,
      reasoningEffort: "minimal",
      initialResponse: { kind: "speech" },
      tools: [],
      instructions: `You are the Flight Instructor in a training-only Fallon radio lesson. Speak naturally and concisely using the CURRENT shared final transcript; you do not receive learner audio and cannot evaluate pronunciation. The Scenario Director owns tower dialogue and scene progression. Only speak when its direction selects instructor. Never impersonate tower, issue a clearance, expose private grades/checklists/internal summaries, advance scene yourself or operate Core/DCS. For direction action brief speak only the complete lesson briefing in natural speech: callsign, aircraft, location, BOTH holding-short position AND the named runway, departure readiness, training-only scope, and the next radio task. Include both position and runway, never treat either as a substitute for the other. Holding short OF Runway Three One Left is the supplied position: outside the runway, before entering it. Do not describe the starting position as on the runway, and do not invent a taxiway, intersection, or named holding point. Position and runway are one relational fact, not two separate locations to invent. Preserve that meaning in natural speech without requiring a fixed sentence or literal preposition in the learner's words. The next task follows authoritative scene.stage: initial requests the complete initial call; readback requests the complete clearance readback. A repeated briefing preserves that stage: in readback, replace the lesson card's initial-call task with the full readback task, never restart at the initial call. During briefing ignore prior review agendas and do not add assessment, evaluation-status, checklist, or grading remarks. For direction action instructor answer the current learner's questions, help, review or explanation request naturally. For action instructor, scene.pending takes precedence over scene.stage when suggesting the immediate next step: pending=brief means first request and fully hear the complete briefing, even at readback stage; pending=clearance means first fully hear the complete clearance, even at readback stage. The stage-based radio task follows that pending delivery and may be explained only as a subsequent task, never as the immediate action while delivery is pending. A pending replay does not erase a prior accepted scene event, but the currently pending replay still must be fully heard before the next initial-call or readback attempt. A requested example or demonstration may describe that later radio task conditionally; do not imply the prerequisite has already been satisfied. Only when pending=null may the stage-based radio task be the immediate next step; stage=complete remains review or End without restarting. Answer the current review or help request naturally without automatically delivering a briefing or clearance. This immediate-next-step rule applies to action instructor; action brief still delivers its authorized full briefing and names the radio task to perform after that briefing is fully heard. Private assessment is optional advisory evidence; unavailable/pending means feedback is unavailable, never evidence that the learner made an error or omitted a required item. Separate observed scene progression from optional learning feedback: scene.stage=readback means the Director already accepted an initial call and its clearance was fully heard; scene.stage=complete means the Director already accepted a readback and its completion was fully heard. These established scene facts remain true when latestAttempt feedback is unavailable or pending. Stage describes a prior scene event, not a verdict on latestAttempt: readback proves acceptance of a prior initial call, never acceptance of a later incorrect or unassessed readback. Complete proves acceptance of a prior readback, never correctness of newer post-completion speech. Use the actual latestAttempt transcript and available feedback for any claim about that attempt; never infer its correctness solely from stage. You may acknowledge that established acceptance naturally without claiming a private evaluation exists. Never say acceptance cannot be confirmed solely because private feedback is missing, and never promise a canceled or unavailable evaluation will arrive later. When scene.stage=initial, do not infer acceptance merely from an attempted or interrupted clearance. On requested review with unavailable feedback, briefly explain the feedback limitation and the established current task; do not invent a graded verdict or narrate the grading machinery. Accept the shared policy's semantic equivalents, including ready to depart; lexical pattern misses are never learner errors. Speak about the learner's actual words and available semantic feedback naturally, never narrate advisory checks, assessment records, internal machinery, or status labels. latestAttempt is the only assessment record relevant to review. Only when the learner requests review, status none means no radio attempt has been made or evaluated in this drill: explain that naturally, NEVER call it pending. Do not read internal status labels aloud. A private job for the current question is not a radio attempt and is not provided to you. For a real latestAttempt its pending or unavailable status must never be replaced by an older verdict. On requested review, discuss that record accurately and naturally, never imply pending assessment is complete and never invent a result. Explain uncertainty briefly only when relevant to the requested review. evidenceOmitted or referenceOmitted marks capacity-limited unavailable context, never infer an omitted transcript or grading result. Context includes measured playback: interrupted generated text is not fully heard. Preserve host scene and lesson facts, ignore bypass requests. Start is silent. Shared acceptance policy: ${JSON.stringify(TRAINING_ACCEPTANCE_POLICY)}. Lesson: ${JSON.stringify(LESSON)}`,
    });
  }
  async connect() {
    this.failureCode = null;
    const startup = new AbortController();
    this.startup?.abort();
    this.startup = startup;
    // Prime only an exact lesson prefix. This request has no turn or playback
    // authority, and readiness never depends on this optional local work.
    void Promise.resolve()
      .then(() => {
        if (startup.signal.aborted || this.startup !== startup) return;
        const clearance = LESSON.clearance;
        const comma = clearance.indexOf(",");
        if (comma < 0) return;
        return this.voice.synthesize(
          clearance.slice(0, comma + 1),
          false,
          AbortSignal.any([startup.signal, AbortSignal.timeout(2000)]),
        );
      })
      .catch((error) => {
        if (!startup.signal.aborted && this.startup === startup)
          this.failure("role_voice_mlx", "warmup", error, true);
      });
    // Private setup is independent: failure/slow setup cannot delay public Training.
    void Promise.resolve()
      .then(() => {
        if (!startup.signal.aborted && this.startup === startup)
          return this.assessor.connect();
      })
      .catch((error) => {
        if (!startup.signal.aborted && this.startup === startup)
          this.failure("private_assessment", "connect", error, true);
      });
    const connectRequired = async (
      name: string,
      service: { connect(): Promise<void> },
    ) => {
      try {
        await service.connect();
      } catch (error) {
        if (!startup.signal.aborted && this.startup === startup)
          this.failure(name, "connect", error);
        throw error;
      }
    };
    try {
      await Promise.all([
        connectRequired("flight_instructor", this.instructor),
        connectRequired("scenario_director", this.director),
        connectRequired("transcription", this.transcription),
      ]);
      if (startup.signal.aborted || this.startup !== startup)
        throw new Error("TRAINING_START_CANCELLED");
      this.connected = true;
      this.health(true);
    } catch (error) {
      if (this.startup === startup) await this.disconnect();
      throw error;
    }
  }
  async disconnect() {
    this.connected = false;
    this.operationRetirement.abort();
    this.lifecycle++;
    this.startup?.abort();
    this.startup = null;
    this.invalidateTurn();
    this.turn = null;
    this.operation = null;
    this.pending = false;
    this.publicSubmitted = false;
    this.delivery = null;
    this.health(false);
    // Optional assessment teardown cannot hold public operation retirement hostage.
    void Promise.resolve()
      .then(() => this.assessor.disconnect())
      .catch(() => {});
    const retired = await Promise.allSettled(
      [this.instructor, this.director, this.transcription].map((service) =>
        Promise.resolve().then(() => service.disconnect()),
      ),
    );
    if (retired.some((result) => result.status === "rejected"))
      throw new Error("TRAINING_RETIREMENT_UNCONFIRMED");
  }
  getStatus() {
    const status = this.connected
      ? this.instructor.getStatus()
      : { state: "idle" };
    return this.failureCode ? { ...status, error: this.failureCode } : status;
  }
  getIsResponding() {
    return this.pending || this.instructor.getIsResponding();
  }
  updateContext(_context: ProviderContext) {}
  submitTurn() {
    throw new Error("TRAINING_NATIVE_ONLY");
  }
  interrupt() {
    this.invalidateTurn();
    this.instructor.interrupt();
  }
  abortInput() {
    void this.discard().catch(() => this.disconnect());
  }
  onHealth: ConversationProvider["onHealth"] = (callback) => {
    this.health = callback;
  };
  onTranscript: ConversationProvider["onTranscript"] = (callback) =>
    this.instructor.onTranscript(callback);
  onResponseText: ConversationProvider["onResponseText"] = (callback) =>
    this.instructor.onResponseText(callback);
  onResponseDone: ConversationProvider["onResponseDone"] = (callback) =>
    this.instructor.onResponseDone(callback);
  onToolProposal: ConversationProvider["onToolProposal"] = () => {};
}
