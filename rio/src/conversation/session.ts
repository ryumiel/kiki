import { randomBytes, randomUUID } from "node:crypto";
import type {
  Binding,
  ContextSnapshot,
  QueryResult,
} from "../contracts/generated-types";
import type { InternalToolResponse } from "../coordinator/coordinator";
import type { OwnedAudioEvent } from "../coordinator/owned-audio";
import { playerMatches } from "../core/context";
import { ReadOnlyTurn } from "../core/context-query";
import { qualifyRadioResult } from "../core/radio-context";
import { encodeNativeClient } from "../transport/native-client";
import type { ConversationMode } from "../transport/native-source";
import {
  CONVERSATION_INSTRUCTIONS,
  GENERAL_CONVERSATION_INSTRUCTIONS,
  INITIAL_AIRBRIDGE_PROFILE,
} from "./policy";
import type {
  ConversationProvider,
  NativeAudioEvent,
  NativeConversationProvider,
  NativeToolProposal,
  NativeTranscriptEvent,
  ProviderContext,
  ProviderSessionConfig,
  ProviderToolResult,
} from "./provider";
import {
  isReadOnlyTool,
  qualifyCockpitResult,
  qualifyNavigationResult,
  READ_ONLY_TOOLS,
  type ReadOnlyQueries,
  readOnlyQuery,
} from "./read-only-tools";
import {
  CONVERSATION_TOOLS,
  dispatchProposal,
  type ToolDispatcher,
  toolOutcome,
  validateProposal,
} from "./tools";

const nativeProfile: {
  audio: { max_frame_samples: number };
  limits: { outcome_capacity: number; max_utterance_samples: number };
} = require("../../../contracts/native-client-v2.json");
const MAX_NATIVE_RESPONSE_IDS = 128;
const MAX_INTEGRATION_PCM_BYTES = 20 * 24_000 * 2;
type IntegrationOutput = {
  connectionId: string;
  token: string;
  submittedSamples: number;
  fenced: boolean;
  reconciled: boolean;
  terminalSamples?: number | null;
  resolveEvidence?: (samples: number | null) => void;
};
type IntegrationInput = {
  connectionId: string;
  provider: ConversationProvider;
  chunks: Buffer[] | null;
  bytes: number;
  released: boolean;
  ready: boolean;
  retirementToken: string | null;
};
type OutcomeRecord = {
  trace_id: string;
  operation_id: string;
  intent_id: string;
  result: "queued" | "executed" | "rejected" | "unknown";
  reason: string;
};
type NativeInput = {
  id: number;
  samples: number;
  timer: ReturnType<typeof setTimeout>;
};
type NativeOutput = {
  id: number;
  responseId: string;
  itemId: string;
  contentIndex: number;
  samples: number;
  played: number;
  done: boolean;
  timer: ReturnType<typeof setTimeout> | null;
};
type NativeOperation = {
  id: string;
  provider: ConversationProvider;
  native: NativeConversationProvider;
  ready: boolean;
  authorityEpoch: number;
  responseId: string | null;
  responseIds: Set<string>;
  responseTimer: ReturnType<typeof setTimeout> | null;
  pendingResponseTimer: ReturnType<typeof setTimeout> | null;
  committed: boolean;
  entitlement: "initial" | "continuation" | null;
  generationDone: boolean;
  expectedOutput: {
    itemId: string;
    contentIndex: number;
    finalSamples: number;
  } | null;
  completedOutput: {
    itemId: string;
    contentIndex: number;
    samples: number;
  } | null;
  audioFinalized: boolean;
  pendingDeliveries: number;
  input: NativeInput | null;
  inputRetirement: Promise<boolean> | null;
  inputAborting: boolean;
  lastUtterance: number;
  output: NativeOutput | null;
  lastOutput: number;
  calls: Set<string>;
  reconciling: boolean;
  responseRetirement: Promise<boolean> | null;
  retirementStopped: boolean;
};
const positiveId = (value: number) =>
  Number.isSafeInteger(value) && value > 0 && value <= 2_147_483_647;
function boundedReason(reason: unknown): string {
  if (reason === "context_changed") return "CONTEXT_CHANGED";
  if (typeof reason === "string" && /^[A-Z][A-Z0-9_]{0,127}$/.test(reason))
    return reason;
  return "CORE_REJECTED";
}
async function within<T>(
  value: Promise<T> | T,
  ms: number,
  fallback: T,
): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | null = null;
  try {
    return await Promise.race([
      Promise.resolve(value),
      new Promise<T>((resolve) => {
        timer = setTimeout(() => resolve(fallback), ms);
      }),
    ]);
  } finally {
    if (timer) clearTimeout(timer);
  }
}

export interface ConversationObserver {
  integrationSubmitted?(): void;
  continuityLost?(): void;
  nativeTranscript?: (
    operationId: string,
    speaker: "pilot" | "rio",
    text: string,
    final: boolean,
    role?: NativeTranscriptEvent["role"],
  ) => void;
  nativeAudio?: (
    operationId: string,
    outputId: number,
    startSample: number,
    pcm: Buffer,
  ) => boolean;
  nativeOutputDone?: (
    operationId: string,
    outputId: number,
    finalSamples: number,
  ) => void;
  nativeInputAborted?: (
    operationId: string,
    utteranceId: number,
    reason: string,
  ) => void;
  nativeOutputAborted?: (
    operationId: string,
    outputId: number,
    reason: string,
  ) => void;
  nativeOperationEnded?: (operationId: string, reason: string) => void;
  nativeOutcome?: (record: OutcomeRecord) => void;
  transcript?: (
    text: string,
    speaker: "pilot" | "kiki",
    final: boolean,
  ) => void;
  health?: (ready: boolean, terminalReason?: string) => void;
  done?: () => void;
  inputEnded?: (submitted: boolean) => void;
  interruption?: (key: string) => void;
}

/** One conversation owner. No command replay, even after timeout or reconnection. */
export class ConversationSession {
  private integrationEnabled = false;
  private integrationConnection: string | null = null;
  private integrationOutputs = new Map<string, IntegrationOutput>();
  private integrationDrained: IntegrationOutput | null = null;
  private integrationCurrentToken: string | null = null;
  private integrationInput: IntegrationInput | null = null;
  private readOnlyTurn: ReadOnlyTurn | null = null;
  private lifecycleEnabled = false;
  private currentBinding: Binding | null = null;
  private currentContextActive = false;
  private rejectedBinding: Binding | null = null;
  private turnBinding: Binding | null = null;
  private turnInterruption: number | null = null;
  readonly conversationId = randomUUID();
  private context: ProviderContext = { channel: null };
  private provider: ConversationProvider | null = null;
  private legacyReplacements = 0;
  private generation = 0;
  private interruption = 0;
  private readonly interruptionKeys = new Set<string>();
  private pressInterruptionKey: string | null = null;
  private calls = new Set<string>();
  private pending = new Set<() => void>();
  private pressed = false;
  private hasAudio = false;
  private pressTimer: ReturnType<typeof setTimeout> | null = null;
  private nativeOperation: NativeOperation | null = null;
  private nativeStart: Promise<string | null> | null = null;
  private nativeProvider: ConversationProvider | null = null;
  private nativeEpoch = 0;
  private nativeCleanup: Promise<void> = Promise.resolve();
  private nativeQuarantined = false;
  private nativeRetiring = false;
  private nativeLifecycleFences = 0;
  private nativeCleanupOwner: ConversationProvider | null = null;
  private outcomes = new Map<
    string,
    { record?: OutcomeRecord; expires?: ReturnType<typeof setTimeout> }
  >();
  constructor(
    private readonly core: ToolDispatcher,
    private readonly observer: ConversationObserver = {},
    private readonly timeoutMs = 10_000,
    private readonly mode: ConversationMode = "dcs",
    private readonly stateSource?: () => string,
    private readonly bindingSource?: () => Binding | null | undefined,
    private readonly readOnlyQueries?: ReadOnlyQueries,
  ) {}

  private conversationTools(): ProviderSessionConfig["tools"] {
    if (this.mode !== "dcs") return [];
    return this.readOnlyQueries?.snapshot()?.context_protocol === 1
      ? [...CONVERSATION_TOOLS, ...READ_ONLY_TOOLS]
      : CONVERSATION_TOOLS;
  }

  private async queryProposal(
    proposal: import("./provider").ProviderToolProposal,
    authorized: () => boolean,
  ): Promise<ProviderToolResult | null> {
    const turn = this.readOnlyTurn;
    if (!turn || this.mode !== "dcs" || !authorized()) return null;
    const query = readOnlyQuery(proposal, turn.snapshot);
    const qualify = (result: QueryResult): QueryResult => {
      const latest = this.readOnlyQueries?.snapshot() ?? null;
      if (proposal.name === "query_cockpit") {
        return qualifyCockpitResult(result, turn.snapshot, latest);
      }
      if (proposal.name === "query_navigation") {
        return qualifyNavigationResult(
          result,
          turn.snapshot,
          latest,
          query as Extract<
            import("../contracts/generated-types").QueryRequest["query"],
            { kind: "navigation" }
          >,
        );
      }
      if (proposal.name === "query_radio_history")
        return qualifyRadioResult(result, latest);
      return this.readOnlyQueries?.qualify?.(proposal, result) ?? result;
    };
    const result = await turn.query(
      proposal.callId,
      query,
      authorized,
      { name: proposal.name, arguments: proposal.arguments },
      qualify,
    );
    if (!result || this.readOnlyTurn !== turn || !authorized()) return null;
    if (
      result.error === "binding_changed" ||
      !playerMatches(turn.snapshot.binding, result.binding)
    ) {
      // Mission-scoped data can survive a seat change, but its response cannot
      // continue a known-obsolete turn, even before SSE catches up.
      this.rejectCurrentContext();
      return null;
    }
    return { output: JSON.stringify(result), continueResponse: true };
  }

  private captureContext(): ProviderContext {
    this.readOnlyTurn?.cancel();
    this.readOnlyTurn = null;
    if (this.mode !== "dcs") return { ...this.context };
    this.turnInterruption = this.interruption;
    const observedBinding = this.bindingSource?.();
    const versionOne = this.lifecycleEnabled || observedBinding !== undefined;
    if (versionOne) {
      this.turnBinding =
        observedBinding === undefined ? this.currentBinding : observedBinding;
      if (this.turnBinding) this.turnBinding = { ...this.turnBinding };
      if (this.lifecycleEnabled && !this.currentContextActive)
        this.turnBinding = null;
    }
    const queries = this.readOnlyQueries;
    const snapshot = queries?.snapshot();
    if (
      queries &&
      snapshot?.context_protocol === 1 &&
      this.turnCurrent(snapshot.binding) &&
      this.turnBinding &&
      playerMatches(snapshot.binding, this.turnBinding)
    ) {
      this.readOnlyTurn = new ReadOnlyTurn(
        structuredClone(snapshot),
        queries.transport,
      );
    }
    let state: { state?: string } = {};
    if (this.lifecycleEnabled && !this.currentContextActive)
      state = {
        state:
          "Current DCS state unavailable: waiting for a fresh binding. All earlier cockpit and addressing facts are withdrawn.",
      };
    else if (this.stateSource) state = { state: this.stateSource() };
    return {
      ...this.context,
      ...state,
      ...(this.readOnlyQueries
        ? {
            readOnlyTools:
              snapshot?.context_protocol === 1 ? READ_ONLY_TOOLS : [],
          }
        : {}),
      ...(versionOne ? { binding: this.turnBinding } : {}),
    };
  }

  private turnCurrent(binding = this.turnBinding): boolean {
    if (this.mode !== "dcs") return true;
    if (this.lifecycleEnabled && !this.currentContextActive) return false;
    const observed = this.bindingSource?.();
    if (!this.lifecycleEnabled && observed === undefined) return true;
    return playerMatches(
      binding,
      observed === undefined ? this.currentBinding : observed,
    );
  }

  private turnOutputCurrent(): boolean {
    if (this.mode !== "dcs" || !this.lifecycleEnabled) return true;
    // A fresh unavailable turn may explain the missing state without gaining
    // DCS tool authority. Interruptions still retire its output immediately.
    return (
      this.turnInterruption === this.interruption &&
      (this.turnBinding === null || this.turnCurrent())
    );
  }

  private rejectCurrentContext(): void {
    if (
      this.turnBinding &&
      playerMatches(this.turnBinding, this.currentBinding)
    ) {
      this.rejectedBinding = { ...this.turnBinding };
      this.currentContextActive = false;
    }
    this.turnBinding = null;
    this.context = { channel: null };
    if (this.integrationEnabled) {
      this.recoverIntegration();
      return;
    }
    this.resetPress();
    try {
      this.interrupt();
    } finally {
      for (const cancel of this.pending) cancel();
      this.pending.clear();
    }
  }

  /** A lifecycle barrier cancels work; it never submits a replacement request. */
  updateLifecycle(snapshot: ContextSnapshot | null): void {
    if (this.mode !== "dcs") return;
    const previous = this.currentBinding;
    this.lifecycleEnabled = true;
    if (!playerMatches(this.rejectedBinding, snapshot?.binding))
      this.rejectedBinding = null;
    this.currentContextActive =
      snapshot?.lifecycle.status === "active" && this.rejectedBinding === null;
    this.currentBinding = snapshot ? { ...snapshot.binding } : null;
    const next = this.currentBinding;
    if (
      previous &&
      next &&
      previous.core_instance_id === next.core_instance_id &&
      previous.generation === next.generation &&
      previous.mission_id === next.mission_id &&
      previous.player_revision === next.player_revision
    )
      return;
    const missionChanged =
      !!previous &&
      !!next &&
      (previous.core_instance_id !== next.core_instance_id ||
        previous.generation !== next.generation ||
        previous.mission_id !== next.mission_id);
    this.turnBinding = null;
    this.context = { channel: null };
    if (this.integrationEnabled) {
      if (
        missionChanged ||
        this.integrationInput ||
        this.integrationOutputs.size > 0 ||
        this.provider?.getIsResponding()
      )
        this.recoverIntegration();
      return;
    }
    const op = this.nativeOperation;
    this.nativeLifecycleFences++;
    try {
      if (op && (missionChanged || (op.entitlement && !op.responseId))) {
        // An unidentified generation cannot be retired by clearing local state.
        void this.endNative(op.id, "CONTEXT_CHANGED");
      } else if (op) {
        op.entitlement = null;
        void this.retireNativeResponse(op, "CONTEXT_CHANGED");
        this.abortNativeInput(op, "CONTEXT_CHANGED");
      }
      if (this.pressed) this.cancelInput();
      this.interrupt();
      for (const cancel of this.pending) cancel();
      this.pending.clear();
      if (missionChanged && !op && this.provider)
        void this.replace(this.provider).catch(() =>
          this.observer.health?.(false, "CONTEXT_RESET_FAILED"),
        );
    } finally {
      this.nativeLifecycleFences--;
    }
  }

  nativeOperationId(): string | null {
    return this.nativeOperation?.id ?? null;
  }
  startNative(
    provider: ConversationProvider,
    ready: boolean,
  ): Promise<string | null> {
    const adapter = provider.native;
    if (
      !adapter ||
      !ready ||
      this.provider ||
      this.legacyReplacements > 0 ||
      this.nativeQuarantined ||
      this.nativeRetiring ||
      (this.nativeProvider && this.nativeProvider !== provider)
    )
      return Promise.resolve(null);
    if (this.nativeStart) return this.nativeStart;
    if (this.nativeOperation) return Promise.resolve(this.nativeOperation.id);
    const epoch = ++this.nativeEpoch;
    let providerHealthy = true;
    this.nativeProvider = provider;
    const deadline = new Promise<never>((_, reject) => {
      const timer = setTimeout(
        () => reject(new Error("NATIVE_SETUP_TIMEOUT")),
        Math.min(60_000, Math.max(10_000, adapter.setupTimeoutMs ?? 10_000)),
      );
      this.nativeSetupTimer = timer;
    });
    const run = (async () => {
      try {
        await this.nativeCleanup;
        if (epoch !== this.nativeEpoch) {
          this.scheduleNativeCleanup(provider);
          return null;
        }
        provider.configure({
          instructions:
            this.mode !== "dcs"
              ? GENERAL_CONVERSATION_INSTRUCTIONS
              : CONVERSATION_INSTRUCTIONS,
          tools: this.conversationTools(),
          profile: INITIAL_AIRBRIDGE_PROFILE,
        });
        adapter.onNativeToolProposal((proposal) =>
          this.nativeProposal(proposal),
        );
        adapter.onNativeAudio((event) => this.nativeAudio(event));
        adapter.onNativeTranscript((event) => this.nativeTranscript(event));
        adapter.onNativeResponse((id, responseId) =>
          this.nativeResponse(id, responseId),
        );
        adapter.onNativeGenerationDone((id, responseId, output) =>
          this.nativeGenerationDone(id, responseId, output),
        );
        adapter.onNativeOutputDone((id, responseId, samples) =>
          this.nativeOutputDone(id, responseId, samples),
        );
        provider.onHealth((connected) => {
          if (epoch !== this.nativeEpoch) return;
          if (!connected) providerHealthy = false;
          if (!connected && this.nativeOperation?.provider === provider) {
            const id = this.nativeOperation.id;
            void this.endNative(id, "PROVIDER_LOST");
            this.observe(() => this.observer.health?.(false, "PROVIDER_LOST"));
          }
        });
        const connect = provider.connect();
        this.nativePendingConnect = connect;
        await Promise.race([connect, deadline]);
        if (epoch !== this.nativeEpoch) {
          this.scheduleNativeCleanup(provider, connect);
          return null;
        }
        if (provider.getStatus().state !== "connected")
          throw new Error("NATIVE_NOT_READY");
        const id = randomBytes(16).toString("hex");
        const operation: NativeOperation = {
          id,
          provider,
          native: adapter,
          ready,
          authorityEpoch: 0,
          responseId: null,
          responseIds: new Set(),
          responseTimer: null,
          pendingResponseTimer: null,
          committed: false,
          entitlement: null,
          generationDone: false,
          expectedOutput: null,
          completedOutput: null,
          audioFinalized: false,
          pendingDeliveries: 0,
          input: null,
          inputRetirement: null,
          inputAborting: false,
          lastUtterance: 0,
          output: null,
          lastOutput: 0,
          calls: new Set(),
          reconciling: false,
          responseRetirement: null,
          retirementStopped: false,
        };
        adapter.bindNativeOperation(id);
        if (
          epoch !== this.nativeEpoch ||
          !providerHealthy ||
          provider.getStatus().state !== "connected"
        ) {
          this.scheduleNativeCleanup(provider);
          return null;
        }
        provider.updateContext(this.context);
        if (
          epoch !== this.nativeEpoch ||
          !providerHealthy ||
          provider.getStatus().state !== "connected"
        ) {
          this.scheduleNativeCleanup(provider);
          return null;
        }
        this.nativeOperation = operation;
        return id;
      } catch {
        if (epoch === this.nativeEpoch) ++this.nativeEpoch;
        this.scheduleNativeCleanup(
          provider,
          this.nativePendingConnect ?? undefined,
        );
        return null;
      } finally {
        if (this.nativeSetupTimer) clearTimeout(this.nativeSetupTimer);
        this.nativeSetupTimer = null;
        this.nativePendingConnect = null;
        this.nativeStart = null;
      }
    })();
    this.nativeStart = run;
    return run;
  }
  private nativeSetupTimer: ReturnType<typeof setTimeout> | null = null;
  private nativePendingConnect: Promise<void> | null = null;
  private observe(callback: () => void): void {
    try {
      callback();
    } catch {
      /* Observation cannot own retirement. */
    }
  }
  private scheduleNativeCleanup(
    provider: ConversationProvider,
    pending?: Promise<void>,
    retirement?: Promise<boolean>,
  ): void {
    if (this.nativeCleanupOwner === provider) return;
    this.nativeQuarantined = true;
    this.nativeCleanupOwner = provider;
    let cleanup!: Promise<void>;
    cleanup = (async () => {
      // Closed-operation retirement owns a bounded opportunity on this exact
      // attachment. Pending-connect cancellation retains its separate path.
      if (retirement) await retirement;
      if (pending) {
        // Cancellation must reach the adapter even if connect never settles.
        let initial: Promise<boolean>;
        try {
          initial = Promise.resolve(provider.disconnect()).then(
            () => true,
            () => false,
          );
        } catch {
          initial = Promise.resolve(false);
        }
        await pending.catch(() => {});
        await provider.disconnect();
        if (!(await initial)) throw new Error("NATIVE_CLEANUP_UNCONFIRMED");
      } else {
        await provider.disconnect();
      }
      if (
        this.nativeCleanup !== cleanup ||
        this.nativeCleanupOwner !== provider
      )
        throw new Error("NATIVE_CLEANUP_UNCONFIRMED");
      if (this.nativeProvider === provider) this.nativeProvider = null;
      this.nativeCleanupOwner = null;
      this.nativeQuarantined = false;
    })();
    this.nativeCleanup = cleanup;
    // Start cancellation need not await cleanup, but a rejected disconnect
    // must remain a failed confirmation without becoming an unhandled promise.
    void this.nativeCleanup.catch(() => {});
  }
  async endNative(
    operationId: string | null,
    reason = "OPERATION_ENDED",
  ): Promise<boolean> {
    const op = this.nativeOperation;
    if (!op) {
      if (operationId !== null || !this.nativeStart) return false;
      ++this.nativeEpoch;
      if (this.nativeProvider)
        this.scheduleNativeCleanup(
          this.nativeProvider,
          this.nativePendingConnect ?? undefined,
        );
      return true;
    }
    if (operationId !== null && operationId !== op.id) return false;
    this.nativeOperation = null;
    let operationRetired = true;
    try {
      op.native.retireNativeOperation?.();
    } catch {
      operationRetired = false;
    }
    const epoch = ++this.nativeEpoch;
    this.nativeRetiring = true;
    this.clearPendingResponse(op);
    for (const cancel of this.pending) cancel();
    const inputRetirement = this.abortNativeInput(op, reason);
    const responseRetirement = this.retireNativeResponse(op, reason);
    const retirement = within(
      Promise.all([inputRetirement, responseRetirement]).then(
        (confirmed) => operationRetired && confirmed.every(Boolean),
      ),
      5_000,
      false,
    ).then((confirmed) => {
      // A late cancellation must never initiate history against a disposed or
      // successor attachment, and late success cannot undo this deadline.
      if (!confirmed) op.retirementStopped = true;
      return confirmed;
    });
    this.scheduleNativeCleanup(op.provider, undefined, retirement);
    const cleanup = this.nativeCleanup;
    const cleanupConfirmed = this.nativeCleanupWait(cleanup);
    void Promise.all([retirement, cleanupConfirmed]).then((confirmed) => {
      if (
        confirmed.every(Boolean) &&
        this.nativeEpoch === epoch &&
        this.nativeCleanup === cleanup &&
        this.nativeOperation === null &&
        this.nativeProvider === null &&
        this.nativeCleanupOwner === null
      )
        this.nativeRetiring = false;
    });
    this.observe(() => this.observer.nativeOperationEnded?.(op.id, reason));
    return cleanupConfirmed;
  }
  private async nativeCleanupWait(cleanup: Promise<void>): Promise<boolean> {
    let timer: ReturnType<typeof setTimeout> | null = null;
    const confirmed = await Promise.race([
      cleanup.then(
        () => true,
        () => false,
      ),
      new Promise<boolean>((resolve) => {
        timer = setTimeout(() => resolve(false), 5_000);
      }),
    ]);
    if (timer) clearTimeout(timer);
    return confirmed;
  }
  private currentNative(id: string): NativeOperation | null {
    const op = this.nativeOperation;
    return op?.id === id ? op : null;
  }
  private clearPendingResponse(op: NativeOperation): void {
    if (op.pendingResponseTimer) clearTimeout(op.pendingResponseTimer);
    op.pendingResponseTimer = null;
    op.entitlement = null;
  }
  private grantPendingResponse(
    op: NativeOperation,
    entitlement: "initial" | "continuation",
  ): void {
    this.clearPendingResponse(op);
    op.committed = true;
    op.entitlement = entitlement;
    op.pendingResponseTimer = setTimeout(() => {
      if (this.currentNative(op.id) === op && op.entitlement === entitlement)
        void this.endNative(op.id, "GENERATION_TIMEOUT");
    }, 30_000);
    op.pendingResponseTimer.unref?.();
  }
  nativeReady(id: string, ready: boolean): boolean {
    const op = this.currentNative(id);
    if (!op) return false;
    op.ready = ready;
    if (!ready) {
      if (op.entitlement && !op.responseId) {
        void this.endNative(id, "READINESS_LOST");
        return true;
      }
      op.authorityEpoch++;
      op.committed = false;
      op.entitlement = null;
      this.clearPendingResponse(op);
      for (const cancel of this.pending) cancel();
      void this.retireNativeResponse(op, "READINESS_LOST");
      this.abortNativeInput(op, "READINESS_LOST");
    }
    return true;
  }
  nativePress(
    id: string,
    utteranceId: number,
    interruptedOutputId: number | null = null,
    playedSamples = 0,
  ): boolean {
    const op = this.currentNative(id);
    if (
      op?.ready &&
      !this.nativeLifecycleFences &&
      !op.responseId &&
      op.entitlement &&
      !op.inputAborting
    ) {
      let cancellation: boolean | Promise<boolean> | undefined;
      try {
        cancellation = op.native.cancelNativePendingTurn?.();
      } catch {
        void this.endNative(id, "INPUT_DISCARD_FAILED");
        return false;
      }
      if (cancellation) {
        op.committed = false;
        op.entitlement = null;
        op.authorityEpoch++;
        this.clearPendingResponse(op);
        if (typeof cancellation !== "boolean") {
          op.inputAborting = true;
          const retirement = within(
            Promise.resolve(cancellation).then(Boolean, () => false),
            5000,
            false,
          );
          op.inputRetirement = retirement;
          void retirement.then((confirmed) => {
            if (this.currentNative(op.id) !== op) return;
            if (!confirmed) void this.endNative(op.id, "INPUT_DISCARD_FAILED");
            else op.inputAborting = false;
          });
          return false;
        }
      }
    }
    if (
      !op ||
      !op.ready ||
      this.nativeLifecycleFences > 0 ||
      op.reconciling ||
      op.inputAborting ||
      op.input ||
      (op.entitlement !== null && !op.responseId) ||
      !positiveId(utteranceId) ||
      utteranceId <= op.lastUtterance
    )
      return false;
    if (op.output) {
      if (
        interruptedOutputId !== op.output.id ||
        !Number.isSafeInteger(playedSamples) ||
        playedSamples < op.output.played ||
        playedSamples > op.output.samples
      ) {
        void this.endNative(id, "INVALID_PLAYBACK");
        return false;
      }
      op.output.played = playedSamples;
    } else if (interruptedOutputId !== null || playedSamples !== 0) {
      void this.endNative(id, "INVALID_PLAYBACK");
      return false;
    }
    if (
      this.mode === "training" &&
      op.native.responseHistory !== "provider" &&
      op.responseId &&
      !op.output
    ) {
      // Local interpretation/synthesis has no provider-history retirement.
      op.native.interruptNativePending?.();
      op.responseId = null;
      if (op.responseTimer) clearTimeout(op.responseTimer);
      op.responseTimer = null;
      this.clearPendingResponse(op);
    }
    if (op.responseId) {
      void this.retireNativeResponse(op, "INTERRUPTED");
      return false;
    }
    op.committed = false;
    op.entitlement = null;
    op.authorityEpoch++;
    op.lastUtterance = utteranceId;
    const timer = setTimeout(
      () => this.abortNativeInput(op, "INPUT_TIMEOUT"),
      20_000,
    );
    op.input = { id: utteranceId, samples: 0, timer };
    try {
      op.native.prepareNativeTurn?.({
        operationId: op.id,
        utteranceId,
        authorityEpoch: op.authorityEpoch,
      });
    } catch {
      void this.endNative(id, "INPUT_PREPARATION_FAILED");
      return false;
    }
    return true;
  }
  nativeInput(
    id: string,
    utteranceId: number,
    startSample: number,
    pcm: Buffer,
  ): boolean {
    const op = this.currentNative(id);
    if (!op) return false;
    const input = op.input;
    if (!input) return false;
    if (input.id !== utteranceId) {
      this.abortNativeInput(op, "INPUT_ID_MISMATCH");
      return false;
    }
    const samples = Buffer.isBuffer(pcm) ? pcm.length / 2 : 0;
    if (
      !Number.isInteger(samples) ||
      samples < 1 ||
      samples > nativeProfile.audio.max_frame_samples ||
      startSample !== input.samples ||
      input.samples + samples > nativeProfile.limits.max_utterance_samples
    ) {
      this.abortNativeInput(op, "INVALID_INPUT");
      return false;
    }
    try {
      op.native.appendNativeInput(pcm);
      input.samples += samples;
      return true;
    } catch {
      void this.endNative(id, "INPUT_APPEND_FAILED");
      return false;
    }
  }
  nativeRelease(
    id: string,
    utteranceId: number,
    finalSamples: number,
  ): boolean {
    const op = this.currentNative(id);
    if (!op || !op.input) return false;
    if (op.input.id !== utteranceId) {
      this.abortNativeInput(op, "INPUT_ID_MISMATCH");
      return false;
    }
    const input = op.input;
    if (finalSamples !== input.samples) {
      this.abortNativeInput(op, "INPUT_COUNT_MISMATCH");
      return false;
    }
    if (!input.samples) {
      // Preparation may own a transcription turn even before the first frame.
      // Retire it before another press; empty input still has no abort event.
      void this.abortNativeInput(op, null);
      return false;
    }
    const authorityEpoch = op.authorityEpoch;
    try {
      op.provider.updateContext(this.captureContext());
      if (
        this.currentNative(id) !== op ||
        !op.ready ||
        op.authorityEpoch !== authorityEpoch ||
        op.input !== input ||
        op.inputAborting ||
        op.reconciling ||
        op.provider.getStatus().state !== "connected"
      ) {
        if (this.currentNative(id) === op && op.input === input)
          this.abortNativeInput(op, "INPUT_REVOKED");
        return false;
      }
      clearTimeout(input.timer);
      op.input = null;
      this.grantPendingResponse(op, "initial");
      op.native.commitNativeInput({
        operationId: op.id,
        utteranceId,
        authorityEpoch,
      });
      return true;
    } catch {
      op.committed = false;
      this.clearPendingResponse(op);
      void this.endNative(id, "INPUT_COMMIT_FAILED");
      return false;
    }
  }
  nativeAbortInput(id: string, utteranceId: number): boolean {
    const op = this.currentNative(id);
    if (!op || !positiveId(utteranceId) || op.input?.id !== utteranceId)
      return false;
    this.abortNativeInput(op, "INPUT_ABORTED");
    return true;
  }
  private abortNativeInput(
    op: NativeOperation,
    reason: string | null,
  ): Promise<boolean> {
    const input = op.input;
    if (!input) return op.inputRetirement ?? Promise.resolve(true);
    clearTimeout(input.timer);
    op.input = null;
    op.inputAborting = true;
    op.authorityEpoch++;
    op.committed = false;
    this.clearPendingResponse(op);
    let settleDiscard!: (confirmed: boolean) => void;
    const discard = new Promise<boolean>((resolve) => {
      settleDiscard = resolve;
    });
    const boundedDiscard = within(discard, 5_000, false);
    void boundedDiscard.then((confirmed) => {
      if (!confirmed) {
        if (this.currentNative(op.id) === op)
          void this.endNative(op.id, "INPUT_DISCARD_FAILED");
      } else if (this.currentNative(op.id) === op) {
        op.inputAborting = false;
      }
    });
    op.inputRetirement = boundedDiscard;
    try {
      Promise.resolve(op.native.discardNativeInput()).then(
        () => settleDiscard(true),
        () => settleDiscard(false),
      );
    } catch {
      settleDiscard(false);
    }
    if (reason !== null)
      this.observe(() =>
        this.observer.nativeInputAborted?.(op.id, input.id, reason),
      );
    return boundedDiscard;
  }
  nativeResponse(id: string, responseId: string): boolean {
    const op = this.currentNative(id);
    if (
      !op ||
      !op.ready ||
      !op.committed ||
      !op.entitlement ||
      op.input ||
      op.inputAborting ||
      op.reconciling ||
      op.responseId ||
      typeof responseId !== "string" ||
      !responseId ||
      responseId.length > 128 ||
      op.responseIds.has(responseId)
    )
      return false;
    if (op.responseIds.size >= MAX_NATIVE_RESPONSE_IDS) {
      void this.endNative(id, "RESPONSE_CAPACITY");
      return false;
    }
    op.responseIds.add(responseId);
    this.clearPendingResponse(op);
    op.responseId = responseId;
    op.generationDone = false;
    op.expectedOutput = null;
    op.completedOutput = null;
    op.audioFinalized = false;
    op.responseTimer = setTimeout(() => {
      void this.endNative(id, "GENERATION_TIMEOUT");
    }, 30_000);
    return true;
  }
  private finishNativeResponse(op: NativeOperation): void {
    const responseId = op.responseId;
    if (
      responseId &&
      this.currentNative(op.id) === op &&
      op.ready &&
      !op.reconciling &&
      op.generationDone &&
      !op.output &&
      (!op.expectedOutput || (op.audioFinalized && !!op.completedOutput)) &&
      op.pendingDeliveries === 0
    ) {
      op.responseId = null;
      if (op.responseTimer) clearTimeout(op.responseTimer);
      op.responseTimer = null;
      if (op.entitlement === "continuation")
        this.grantPendingResponse(op, "continuation");
      else {
        op.committed = false;
        this.clearPendingResponse(op);
      }
      try {
        op.native.notifyNativeResponseRetired(op.id, responseId);
      } catch {
        if (this.currentNative(op.id) === op)
          void this.endNative(op.id, "RESPONSE_RETIREMENT_NOTIFY_FAILED");
      }
    }
  }
  nativeGenerationDone(
    id: string,
    responseId: string,
    output?: { itemId: string; contentIndex: number; finalSamples: number },
  ): boolean {
    const op = this.currentNative(id);
    if (
      !op ||
      op.responseId !== responseId ||
      op.generationDone ||
      !op.ready ||
      op.reconciling
    )
      return false;
    const prior = op.output ?? op.completedOutput;
    if (output) {
      if (
        typeof output.itemId !== "string" ||
        !output.itemId ||
        output.itemId.length > 128 ||
        !Number.isSafeInteger(output.contentIndex) ||
        output.contentIndex < 0 ||
        !Number.isSafeInteger(output.finalSamples) ||
        output.finalSamples < 1 ||
        output.finalSamples > 1_440_000 ||
        (prior &&
          (prior.itemId !== output.itemId ||
            prior.contentIndex !== output.contentIndex ||
            prior.samples > output.finalSamples)) ||
        (op.audioFinalized && prior?.samples !== output.finalSamples)
      ) {
        void this.endNative(id, "INVALID_OUTPUT");
        return false;
      }
    } else if (prior || op.audioFinalized) {
      void this.endNative(id, "INVALID_OUTPUT");
      return false;
    }
    op.expectedOutput = output ?? null;
    op.generationDone = true;
    if (op.responseTimer) clearTimeout(op.responseTimer);
    op.responseTimer = null;
    this.finishNativeResponse(op);
    return true;
  }
  private nativeTranscript(event: NativeTranscriptEvent): boolean {
    const op = this.currentNative(event.operationId);
    if (!op) return false;
    if (
      (event.speaker === "rio" &&
        (op.responseId === null || event.responseId !== op.responseId)) ||
      (event.speaker === "pilot" && event.responseId !== null)
    )
      return false;
    try {
      if (event.role !== undefined && this.mode !== "training")
        throw new Error("TRANSCRIPT_ROLE_REJECTED");
      if (typeof event.text !== "string" || event.text.length > 8192)
        throw new Error("TRANSCRIPT_TOO_LONG");
      encodeNativeClient("server", {
        type: "transcript",
        operation_id: op.id,
        speaker: event.speaker,
        ...(event.role !== undefined ? { role: event.role } : {}),
        text: event.text,
        final: event.final,
      });
      if (this.observer.nativeTranscript)
        this.observer.nativeTranscript(
          op.id,
          event.speaker,
          event.text,
          event.final,
          event.role,
        );
      else
        this.observer.transcript?.(
          event.text,
          event.speaker === "rio" ? "kiki" : "pilot",
          event.final,
        );
      return this.currentNative(op.id) === op;
    } catch {
      void this.endNative(op.id, "TRANSCRIPT_REJECTED");
      return false;
    }
  }
  private nativeAudio(event: NativeAudioEvent): boolean {
    const op = this.currentNative(event.operationId);
    if (
      !op ||
      op.responseId !== event.responseId ||
      !op.ready ||
      (op.generationDone && !op.expectedOutput) ||
      op.audioFinalized ||
      op.reconciling
    )
      return false;
    const samples = event.pcm?.length / 2;
    const expected = op.expectedOutput;
    if (
      !event.itemId ||
      event.itemId.length > 128 ||
      !Number.isSafeInteger(event.contentIndex) ||
      event.contentIndex < 0 ||
      !Buffer.isBuffer(event.pcm) ||
      !Number.isInteger(samples) ||
      samples < 1
    ) {
      void this.endNative(op.id, "INVALID_OUTPUT");
      return false;
    }
    if (!op.output) {
      if (event.startSample !== 0 || samples > 1_440_000) {
        void this.endNative(op.id, "INVALID_OUTPUT");
        return false;
      }
      const id = ++op.lastOutput;
      op.output = {
        id,
        responseId: event.responseId,
        itemId: event.itemId,
        contentIndex: event.contentIndex,
        samples: 0,
        played: 0,
        done: false,
        timer: null,
      };
    }
    const output = op.output;
    if (
      output.responseId !== event.responseId ||
      output.itemId !== event.itemId ||
      output.contentIndex !== event.contentIndex ||
      output.done ||
      event.startSample !== output.samples ||
      output.samples + samples > 1_440_000 ||
      (expected &&
        (expected.itemId !== event.itemId ||
          expected.contentIndex !== event.contentIndex ||
          output.samples + samples > expected.finalSamples))
    ) {
      void this.endNative(op.id, "INVALID_OUTPUT");
      return false;
    }
    for (
      let offset = 0;
      offset < samples;
      offset += nativeProfile.audio.max_frame_samples
    ) {
      const frame = event.pcm.subarray(
        offset * 2,
        Math.min(samples, offset + nativeProfile.audio.max_frame_samples) * 2,
      );
      const start = output.samples;
      output.samples += frame.length / 2;
      let accepted = false;
      try {
        accepted =
          this.observer.nativeAudio?.(op.id, output.id, start, frame) !== false;
      } catch {
        accepted = false;
      }
      if (
        !accepted ||
        this.currentNative(op.id) !== op ||
        op.output !== output
      ) {
        void this.endNative(op.id, "OUTPUT_REJECTED");
        return false;
      }
    }
    if (output.samples > output.played && !output.timer)
      output.timer = setTimeout(
        () => void this.endNative(op.id, "OUTPUT_TIMEOUT"),
        5_000,
      );
    return true;
  }
  nativeOutputDone(
    id: string,
    responseId: string,
    finalSamples: number,
  ): boolean {
    const op = this.currentNative(id);
    const output = op?.output;
    if (!op || op.responseId !== responseId) return false;
    if (op.audioFinalized || output?.done) return false;
    if (
      !output ||
      output.samples !== finalSamples ||
      (op.generationDone &&
        (!op.expectedOutput || op.expectedOutput.finalSamples !== finalSamples))
    ) {
      void this.endNative(id, "OUTPUT_COUNT_MISMATCH");
      return false;
    }
    output.done = true;
    op.audioFinalized = true;
    try {
      this.observer.nativeOutputDone?.(op.id, output.id, finalSamples);
      if (this.currentNative(id) !== op || op.output !== output) return false;
    } catch {
      void this.endNative(id, "OUTPUT_OBSERVER_FAILED");
      return false;
    }
    return true;
  }
  nativePlayback(
    id: string,
    outputId: number,
    playedSamples: number,
    state: "playing" | "complete" | "aborted",
  ): boolean {
    const op = this.currentNative(id);
    const output = op?.output;
    if (!op || !output || output.id !== outputId) return false;
    if (
      !Number.isSafeInteger(playedSamples) ||
      playedSamples < output.played ||
      playedSamples > output.samples ||
      (state === "complete" &&
        (!output.done || playedSamples !== output.samples))
    ) {
      void this.endNative(id, "INVALID_PLAYBACK");
      return false;
    }
    if (state === "playing" && playedSamples === output.played) return true;
    output.played = playedSamples;
    if (output.timer) clearTimeout(output.timer);
    output.timer = null;
    if (state === "aborted") {
      void this.retireNativeResponse(op, "INTERRUPTED");
      return true;
    }
    if (state === "complete") {
      op.completedOutput = {
        itemId: output.itemId,
        contentIndex: output.contentIndex,
        samples: output.samples,
      };
      op.output = null;
      op.native.completeNativeDelivery?.(op.id, output.responseId);
      this.finishNativeResponse(op);
      return true;
    }
    if (output.samples > output.played)
      output.timer = setTimeout(
        () => void this.endNative(id, "OUTPUT_TIMEOUT"),
        5_000,
      );
    return true;
  }
  private async retireNativeResponse(
    op: NativeOperation,
    reason: string,
  ): Promise<boolean> {
    this.readOnlyTurn?.cancel();
    this.readOnlyTurn = null;
    if (op.reconciling) return op.responseRetirement ?? Promise.resolve(true);
    const responseId = op.responseId;
    const output = op.output;
    // nativeResponse resets completedOutput, and nativePlayback retains it only
    // after exact client completion. Its samples are therefore a measured cursor
    // for this response, even when playback finishes before provider generation.
    const completed = responseId ? op.completedOutput : null;
    const history = output
      ? {
          itemId: output.itemId,
          contentIndex: output.contentIndex,
          played: output.played,
        }
      : completed
        ? {
            itemId: completed.itemId,
            contentIndex: completed.contentIndex,
            played: completed.samples,
          }
        : null;
    op.authorityEpoch++;
    op.committed = false;
    this.clearPendingResponse(op);
    op.responseId = null;
    op.output = null;
    op.reconciling = true;
    let finish!: (confirmed: boolean) => void;
    op.responseRetirement = new Promise<boolean>((resolve) => {
      finish = resolve;
    });
    for (const cancel of this.pending) cancel();
    if (op.responseTimer) clearTimeout(op.responseTimer);
    op.responseTimer = null;
    if (output?.timer) clearTimeout(output.timer);
    if (output)
      this.observe(() =>
        this.observer.nativeOutputAborted?.(op.id, output.id, reason),
      );
    if (!responseId) {
      op.reconciling = false;
      finish(true);
      return true;
    }
    let confirmed = false;
    let failureReason = "CANCEL_FAILED";
    try {
      const cancel = Promise.resolve(
        op.native.cancelNativeResponse(responseId),
      );
      const timelyCancel = await within<boolean | null>(
        cancel.then(
          () => true,
          () => false,
        ),
        5_000,
        null,
      );
      if (timelyCancel === null) failureReason = "CANCEL_TIMEOUT";
      if (!timelyCancel || op.retirementStopped)
        throw new Error("CANCEL_FAILED");
      if (history) {
        failureReason = "UNRELIABLE_HISTORY";
        const reconcile = Promise.resolve(
          op.native.reconcileNativeHistory(
            history.itemId,
            history.contentIndex,
            history.played,
          ),
        );
        if (
          !(await within(
            reconcile.then(Boolean, () => false),
            5_000,
            false,
          ))
        )
          throw new Error("UNRELIABLE_HISTORY");
      }
      confirmed = true;
      if (this.currentNative(op.id) === op) op.reconciling = false;
    } catch {
      if (this.currentNative(op.id) === op)
        void this.endNative(op.id, failureReason);
    } finally {
      finish(confirmed);
    }
    return confirmed;
  }
  private async nativeProposal(
    proposal: NativeToolProposal,
  ): Promise<ProviderToolResult | null> {
    const op = this.currentNative(proposal.operationId);
    if (
      !op ||
      typeof op.responseId !== "string" ||
      !op.responseId ||
      typeof proposal.responseId !== "string" ||
      !proposal.responseId ||
      op.responseId !== proposal.responseId ||
      !op.ready ||
      !op.committed ||
      op.generationDone ||
      op.input ||
      op.inputAborting ||
      op.reconciling ||
      typeof proposal.callId !== "string" ||
      !proposal.callId ||
      proposal.callId.length > 256 ||
      (op.calls.has(proposal.callId) && !isReadOnlyTool(proposal.name))
    )
      return null;
    if (op.calls.size >= 1024) {
      void this.endNative(op.id, "CALL_CAPACITY");
      return null;
    }
    op.calls.add(proposal.callId);
    const authorityEpoch = op.authorityEpoch;
    const binding = this.turnBinding ? { ...this.turnBinding } : null;
    const authorized = () =>
      this.currentNative(op.id) === op &&
      op.authorityEpoch === authorityEpoch &&
      typeof op.responseId === "string" &&
      op.responseId.length > 0 &&
      typeof proposal.responseId === "string" &&
      proposal.responseId.length > 0 &&
      op.responseId === proposal.responseId &&
      op.ready &&
      op.committed &&
      !op.input &&
      !op.inputAborting &&
      !op.reconciling &&
      this.turnCurrent(binding);
    if (isReadOnlyTool(proposal.name) && this.mode === "dcs") {
      op.pendingDeliveries++;
      try {
        const value = await this.queryProposal(proposal, authorized);
        if (value && authorized()) op.entitlement = "continuation";
        return value;
      } finally {
        op.pendingDeliveries--;
        this.finishNativeResponse(op);
      }
    }
    const validated =
      this.mode !== "dcs"
        ? { reason: "TOOLS_DISABLED" }
        : validateProposal(proposal);
    if ("reason" in validated) {
      op.pendingDeliveries++;
      return new Promise<ProviderToolResult | null>((resolve) => {
        let delivered = false;
        const finish = (value: ProviderToolResult | null) => {
          if (delivered) return;
          delivered = true;
          this.pending.delete(cancel);
          op.pendingDeliveries--;
          if (value?.continueResponse && authorized())
            op.entitlement = "continuation";
          this.finishNativeResponse(op);
          resolve(value);
        };
        const cancel = () => finish(null);
        this.pending.add(cancel);
        void Promise.resolve().then(() => {
          finish(
            authorized()
              ? {
                  output: JSON.stringify({
                    success: false,
                    outcome: "rejected",
                    reason: validated.reason,
                  }),
                  continueResponse: true,
                }
              : null,
          );
        });
      });
    }
    if (this.outcomes.size >= nativeProfile.limits.outcome_capacity)
      return {
        output: JSON.stringify({
          success: false,
          outcome: "rejected",
          reason: "OUTCOME_CAPACITY",
        }),
        continueResponse: false,
      };
    const reservation = randomUUID();
    this.outcomes.set(reservation, {});
    op.pendingDeliveries++;
    let trace: string | null = null;
    let observed = false;
    const observe = (response: InternalToolResponse | null) => {
      if (observed) return;
      observed = true;
      if (!trace) {
        this.outcomes.delete(reservation);
        return;
      }
      const result = response ? toolOutcome(response) : "unknown";
      let reason: string;
      if (result === "queued") reason = "QUEUED";
      else if (result === "executed") reason = "EXECUTED";
      else
        reason = boundedReason(
          response?.blocked_reason ??
            (result === "unknown" ? "DISPATCH_FAILED" : "CORE_REJECTED"),
        );
      const record: OutcomeRecord = {
        trace_id: trace,
        operation_id: op.id,
        intent_id: validated.intent,
        result,
        reason,
      };
      const expires = setTimeout(
        () => this.outcomes.delete(reservation),
        60_000,
      );
      expires.unref?.();
      this.outcomes.set(reservation, { record, expires });
      try {
        this.observer.nativeOutcome?.({ ...record });
      } catch {
        /* observation remains retained */
      }
    };
    return new Promise<ProviderToolResult | null>((resolve) => {
      let delivered = false;
      const finish = (value: ProviderToolResult | null) => {
        if (delivered) return;
        delivered = true;
        this.pending.delete(cancel);
        op.pendingDeliveries--;
        if (value?.continueResponse && authorized())
          op.entitlement = "continuation";
        this.finishNativeResponse(op);
        resolve(value);
      };
      const cancel = () => finish(null);
      this.pending.add(cancel);
      void Promise.resolve().then(async () => {
        if (!authorized()) {
          this.outcomes.delete(reservation);
          finish(null);
          return;
        }
        try {
          const response = await this.core.sendToolRequest(
            validated.intent,
            validated.args,
            {
              ...(binding ? { expectedContext: binding } : {}),
              authorized,
              onSent: (id) => {
                trace = id;
              },
            },
          );
          observe(response);
          if (response.blocked_reason === "context_changed") {
            if (authorized()) this.rejectCurrentContext();
            finish(null);
            return;
          }
          if (authorized())
            finish({
              output: JSON.stringify({
                success: response.executed,
                outcome: toolOutcome(response),
                reason: response.blocked_reason,
                trace_id: response.trace_id,
              }),
              continueResponse: true,
            });
          else finish(null);
        } catch {
          observe(null);
          finish(null);
        }
      });
    });
  }
  nativeOutcomes(operationId: string): {
    status: "retained" | "not_retained";
    records: OutcomeRecord[];
  } {
    const records = [...this.outcomes.values()].flatMap((entry) =>
      entry.record?.operation_id === operationId ? [{ ...entry.record }] : [],
    );
    return { status: records.length ? "retained" : "not_retained", records };
  }

  async replace(
    provider: ConversationProvider,
    config: ProviderSessionConfig = {
      instructions:
        this.mode !== "dcs"
          ? GENERAL_CONVERSATION_INSTRUCTIONS
          : CONVERSATION_INSTRUCTIONS,
      tools: this.conversationTools(),
    },
  ): Promise<void> {
    if (
      this.nativeStart ||
      this.nativeOperation ||
      this.nativeQuarantined ||
      this.nativeRetiring
    )
      throw new Error("SOURCE_CONFLICT");
    this.legacyReplacements++;
    try {
      await this.close();
      const generation = ++this.generation;
      this.provider = provider;
      if (this.integrationEnabled) provider.integrationRetirement?.enable();
      this.calls.clear();
      const active = () =>
        this.provider === provider && generation === this.generation;
      provider.onTranscript((text, final) => {
        if (
          active() &&
          (!this.integrationEnabled ||
            this.turnInterruption === this.interruption)
        )
          this.observer.transcript?.(text, "pilot", final);
      });
      provider.onResponseText((text, final) => {
        if (active() && this.turnOutputCurrent())
          this.observer.transcript?.(text, "kiki", final);
      });
      provider.onResponseDone(() => {
        if (active()) this.observer.done?.();
      });
      provider.onHealth((ready) => {
        if (!active()) return;
        if (!ready) {
          if (this.integrationInput || this.integrationOutputs.size > 0)
            this.observer.continuityLost?.();
          this.integrationInput = null;
          this.fenceIntegrationOutput();
          this.readOnlyTurn?.cancel();
          this.readOnlyTurn = null;
          this.resetPress();
          for (const cancel of this.pending) cancel();
        }
        this.observer.health?.(ready);
      });
      provider.onToolProposal(async (proposal) => {
        if (
          !active() ||
          (this.integrationEnabled &&
            this.turnInterruption !== this.interruption) ||
          !this.turnCurrent() ||
          provider.getStatus().state !== "connected"
        )
          return null;
        if (
          typeof proposal.callId !== "string" ||
          !proposal.callId ||
          proposal.callId.length > 256
        )
          return null;
        if (isReadOnlyTool(proposal.name) && this.mode === "dcs") {
          const interruption = this.interruption;
          const binding = this.turnBinding ? { ...this.turnBinding } : null;
          return this.queryProposal(
            proposal,
            () =>
              active() &&
              interruption === this.interruption &&
              this.turnCurrent(binding) &&
              provider.getStatus().state === "connected",
          );
        }
        if (this.calls.has(proposal.callId)) return null;
        // Never evict and then dispatch a repeated call. Capacity ends this session.
        if (this.calls.size >= 1024) {
          void this.close();
          // Teardown suppresses provider callbacks. Report the session-owned
          // failure directly, after input and pending deliveries are stopped.
          this.observer.health?.(
            false,
            "Conversation call-ID capacity exhausted; restart Rio",
          );
          return null;
        }
        this.calls.add(proposal.callId);
        if (this.mode !== "dcs")
          return {
            output: JSON.stringify({
              success: false,
              outcome: "rejected",
              reason: "TOOLS_DISABLED",
            }),
            continueResponse: true,
          };
        if (this.pending.size >= 32)
          return {
            output: JSON.stringify({
              success: false,
              outcome: "rejected",
              reason: "BUSY",
            }),
            continueResponse: true,
          };
        const interruption = this.interruption;
        const binding = this.turnBinding ? { ...this.turnBinding } : null;
        return new Promise<ProviderToolResult | null>((resolve) => {
          let settled = false;
          const finish = (output: string | null) => {
            if (settled) return;
            settled = true;
            clearTimeout(timer);
            this.pending.delete(cancel);
            resolve(
              output !== null && active() && this.turnCurrent(binding)
                ? {
                    output,
                    continueResponse: interruption === this.interruption,
                  }
                : null,
            );
          };
          const cancel = () => finish(null);
          const timer = setTimeout(
            () =>
              finish(
                JSON.stringify({
                  success: false,
                  outcome: "unknown",
                  reason: "TIMEOUT",
                }),
              ),
            this.timeoutMs,
          );
          this.pending.add(cancel);
          const authority =
            this.lifecycleEnabled || binding
              ? {
                  ...(binding ? { expectedContext: binding } : {}),
                  authorized: () =>
                    active() &&
                    interruption === this.interruption &&
                    this.turnCurrent(binding),
                  onSent: () => {},
                }
              : undefined;
          void dispatchProposal(this.core, proposal, authority, () => {
            if (
              active() &&
              interruption === this.interruption &&
              this.turnCurrent(binding)
            )
              this.rejectCurrentContext();
          }).then(finish, () =>
            finish(
              JSON.stringify({
                success: false,
                outcome: "unknown",
                reason: "DISPATCH_FAILED",
              }),
            ),
          );
        });
      });
      try {
        provider.configure(config);
        await provider.connect();
        if (active()) provider.updateContext(this.context);
      } catch (error) {
        if (
          active() &&
          (provider.capabilities.reconnect === "manual" ||
            provider.getStatus().fatal)
        )
          await this.close();
        throw error;
      }
    } finally {
      this.legacyReplacements--;
    }
  }

  updateContext(context: ProviderContext): void {
    this.context = context;
    this.provider?.updateContext(context);
  }
  updateState(state: string): void {
    // Telemetry updates the next turn's context without mutating an active
    // provider response or sending configuration traffic while idle.
    this.context = { ...this.context, state };
  }
  submitText(text: string): void {
    if (this.pressed) this.cancelInput();
    if (
      !this.provider?.capabilities.text ||
      this.provider.getStatus().state !== "connected"
    )
      throw new Error("Provider not ready for text");
    if (!text || text.length > 16_384) throw new Error("Invalid text turn");
    this.interrupt();
    if (this.provider.getStatus().state !== "connected")
      throw new Error("Provider is recovering abandoned input");
    this.provider.updateContext(this.captureContext());
    this.provider.submitTurn(text);
  }
  isResponding(): boolean {
    return this.provider?.getIsResponding() ?? false;
  }
  isPressed(): boolean {
    return this.pressed;
  }

  enableIntegrationRetirement(): void {
    this.integrationEnabled = true;
  }

  setIntegrationConnection(connectionId: string | null): void {
    const previous = this.integrationConnection;
    if (previous === connectionId) return;
    this.integrationConnection = connectionId;
    if (previous !== null) this.recoverIntegration();
  }

  integrationOutputStarted(connectionId: string, token: string): void {
    if (!this.integrationEnabled || this.integrationConnection !== connectionId)
      return;
    if (this.integrationInput) {
      this.recoverIntegration();
      return;
    }
    this.integrationDrained = null;
    this.integrationCurrentToken = token;
    this.integrationOutputs.set(token, {
      connectionId,
      token,
      submittedSamples: 0,
      fenced: false,
      reconciled: false,
    });
  }

  integrationOutputSubmitted(token: string, samples: number): void {
    const output = this.integrationOutputs.get(token);
    if (output?.token === token) output.submittedSamples += samples;
  }

  onOwnedAudioEvent(event: OwnedAudioEvent): void {
    if (
      !this.integrationEnabled ||
      this.integrationConnection !== event.connectionId
    )
      return;
    if (event.type === "lost") {
      this.setIntegrationConnection(null);
      return;
    }
    if (event.type !== "terminal") return;
    const output = this.integrationOutputs.get(event.token);
    if (!output) return;
    this.integrationOutputs.delete(event.token);
    output.terminalSamples =
      event.playedSamples !== undefined &&
      Number.isSafeInteger(event.playedSamples) &&
      event.playedSamples >= 0 &&
      event.playedSamples <= output.submittedSamples
        ? event.playedSamples
        : null;
    output.resolveEvidence?.(output.terminalSamples);
    output.resolveEvidence = undefined;
    if (
      event.outcome === "drained" &&
      output.submittedSamples > 0 &&
      this.integrationCurrentToken === event.token
    )
      this.integrationDrained = output;
    if (
      event.outcome === "aborted" &&
      !(output.fenced && event.reason === "interrupted")
    )
      this.recoverIntegration();
  }

  private fenceIntegrationOutput(): void {
    if (
      [...this.integrationOutputs.values()].some(
        (output) => output.connectionId === this.integrationConnection,
      )
    )
      this.observer.interruption?.(randomUUID());
    for (const output of this.integrationOutputs.values())
      output.resolveEvidence?.(null);
    this.integrationOutputs.clear();
    this.integrationDrained = null;
    this.integrationCurrentToken = null;
  }

  private recoverIntegration(): void {
    const provider = this.provider;
    this.integrationInput = null;
    this.fenceIntegrationOutput();
    this.resetPress();
    this.pressInterruptionKey = null;
    this.turnInterruption = null;
    this.readOnlyTurn?.cancel();
    this.readOnlyTurn = null;
    for (const cancel of this.pending) cancel();
    if (provider) {
      this.observer.continuityLost?.();
      if (provider.getStatus().state === "connected") provider.abortInput();
    }
  }

  private pressIntegration(context: ProviderContext, key: string): boolean {
    const provider = this.provider;
    const connectionId = this.integrationConnection;
    if (
      !provider?.integrationRetirement ||
      !connectionId ||
      this.integrationInput
    )
      return false;
    const interruptionKey = JSON.stringify([connectionId, key]);
    if (!this.markInterruption(interruptionKey)) return false;
    const candidates = [...this.integrationOutputs.values()].filter(
      (output) => !output.reconciled,
    );
    const output =
      candidates.length === 1
        ? candidates[0]
        : candidates.length === 0 && !this.integrationDrained?.reconciled
          ? this.integrationDrained
          : null;
    const requiresRetirement =
      candidates.length > 0 || output !== null || provider.getIsResponding();
    let knownEvidence = output?.terminalSamples != null;
    const evidence = output
      ? new Promise<number | null>((resolve) => {
          if (output.terminalSamples !== undefined)
            resolve(output.terminalSamples);
          else output.resolveEvidence = resolve;
        }).then((samples) => {
          knownEvidence = samples !== null;
          return samples;
        })
      : null;
    const input: IntegrationInput = {
      connectionId,
      provider,
      chunks: requiresRetirement ? [] : null,
      bytes: 0,
      released: false,
      ready: !requiresRetirement,
      retirementToken: requiresRetirement ? (output?.token ?? null) : null,
    };
    this.integrationInput = input;
    this.pressInterruptionKey = interruptionKey;
    this.pressed = true;
    this.context = {
      ...context,
      channel: context.channel ? { ...context.channel } : null,
    };
    this.pressTimer = setTimeout(() => this.cancelInput(), 20_000);
    ++this.interruption;
    for (const cancel of this.pending) cancel();
    for (const owned of this.integrationOutputs.values()) owned.fenced = true;
    this.observer.interruption?.(interruptionKey);
    if (this.integrationInput !== input) return false;
    if (requiresRetirement) {
      try {
        void provider.integrationRetirement
          .retire(output?.token ?? null, evidence)
          .then(
            (confirmed) => {
              if (this.integrationInput !== input) return;
              output?.resolveEvidence?.(null);
              if (output) output.resolveEvidence = undefined;
              if (!confirmed || !knownEvidence) {
                this.recoverIntegration();
                return;
              }
              if (output) output.reconciled = true;
              input.ready = true;
              if (this.submitIntegration(input))
                this.observer.integrationSubmitted?.();
            },
            () => {
              if (this.integrationInput === input) this.recoverIntegration();
            },
          );
      } catch {
        if (this.integrationInput === input) this.recoverIntegration();
      }
    }
    return true;
  }

  private submitIntegration(input: IntegrationInput): boolean {
    if (!input.ready || !input.released) return false;
    this.integrationInput = null;
    if (
      !input.bytes ||
      this.integrationConnection !== input.connectionId ||
      this.provider !== input.provider ||
      input.provider.getStatus().state !== "connected"
    )
      return false;
    try {
      const verifyRetirement = () => {
        if (
          this.integrationConnection !== input.connectionId ||
          this.provider !== input.provider ||
          input.provider.getStatus().state !== "connected" ||
          (input.chunks &&
            (!input.retirementToken ||
              !input.provider.integrationRetirement?.isCurrent(
                input.retirementToken,
              )))
        )
          throw new Error("Retirement evidence is no longer current");
      };
      verifyRetirement();
      input.provider.updateContext(this.captureContext());
      for (const pcm of input.chunks ?? []) {
        verifyRetirement();
        input.provider.pcm?.append(pcm.toString("base64"));
      }
      verifyRetirement();
      input.provider.submitTurn();
      return true;
    } catch {
      this.recoverIntegration();
      return false;
    }
  }
  cancelInput(): void {
    if (this.integrationEnabled) {
      if (
        this.integrationInput &&
        (this.integrationInput.chunks !== null ||
          !this.integrationInput.ready ||
          this.integrationInput.bytes > 0)
      ) {
        this.recoverIntegration();
        return;
      }
      this.integrationInput = null;
      this.resetPress();
      this.pressInterruptionKey = null;
      return;
    }
    const abandon =
      this.pressed &&
      (this.hasAudio || this.provider?.capabilities.media === "native");
    this.resetPress();
    this.interrupt(this.pressInterruptionKey ?? undefined);
    this.pressInterruptionKey = null;
    if (abandon) this.provider?.abortInput();
  }
  press(
    context: ProviderContext,
    interruptionKey: string = randomUUID(),
  ): boolean {
    if (this.pressed || this.provider?.getStatus().state !== "connected")
      return false;
    if (this.integrationEnabled)
      return this.pressIntegration(context, interruptionKey);
    if (!this.interrupt(interruptionKey)) return false;
    if (this.provider?.getStatus().state !== "connected") return false;
    this.pressInterruptionKey = interruptionKey;
    this.pressed = true;
    this.hasAudio = false;
    this.context = { ...context };
    this.pressTimer = setTimeout(() => {
      this.cancelInput();
    }, 20_000);
    return true;
  }
  appendAudio(audio: Buffer): void {
    if (!this.pressed || !this.provider?.pcm || audio.length === 0) return;
    const input = this.integrationInput;
    if (input) {
      if (
        input.chunks &&
        input.bytes + audio.length > MAX_INTEGRATION_PCM_BYTES
      ) {
        this.cancelInput();
        return;
      }
      input.bytes += audio.length;
      if (input.chunks) input.chunks.push(Buffer.from(audio));
      else this.provider.pcm.append(audio.toString("base64"));
      return;
    }
    this.hasAudio = true;
    this.provider.pcm.append(audio.toString("base64"));
  }
  release(): boolean {
    if (!this.pressed) return false;
    const input = this.integrationInput;
    if (input) {
      if (input.chunks !== null && input.bytes === 0) {
        this.recoverIntegration();
        return false;
      }
      input.released = true;
      this.resetPress(input.bytes > 0);
      this.pressInterruptionKey = null;
      return this.submitIntegration(input);
    }
    const submit =
      this.hasAudio || this.provider?.capabilities.media === "native";
    this.resetPress(submit);
    this.pressInterruptionKey = null;
    if (submit && this.provider) {
      this.provider.updateContext(this.captureContext());
      this.provider.submitTurn();
    }
    return submit;
  }
  private markInterruption(key: string): boolean {
    if (this.interruptionKeys.has(key)) return false;
    this.readOnlyTurn?.cancel();
    this.readOnlyTurn = null;
    this.turnInterruption = null;
    this.interruptionKeys.add(key);
    return true;
  }

  interrupt(key: string = randomUUID()): boolean {
    if (!this.markInterruption(key)) return false;
    this.observer.interruption?.(key);
    if (this.nativeOperation) {
      this.abortNativeInput(this.nativeOperation, "INTERRUPTED");
      if (this.nativeOperation)
        void this.retireNativeResponse(this.nativeOperation, "INTERRUPTED");
      return true;
    }
    ++this.interruption;
    if (
      this.provider &&
      this.provider.capabilities.interruption !== "unsupported"
    )
      this.provider.interrupt();
    return true;
  }
  private resetPress(submitted = false): void {
    const wasPressed = this.pressed;
    if (this.pressTimer) clearTimeout(this.pressTimer);
    this.pressTimer = null;
    this.pressed = false;
    this.hasAudio = false;
    if (wasPressed) this.observer.inputEnded?.(submitted);
  }
  async close(): Promise<void> {
    this.integrationInput = null;
    this.fenceIntegrationOutput();
    this.readOnlyTurn?.cancel();
    this.readOnlyTurn = null;
    if (this.nativeOperation || this.nativeStart) await this.endNative(null);
    ++this.generation;
    this.turnInterruption = null;
    this.resetPress();
    for (const cancel of this.pending) cancel();
    this.pending.clear();
    const old = this.provider;
    this.provider = null;
    if (old) await old.disconnect();
  }
}
