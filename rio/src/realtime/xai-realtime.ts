import { randomUUID } from "node:crypto";
import WebSocket from "ws";
import {
  type PlaybackCheckpoint,
  type PlaybackSegment,
  playbackEndMs,
} from "../conversation/playback-retirement";
import type {
  ProviderSessionConfig,
  ProviderToolResult,
} from "../conversation/provider";
import { isReadOnlyTool } from "../conversation/read-only-tools";
import { CONVERSATION_TOOLS } from "../conversation/tools";
import { createLogger } from "../logging";
import type { PttChannelContext } from "../transport/audio-ws";
import { buildChannelSystemPrompt } from "../transport/audio-ws";
import { ReconnectBackoff } from "../transport/reconnect-backoff";
import { classifyConnectionFailure } from "./connection-error";
import { ResponseWatchdog } from "./response-watchdog";
import {
  resolveXaiModel,
  type SessionMismatch,
  sessionMismatches,
} from "./xai-session";

const log = createLogger("rio:xai-realtime");
let nextRequestToken = 0;
const INTEGRATION_RETIREMENT_MS = 3_000;

export interface XaiRealtimeConfig {
  apiKey: string;
  model?: string;
  voice?: string;
  reasoningEffort?: "high" | "none";
}

export type XaiClientState = "idle" | "connecting" | "connected" | "error";

export interface XaiSessionConfig {
  reasoning: { effort: "high" | "none" };
  instructions: string;
  voice: string;
  audio: {
    input: {
      format: {
        type: string;
        rate: number;
      };
    };
    output: {
      format: {
        type: string;
        rate: number;
      };
    };
  };
  turn_detection: {
    type: string | null;
  } | null;
  tools: XaiTool[];
}

export interface XaiTool {
  type: "function";
  name: string;
  description: string;
  parameters: {
    type: "object";
    properties: Record<string, unknown>;
    required?: string[];
  };
}

export type TranscriptCallback = (text: string, isFinal: boolean) => void;
export type FunctionCallCallback = (
  name: string,
  args: Record<string, unknown>,
  callId: string,
) => Promise<string | ProviderToolResult | null>;
export type AudioCallback = (audioBase64: string, token: string) => void;
export type AudioDoneCallback = (token: string) => void;
export type ResponseTextCallback = (text: string, isFinal: boolean) => void;
type ResponseDoneEvent = {
  response?: {
    status?: string;
  };
};

const DEFAULT_SESSION_CONFIG: Omit<XaiSessionConfig, "tools"> = {
  reasoning: { effort: "high" },
  instructions: `You are a naval aviation voice assistant for F-14 Tomcat pilots in DCS World.
You help with radio communications, checklists, and cockpit procedures.
Keep responses brief and use proper aviation phraseology.
When the pilot wants to make a radio call, extract the intent and call the appropriate function.
Use execute_checklist only when the pilot names a checklist and explicitly asks to start, advance, or abort it.
Ask for clarification when the checklist identity or action is unclear; never advance a checklist autonomously.
For ground crew requests like 'Chief, ground power on', use execute_comm with intent COMMS.GROUND_POWER_ON.
For system commands like resetting seat position, use the system function.`,
  voice: "Sal",
  audio: {
    input: {
      format: {
        type: "audio/pcm",
        rate: 24000,
      },
    },
    output: {
      format: {
        type: "audio/pcm",
        rate: 24000,
      },
    },
  },
  turn_detection: {
    type: null,
  },
};

type IntegrationResponse = {
  token: string;
  id: string | null;
  status: string | null;
  segment: PlaybackSegment | null;
  ambiguousAudio: boolean;
  currentAssistantItem: string | null;
};

type IntegrationRetirement = {
  response: IntegrationResponse;
  checkpoint: PlaybackCheckpoint | null;
  evidenceReady: boolean;
  endMs: number | null;
  timer: ReturnType<typeof setTimeout>;
  resolve: (confirmed: boolean) => void;
};

export class XaiRealtimeClient {
  private integrationEnabled = false;
  private integrationResponse: IntegrationResponse | null = null;
  private integrationRetirement: IntegrationRetirement | null = null;
  private confirmedIntegrationRetirement: {
    response: IntegrationResponse;
    checkpoint: PlaybackCheckpoint;
  } | null = null;
  private inputItemId: string | null = null;
  private waitingInputCommit = false;
  private readonly inputItemIds = new Set<string>();
  private ws: WebSocket | null = null;
  private sessionConfig: ProviderSessionConfig | null = null;
  configure(config: ProviderSessionConfig): void {
    this.sessionConfig = config;
  }
  private generation = 0;
  private readonly queryItems = new Set<string>();
  private nextReadOnlyTools: ProviderSessionConfig["tools"] | undefined;
  private interruption = 0;
  private activeResponseId: string | null = null;
  private requestToken: string | null = null;
  private requestSettled = false;
  private requestCallback: ((token: string) => void) | null = null;
  private generationDoneCallback:
    | ((
        token: string,
        outcome: "completed" | "interrupted" | "incomplete",
      ) => void)
    | null = null;
  private cancelling = false;
  private pendingText: string | null = null;
  private nextInstructions: string | null = null;
  private pendingTextInstructions: string | null = null;
  private pendingCommitInstructions: string | null = null;
  private pendingContinuation = false;
  private toolsPending = 0;
  private retiredResponses = new Set<string>();
  private readonly calls = new Set<string>();
  private config: XaiRealtimeConfig;
  private state: XaiClientState = "idle";
  private lastError: string | null = null;
  private isResponding = false;
  private pendingCommit = false;
  private readonly responseWatchdog = new ResponseWatchdog(
    (record) => {
      if (String(record.reason).endsWith("_timeout"))
        log.warn(record, "Voice response diagnostics");
      else log.info(record, "Voice response diagnostics");
    },
    () => this.recycleConnection(),
  );
  private acceptSession: ((session: unknown) => void) | null = null;
  private cancelConnect: ((error: Error) => void) | null = null;

  private transcriptCallback: TranscriptCallback | null = null;
  private functionCallCallback: FunctionCallCallback | null = null;
  private audioCallback: AudioCallback | null = null;
  private audioDoneCallback: AudioDoneCallback | null = null;
  private responseTextCallback: ResponseTextCallback | null = null;
  private responseDoneCallback: (() => void) | null = null;

  private readonly backoff = new ReconnectBackoff({
    logger: log,
    // 10s stability gate (#87): flapping reconnects within the window preserve
    // their escalated delay. A fresh connection must survive 10s without a
    // drop before markStable() resets currentDelay to baseMs. See
    // ReconnectBackoff.markStable for semantics.
    stabilityMs: 10_000,
  });
  private connectionCallback: ((connected: boolean) => void) | null = null;
  private lastErrorFatal = false;
  /**
   * Wall-clock ms when the current xAI WebSocket reached the `open` event.
   * Consumed by close/error/fatal log lines as `connectedDurationMs` for
   * post-deploy tuning of the #87 stability window. `null` when no
   * connection has reached `open` in the current cycle, so pre-handshake
   * failures do not synthesize a bogus duration.
   */
  private connectedAtMs: number | null = null;

  constructor(config: XaiRealtimeConfig) {
    this.config = config;
  }

  getStatus(): {
    state: XaiClientState;
    error: string | null;
    fatal: boolean;
  } {
    return {
      state: this.state,
      error: this.lastError,
      fatal: this.lastErrorFatal,
    };
  }

  getIsResponding(): boolean {
    return (
      this.state === "connected" &&
      (this.isResponding || this.toolsPending > 0 || this.pendingContinuation)
    );
  }

  async connect(): Promise<void> {
    this.cancelConnect?.(new Error("Connection attempt replaced"));
    const generation = ++this.generation;
    this.clearIntegrationResponse();
    this.inputItemIds.clear();
    this.calls.clear();
    this.queryItems.clear();
    this.retiredResponses.clear();
    this.activeResponseId = null;
    this.cancelling = false;
    this.pendingText = null;
    this.pendingTextInstructions = null;
    this.pendingCommitInstructions = null;
    this.pendingContinuation = false;
    this.toolsPending = 0;
    const model = resolveXaiModel(this.config.model);
    const expected = this.buildSessionConfig();
    const url = new URL("wss://api.x.ai/v1/realtime");
    url.searchParams.set("model", model);

    // Use backoff.resume() (not stop) so a caller-driven connect() mid-cycle
    // does NOT collapse the escalation ladder: stop() would reset delay to
    // base, which the regression invariant at xai-realtime.test.ts asserts
    // must not happen. resume() cancels any pending reconnect timer without
    // touching the stored delay. Reset of the delay only happens in (a)
    // scheduleReconnectRetry's success path via backoff.markStable(), (b)
    // disconnect() via backoff.stop(), (c) markFatal() via backoff.stop().
    this.backoff.resume();
    this.lastErrorFatal = false;
    this.lastError = null;
    // Reset the open-timestamp at the start of every connect attempt so
    // pre-handshake failures in this cycle cannot synthesize a duration
    // from a prior session's `open`.
    this.connectedAtMs = null;

    if (this.ws) {
      this.ws.removeAllListeners();
      this.ws.on("error", () => {});
      this.ws.close();
      this.ws = null;
    }

    this.state = "connecting";

    return new Promise((resolveConnection, rejectConnection) => {
      const setupAttemptId = randomUUID();
      const setupStartedAt = performance.now();
      let setupSettled = false;
      let sessionVerified = false;
      let setupTimer: ReturnType<typeof setTimeout> | null = null;
      const clearSetup = () => {
        if (setupTimer !== null) clearTimeout(setupTimer);
        setupTimer = null;
        if (this.acceptSession === accept) this.acceptSession = null;
      };
      const reject = (
        error: Error,
        category = "cancelled",
        mismatches?: SessionMismatch[],
      ) => {
        if (category === "cancelled") {
          if (error.message === "Connection attempt replaced")
            category = "replaced";
          else if (error.message === "xAI rejected session or response")
            category = "provider_error";
        }
        if (!setupSettled && generation === this.generation) {
          log.warn(
            {
              setupAttemptId,
              category,
              elapsedSetupMs: Math.max(
                0,
                Math.round(performance.now() - setupStartedAt),
              ),
              ...(mismatches ? { mismatches } : {}),
            },
            "Session setup failed",
          );
        }
        setupSettled = true;
        clearSetup();
        if (this.cancelConnect === reject) this.cancelConnect = null;
        rejectConnection(error);
      };
      const resolve = () => {
        setupSettled = true;
        sessionVerified = true;
        clearSetup();
        if (this.cancelConnect === reject) this.cancelConnect = null;
        resolveConnection();
      };
      const failSetup = (
        reason: string,
        fatal: boolean,
        category: string,
        mismatches?: SessionMismatch[],
      ) => {
        if (generation !== this.generation) return;
        reject(new Error(reason), category, mismatches);
        const socket = this.ws;
        this.ws = null;
        if (socket) {
          socket.removeAllListeners();
          socket.on("error", () => {});
          socket.terminate();
        }
        if (fatal) this.markFatal(reason);
        else {
          this.state = "idle";
          this.lastError = reason;
          this.connectionCallback?.(false);
          this.scheduleReconnectRetry();
        }
      };
      const accept = (session: unknown) => {
        if (generation !== this.generation || setupTimer === null) return;
        const mismatches = sessionMismatches(session, model, expected);
        if (mismatches.length > 0) {
          failSetup(
            "xAI session acknowledgment does not match requested configuration",
            true,
            "configuration_mismatch",
            mismatches,
          );
          return;
        }
        this.state = "connected";
        log.info(
          {
            requestedModel: model,
            model: (session as { model: string }).model,
            reasoningEffort: expected.reasoning.effort,
          },
          "Session verified",
        );
        resolve();
      };
      this.acceptSession = accept;
      this.cancelConnect = reject;
      this.ws = new WebSocket(url.toString(), {
        handshakeTimeout: 5000,
        maxPayload: 1024 * 1024,
        headers: {
          Authorization: `Bearer ${this.config.apiKey}`,
        },
      });

      // Register unexpected-response BEFORE open/error/close. Without this listener, the `ws`
      // library calls abortHandshake() and the 401/403 surfaces as a generic error message
      // ("Unexpected server response: NNN"). With it, the error event is suppressed, so we must
      // explicitly tear down the socket and settle the connect promise here.
      this.ws.on("unexpected-response", (_req, res) => {
        if (generation !== this.generation) return;
        const status = res.statusCode ?? 0;
        // Drain the body so the underlying socket can be released.
        res.resume();
        const { fatal, reason } = classifyConnectionFailure({ status });
        log.warn(
          { status, fatal, setupAttemptId },
          "WebSocket handshake rejected",
        );
        if (fatal) {
          this.markFatal(reason);
        } else {
          // Only reset to idle on transient — markFatal already set state="error"
          // on the fatal path and that must survive the handshake teardown.
          this.state = "idle";
        }
        // Tear down the socket and clear the ws ref so reject() doesn't race with close/error.
        // terminate() during CONNECTING state goes through ws's abortHandshake which emits
        // an async 'error' event via process.nextTick. Without a listener, Node throws
        // uncaughtException and the process exits. Attach a no-op swallow before terminate
        // so the abort-induced error is absorbed.
        if (this.ws) {
          this.ws.removeAllListeners();
          this.ws.on("error", () => {});
          this.ws.terminate();
          this.ws = null;
        }
        // Notify pilots on transient handshake failure to match the close handler's
        // behavior. Without this, a retry that eventually succeeds fires
        // connectionCallback(true) without a preceding false.
        if (!fatal && this.connectionCallback) {
          this.connectionCallback(false);
        }
        reject(new Error(reason), "handshake_rejected");
        if (!fatal) this.scheduleReconnectRetry();
      });

      this.ws.on("open", () => {
        if (generation !== this.generation) return;
        this.lastError = null;
        this.lastErrorFatal = false;
        this.isResponding = false;
        this.pendingCommit = false;
        this.clearResponseTimer();
        this.connectedAtMs = Date.now();
        log.info(
          { setupAttemptId },
          "WebSocket open; waiting for session configuration",
        );
        setupTimer = setTimeout(
          () =>
            failSetup("xAI session configuration timed out", false, "timeout"),
          10_000,
        );
        this.sendSessionConfig(expected);
      });

      this.ws.on("error", (error) => {
        if (generation !== this.generation) return;
        // Idempotency: once fatal, trailing events must not overwrite
        // lastError, state, or re-run side effects. First fatal wins.
        if (this.lastErrorFatal) {
          reject(error, "transport_error");
          return;
        }
        this.state = "error";
        this.lastError = error.message;
        this.isResponding = false;
        this.pendingCommit = false;
        this.settleRequest("incomplete");
        this.requestToken = null;
        this.clearResponseTimer();
        if (this.responseDoneCallback) {
          this.responseDoneCallback();
        }
        // Defensive fallback: if `unexpected-response` wasn't wired for some reason, parse the
        // status from the error message. Hitting this branch is a bug signal — log loudly.
        const { fatal, reason } = classifyConnectionFailure({
          errorMessage: error.message,
        });
        if (fatal) {
          log.warn(
            { reason },
            "Fell back to error-message parsing — unexpected-response listener missing?",
          );
          // markFatal logs at error level with the classified reason — do not
          // double-log the raw Error here or operators see two error lines for
          // a single fatal failure.
          this.markFatal(reason);
        } else {
          log.error(
            {
              ...(sessionVerified ? { err: error } : { setupAttemptId }),
              ...(this.connectedAtMs !== null
                ? { connectedDurationMs: Date.now() - this.connectedAtMs }
                : {}),
            },
            "Error",
          );
        }
        reject(error, "transport_error");
      });

      this.ws.on("close", (code, reason) => {
        if (generation !== this.generation) return;
        const wasSettingUp = !sessionVerified;
        reject(new Error("Provider connection closed"), "connection_closed");
        // Idempotency: once fatal, trailing close events (e.g., from a
        // stray terminate or a racing server-side close) must not clobber
        // the fatal state="error" or re-fire callbacks. First fatal wins.
        if (this.lastErrorFatal) return;

        this.clearIntegrationResponse();
        this.state = "idle";
        this.isResponding = false;
        this.pendingCommit = false;
        this.settleRequest("incomplete");
        this.requestToken = null;
        this.clearResponseTimer();
        if (this.responseDoneCallback) {
          this.responseDoneCallback();
        }
        // Classify BEFORE firing connectionCallback and BEFORE scheduling a retry
        // so markFatal can stop the backoff and the active guard in
        // backoff.schedule prevents the retry.
        const { fatal, reason: reasonText } = classifyConnectionFailure({
          closeCode: code,
        });
        // Snapshot the open-timestamp for the close log. The timestamp is
        // reset on the next `connect()` entry, so leaving it set here is
        // harmless and lets `markFatal` below emit a comparable duration
        // on its own log line. (`markFatal` recomputes independently
        // against `connectedAtMs`, so the two durations can differ by a
        // few microseconds on the synchronous close→markFatal path —
        // negligible for observability, not worth plumbing a shared
        // value through the API.)
        const connectedDurationMs =
          this.connectedAtMs !== null
            ? Date.now() - this.connectedAtMs
            : undefined;
        log.info(
          {
            code,
            ...(wasSettingUp
              ? { setupAttemptId }
              : { reason: reason.toString() }),
            fatal,
            ...(connectedDurationMs !== undefined
              ? { connectedDurationMs }
              : {}),
          },
          "Closed",
        );
        if (fatal) {
          this.markFatal(reasonText);
          // markFatal already fired connectionCallback(false) via the latch.
        } else if (this.connectionCallback) {
          this.connectionCallback(false);
        }
        this.scheduleReconnectRetry();
      });

      this.ws.on("message", (data) => {
        if (generation !== this.generation) return;
        this.handleMessage(data.toString());
      });
    });
  }

  private markFatal(reason: string): void {
    // Idempotent: a racing second event (e.g., close after unexpected-response,
    // or a stray duplicate close) must not overwrite the original reason, spam
    // the error log, or re-mutate state. The first fatal wins.
    if (this.lastErrorFatal) return;

    this.clearIntegrationResponse();
    this.settleRequest("incomplete");
    this.requestToken = null;
    this.backoff.stop();
    this.state = "error";
    this.lastError = reason;
    this.lastErrorFatal = true;
    const connectedDurationMs =
      this.connectedAtMs !== null ? Date.now() - this.connectedAtMs : undefined;
    log.error(
      {
        reason,
        ...(connectedDurationMs !== undefined ? { connectedDurationMs } : {}),
      },
      "Fatal connection error — reconnect loop abandoned",
    );
    if (this.connectionCallback) this.connectionCallback(false);
  }

  async disconnect(): Promise<void> {
    this.cancelConnect?.(new Error("Provider connection cancelled"));
    ++this.generation;
    this.clearIntegrationResponse();
    this.calls.clear();
    this.queryItems.clear();
    this.pendingContinuation = false;
    this.pendingText = null;
    this.pendingTextInstructions = null;
    this.pendingCommitInstructions = null;
    this.toolsPending = 0;
    this.cancelling = false;
    this.backoff.stop();
    this.settleRequest("incomplete");
    this.requestToken = null;
    this.clearResponseTimer();
    this.isResponding = false;
    this.pendingCommit = false;
    if (this.responseDoneCallback) {
      this.responseDoneCallback();
    }
    if (this.ws) {
      this.ws.removeAllListeners();
      this.ws.on("error", () => {});
      this.ws.close();
      this.ws = null;
    }
    this.state = "idle";
    this.lastError = null;
    this.lastErrorFatal = false;
  }

  onConnectionChanged(cb: (connected: boolean) => void): void {
    this.connectionCallback = cb;
  }

  /**
   * Single source of truth for scheduling a reconnect retry. Called from the
   * close handler and the unexpected-response transient path. Delegates to
   * ReconnectBackoff for timer arming, dedup, escalation, and jitter; owns
   * only the site-specific concerns (connect() invocation, connectionCallback
   * fire on success, re-scheduling on failure).
   */
  private scheduleReconnectRetry(): void {
    this.backoff.schedule(() => {
      // On failure, ws emits error (→ reject) and typically close
      // (→ scheduleReconnectRetry). The catch() below also re-arms so that
      // a rejection without a following close (e.g., unexpected-response
      // teardown) still keeps the retry loop alive. The backoff's pending-
      // timer dedup guard makes the double-arm safe.
      this.connect()
        .then(() => {
          this.backoff.markStable();
          if (this.connectionCallback) this.connectionCallback(true);
        })
        .catch(() => {
          this.scheduleReconnectRetry();
        });
    });
  }

  private buildSessionConfig(): XaiSessionConfig {
    const voice = (this.config.voice || DEFAULT_SESSION_CONFIG.voice).trim();

    return {
      ...DEFAULT_SESSION_CONFIG,
      reasoning: {
        effort:
          this.config.reasoningEffort ??
          DEFAULT_SESSION_CONFIG.reasoning.effort,
      },
      voice,
      instructions:
        this.sessionConfig?.instructions ?? DEFAULT_SESSION_CONFIG.instructions,
      tools: [...(this.sessionConfig?.tools ?? CONVERSATION_TOOLS)],
    };
  }

  private sendSessionConfig(session = this.buildSessionConfig()): void {
    this.send({ type: "session.update", session });
  }

  private send(event: unknown): void {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(event));
    } else {
      const eventType = (event as Record<string, unknown>)?.type ?? "unknown";
      log.info(
        {
          eventType,
          wsState: this.ws ? `readyState=${this.ws.readyState}` : "null",
        },
        "Send dropped",
      );
    }
  }

  private handleMessage(data: string): void {
    try {
      const event = JSON.parse(data) as Record<string, unknown>;
      const eventType = event.type as string;
      const nested = event.response;
      const rawResponseId =
        event.response_id ??
        (nested && typeof nested === "object"
          ? (nested as Record<string, unknown>).id
          : undefined);
      const responseId =
        typeof rawResponseId === "string" &&
        rawResponseId.length > 0 &&
        rawResponseId.length <= 256
          ? rawResponseId
          : undefined;
      if (eventType === "response.output_item.added") {
        if (
          this.state === "connected" &&
          responseId &&
          responseId === this.integrationResponse?.id
        )
          this.observeIntegrationItem(event.item);
        return;
      }
      if (eventType === "response.created") {
        if (
          !this.requestToken ||
          !responseId ||
          this.retiredResponses.has(responseId)
        )
          return;
        if (this.responseWatchdog.bind(responseId)) {
          this.activeResponseId = responseId ?? null;
          if (this.integrationResponse)
            this.integrationResponse.id = responseId;
        }
        return;
      }
      if (
        this.integrationEnabled &&
        eventType.startsWith("response.") &&
        !responseId
      )
        return;
      if (
        eventType.startsWith("response.") &&
        ((this.cancelling && eventType !== "response.done") ||
          (responseId && this.retiredResponses.has(responseId)))
      )
        return;

      if (
        responseId &&
        this.activeResponseId &&
        responseId !== this.activeResponseId
      )
        return;
      if (
        eventType.startsWith("response.") &&
        this.responseWatchdog.hasRequest
      ) {
        if (responseId && !this.responseWatchdog.accepts(responseId)) return;
        if (
          eventType === "response.done" &&
          !this.responseWatchdog.accepts(responseId)
        )
          return;
      }

      if (
        eventType.startsWith("response.") &&
        (!this.requestToken || !this.responseWatchdog.accepts(responseId))
      )
        return;

      if (eventType.startsWith("response.") && this.state !== "connected")
        return;
      switch (eventType) {
        case "session.created":
          log.info("Session created");
          break;

        case "session.updated":
          this.acceptSession?.(event.session);
          log.debug("Session configured");
          break;

        case "input_audio_buffer.committed":
          if (
            this.integrationEnabled &&
            this.waitingInputCommit &&
            !this.cancelling &&
            !this.integrationRetirement &&
            typeof event.item_id === "string" &&
            event.item_id.length > 0 &&
            event.item_id.length <= 256 &&
            !this.inputItemIds.has(event.item_id)
          ) {
            this.waitingInputCommit = false;
            this.inputItemId = event.item_id;
            this.inputItemIds.add(event.item_id);
          }
          break;

        case "conversation.item.input_audio_transcription.completed":
          if (
            this.integrationEnabled &&
            (!this.inputItemId || event.item_id !== this.inputItemId)
          )
            break;
          if (this.transcriptCallback) {
            this.transcriptCallback((event.transcript as string) ?? "", true);
          }
          break;

        case "conversation.item.input_audio_transcription.delta":
          if (
            this.integrationEnabled &&
            (!this.inputItemId || event.item_id !== this.inputItemId)
          )
            break;
          if (this.transcriptCallback) {
            this.transcriptCallback(event.delta as string, false);
          }
          break;

        case "response.function_call_arguments.done":
          if (
            typeof event.call_id === "string" &&
            event.call_id.length > 0 &&
            event.call_id.length <= 256 &&
            this.functionCallCallback !== null &&
            !this.calls.has(event.call_id) &&
            typeof event.name === "string" &&
            typeof event.arguments === "string"
          ) {
            try {
              const args: unknown = JSON.parse(event.arguments);
              if (args && typeof args === "object" && !Array.isArray(args))
                this.responseWatchdog.progress(responseId);
            } catch {
              /* Malformed arguments are handled by the normal dispatch path. */
            }
          }
          this.handleFunctionCall(event);
          break;

        case "response.audio.delta":
        case "response.output_audio.delta": {
          const audio = event.delta;
          if (
            typeof audio === "string" &&
            audio.length > 0 &&
            audio.length % 4 === 0 &&
            /^[A-Za-z0-9+/]*={0,2}$/.test(audio)
          ) {
            const bytes = Buffer.from(audio, "base64").length;
            if (bytes > 0 && bytes % 2 === 0) {
              this.responseWatchdog.progress(responseId, bytes);
              this.observeIntegrationAudio(event, bytes / 2);
            }
          }
          if (this.audioCallback) {
            if (
              typeof audio === "string" &&
              audio.length > 0 &&
              audio.length % 4 === 0 &&
              /^[A-Za-z0-9+/]*={0,2}$/.test(audio) &&
              Buffer.from(audio, "base64").length % 2 === 0 &&
              this.requestToken
            )
              this.audioCallback(audio, this.requestToken);
          }
          break;
        }

        case "response.audio.done":
        case "response.output_audio.done":
          log.info("Audio response complete");
          if (this.audioDoneCallback) {
            if (this.requestToken) this.audioDoneCallback(this.requestToken);
          }
          break;

        case "response.output_audio_transcript.delta":
          if (typeof event.delta === "string" && event.delta.trim().length > 0)
            this.responseWatchdog.progress(responseId);
          if (this.responseTextCallback) {
            this.responseTextCallback(event.delta as string, false);
          }
          break;

        case "response.output_audio_transcript.done":
          if (this.responseTextCallback) {
            this.responseTextCallback((event.text as string) ?? "", true);
          }
          break;

        case "conversation.item.added":
          this.observeIntegrationItem(event.item);
          log.debug({ item: event.item }, "Conversation item added");
          break;

        case "response.done": {
          this.responseWatchdog.finish("response_done");
          const wasCancelling = this.cancelling;
          this.cancelling = false;
          const responseDone = event as ResponseDoneEvent;
          if (this.integrationResponse)
            this.integrationResponse.status =
              responseDone.response?.status ?? "unknown";
          log.info(
            { status: responseDone.response?.status ?? "unknown" },
            "response.done",
          );
          const retiredId = this.activeResponseId ?? responseId;
          if (retiredId) this.retiredResponses.add(retiredId);
          this.activeResponseId = null;
          this.settleRequest(
            wasCancelling
              ? "interrupted"
              : responseDone.response?.status === "completed"
                ? "completed"
                : "incomplete",
          );
          this.requestToken = null;
          if (this.retiredResponses.size > 128) {
            this.recycleConnection();
            return;
          }
          this.isResponding = false;
          if (this.integrationRetirement) {
            this.completeIntegrationGeneration();
            break;
          }
          if (this.pendingText !== null) {
            const text = this.pendingText;
            this.pendingText = null;
            this.sendText(text, this.pendingTextInstructions);
            this.pendingTextInstructions = null;
          } else if (this.pendingCommit) {
            this.pendingCommit = false;
            this.commitAndRespond(this.pendingCommitInstructions);
            this.pendingCommitInstructions = null;
          } else this.flushContinuation();
          // Publish completion after the next queued response has acquired state,
          // so consumers can distinguish continued processing from terminal idle.
          this.responseDoneCallback?.();
          break;
        }

        case "conversation.item.truncated": {
          const retirement = this.integrationRetirement;
          if (
            retirement?.checkpoint &&
            retirement.endMs !== null &&
            event.item_id === retirement.checkpoint.itemId &&
            event.content_index === retirement.checkpoint.contentIndex &&
            event.audio_end_ms === retirement.endMs
          )
            this.finishIntegrationRetirement(true);
          break;
        }

        case "error":
          log.error(
            this.cancelConnect
              ? { category: "provider_error" }
              : { err: event.error },
            "Error event",
          );
          // A protocol error need not identify the failed response. Recover on
          // a new generation rather than admitting stale response/input state.
          this.cancelConnect?.(new Error("xAI rejected session or response"));
          this.recycleConnection();
          break;

        default:
          break;
      }
    } catch (error) {
      log.error(
        this.cancelConnect ? { category: "malformed_message" } : { err: error },
        "Failed to parse message",
      );
    }
  }

  private async handleFunctionCall(
    event: Record<string, unknown>,
  ): Promise<void> {
    if (!this.functionCallCallback) return;

    const name = event.name as string;
    const callId = event.call_id as string;
    const argsStr = event.arguments as string;
    if (
      typeof callId !== "string" ||
      !callId ||
      callId.length > 256 ||
      this.calls.has(callId)
    )
      return;
    if (this.calls.size >= 1024) {
      // Preserve the fatal status for the health observer and stop admitting
      // work until explicit replacement. disconnect() clears that evidence.
      ++this.generation;
      this.markFatal("Provider call-ID capacity exhausted; restart Rio");
      this.forceResetResponseState();
      const socket = this.ws;
      this.ws = null;
      if (socket) {
        socket.removeAllListeners();
        socket.on("error", () => {});
        socket.terminate();
      }
      return;
    }
    this.calls.add(callId);
    const generation = this.generation;
    ++this.toolsPending;
    const interruption = this.interruption;

    try {
      const transient = isReadOnlyTool(name);
      if (transient) {
        if (
          typeof event.item_id !== "string" ||
          !event.item_id ||
          event.item_id.length > 128
        ) {
          this.recycleConnection();
          return;
        }
        this.queryItems.add(event.item_id);
      }
      let args: Record<string, unknown>;
      try {
        args = JSON.parse(argsStr) as Record<string, unknown>;
      } catch {
        args = { malformed_arguments: true };
      }
      log.info({ name, args }, "Function call");

      const result = await this.functionCallCallback(name, args, callId);

      if (
        generation !== this.generation ||
        (this.integrationEnabled && interruption !== this.interruption) ||
        result === null ||
        this.state !== "connected"
      )
        return;
      const resultId = transient ? `query_${randomUUID()}` : undefined;
      if (resultId) this.queryItems.add(resultId);
      this.send({
        type: "conversation.item.create",
        item: {
          type: "function_call_output",
          ...(resultId ? { id: resultId } : {}),
          call_id: callId,
          output: typeof result === "string" ? result : result.output,
        },
      });

      if (
        interruption === this.interruption &&
        (typeof result === "string" || result.continueResponse)
      ) {
        this.pendingContinuation = true;
      }
    } catch (error) {
      log.error({ err: error }, "Function call error");
    } finally {
      if (generation === this.generation) {
        --this.toolsPending;
        this.flushContinuation();
        if (!this.getIsResponding()) this.responseDoneCallback?.();
      }
    }
  }

  private flushContinuation(): void {
    if (
      !this.pendingContinuation ||
      this.toolsPending > 0 ||
      this.isResponding ||
      this.cancelling ||
      this.state !== "connected"
    )
      return;
    this.pendingContinuation = false;
    this.isResponding = true;
    this.startResponseTimer();
    this.send({ type: "response.create" });
  }

  interrupt(): void {
    // A queued commit is still unsubmitted provider-side input. Superseding it
    // must discard the connection, since xAI cannot clear its input buffer.
    if (this.pendingCommit) {
      this.abortInput();
      return;
    }
    ++this.interruption;
    this.settleRequest("interrupted");
    this.pendingCommit = false;
    this.pendingText = null;
    this.pendingTextInstructions = null;
    this.pendingCommitInstructions = null;
    this.pendingContinuation = false;
    // xAI does not support wire cancellation. Suppress subsequent output locally
    // and serialize the next turn after response.done, with bounded retirement.
    if (this.isResponding) {
      this.cancelling = true;
      this.responseWatchdog.cancel();
    }
  }

  enableIntegrationRetirement(): void {
    this.integrationEnabled = true;
  }

  private observeIntegrationItem(value: unknown): void {
    const response = this.integrationResponse;
    if (
      !this.integrationEnabled ||
      !response ||
      !value ||
      typeof value !== "object" ||
      Array.isArray(value)
    )
      return;
    const item = value as Record<string, unknown>;
    if (
      item.type !== "message" ||
      item.role !== "assistant" ||
      typeof item.id !== "string" ||
      !item.id ||
      item.id.length > 256
    )
      return;
    if (
      response.currentAssistantItem !== null &&
      response.currentAssistantItem !== item.id
    ) {
      response.ambiguousAudio = true;
      response.segment = null;
      if (this.integrationRetirement?.response === response)
        this.finishIntegrationRetirement(false);
    }
    response.currentAssistantItem = item.id;
  }

  private observeIntegrationAudio(
    event: Record<string, unknown>,
    samples: number,
  ): void {
    const response = this.integrationResponse;
    if (!response || response.ambiguousAudio) return;
    const itemId = event.item_id;
    const contentIndex = event.content_index;
    if (
      typeof itemId !== "string" ||
      !itemId ||
      itemId.length > 256 ||
      typeof contentIndex !== "number" ||
      !Number.isSafeInteger(contentIndex) ||
      contentIndex < 0 ||
      (response.currentAssistantItem !== null &&
        response.currentAssistantItem !== itemId) ||
      !Number.isSafeInteger((response.segment?.samples ?? 0) + samples) ||
      (response.segment &&
        (response.segment.itemId !== itemId ||
          response.segment.contentIndex !== contentIndex))
    ) {
      response.ambiguousAudio = true;
      response.segment = null;
      return;
    }
    response.currentAssistantItem = itemId;
    response.segment = {
      itemId,
      contentIndex,
      samples: (response.segment?.samples ?? 0) + samples,
    };
  }

  retireIntegrationResponse(
    token: string | null,
    checkpoint: PlaybackCheckpoint | number | null | Promise<number | null>,
  ): Promise<boolean> {
    const response = this.integrationResponse;
    if (
      !response ||
      !response.id ||
      (token !== null && token !== response.token) ||
      this.integrationRetirement
    )
      return Promise.resolve(false);
    this.confirmedIntegrationRetirement = null;
    if (token === null) checkpoint = null;
    const evidenceAllowed = this.toolsPending === 0;
    this.inputItemId = null;
    this.waitingInputCommit = false;
    return new Promise((resolve) => {
      this.integrationRetirement = {
        response,
        checkpoint:
          typeof checkpoint === "object" &&
          checkpoint !== null &&
          !(checkpoint instanceof Promise) &&
          evidenceAllowed
            ? checkpoint
            : null,
        evidenceReady: !(checkpoint instanceof Promise),
        endMs: null,
        timer: setTimeout(
          () => this.finishIntegrationRetirement(false),
          INTEGRATION_RETIREMENT_MS,
        ),
        resolve,
      };
      const retirement = this.integrationRetirement;
      if (checkpoint instanceof Promise) {
        void checkpoint.then(
          (samples) => {
            if (this.integrationRetirement !== retirement) return;
            retirement.evidenceReady = true;
            if (
              samples !== null &&
              evidenceAllowed &&
              response.segment &&
              this.integrationResponse === response
            )
              retirement.checkpoint = {
                ...response.segment,
                playedSamples: samples,
              };
            if (response.status !== null) this.completeIntegrationGeneration();
          },
          () => {
            if (this.integrationRetirement === retirement)
              this.finishIntegrationRetirement(false);
          },
        );
      } else if (
        typeof checkpoint === "number" &&
        response.segment &&
        evidenceAllowed
      ) {
        retirement.checkpoint = {
          ...response.segment,
          playedSamples: checkpoint,
        };
      }
      this.interrupt();
      if (this.state !== "connected") {
        this.finishIntegrationRetirement(false);
      } else if (response.status !== null) {
        this.completeIntegrationGeneration();
      } else {
        this.send({ type: "response.cancel", response_id: response.id });
      }
    });
  }

  private completeIntegrationGeneration(): void {
    const retirement = this.integrationRetirement;
    if (!retirement || !retirement.evidenceReady || retirement.endMs !== null)
      return;
    const { response, checkpoint } = retirement;
    const endMs = playbackEndMs(response.segment, checkpoint);
    if (
      this.integrationResponse !== response ||
      response.ambiguousAudio ||
      !checkpoint ||
      endMs === null ||
      (response.status !== "completed" && response.status !== "cancelled")
    ) {
      this.finishIntegrationRetirement(false);
      return;
    }
    retirement.endMs = endMs;
    this.send({
      type: "conversation.item.truncate",
      item_id: checkpoint.itemId,
      content_index: checkpoint.contentIndex,
      audio_end_ms: endMs,
    });
  }

  private finishIntegrationRetirement(confirmed: boolean): void {
    const retirement = this.integrationRetirement;
    if (!retirement) return;
    this.integrationRetirement = null;
    this.confirmedIntegrationRetirement =
      confirmed && retirement.checkpoint
        ? {
            response: retirement.response,
            checkpoint: { ...retirement.checkpoint },
          }
        : null;
    clearTimeout(retirement.timer);
    retirement.resolve(confirmed);
  }

  isIntegrationRetirementCurrent(token: string): boolean {
    const proof = this.confirmedIntegrationRetirement;
    return (
      !!proof &&
      this.state === "connected" &&
      this.integrationResponse === proof.response &&
      proof.response.token === token &&
      !proof.response.ambiguousAudio &&
      proof.response.currentAssistantItem === proof.checkpoint.itemId &&
      playbackEndMs(proof.response.segment, proof.checkpoint) !== null
    );
  }

  private clearIntegrationResponse(): void {
    this.finishIntegrationRetirement(false);
    this.confirmedIntegrationRetirement = null;
    this.integrationResponse = null;
    this.inputItemId = null;
    this.waitingInputCommit = false;
  }

  sendAudio(audioBase64: string): void {
    if (this.state !== "connected") return;
    this.send({
      type: "input_audio_buffer.append",
      audio: audioBase64,
    });
  }

  commitAudio(): void {
    if (this.state !== "connected") return;
    this.send({ type: "input_audio_buffer.commit" });
  }

  private startResponseTimer(): void {
    if (!Number.isSafeInteger(nextRequestToken + 1)) {
      this.recycleConnection();
      throw new Error("Audio request token exhausted");
    }
    this.requestToken = String(++nextRequestToken);
    if (this.integrationEnabled) {
      this.confirmedIntegrationRetirement = null;
      this.integrationResponse = {
        token: this.requestToken,
        id: null,
        status: null,
        segment: null,
        ambiguousAudio: false,
        currentAssistantItem: null,
      };
    }
    this.requestSettled = false;
    this.requestCallback?.(this.requestToken);
    this.responseWatchdog.start(this.generation);
  }

  private settleRequest(
    outcome: "completed" | "interrupted" | "incomplete",
  ): void {
    if (!this.requestToken || this.requestSettled) return;
    this.requestSettled = true;
    this.generationDoneCallback?.(this.requestToken, outcome);
  }

  abortInput(): void {
    this.recycleConnection();
  }

  private recycleConnection(): void {
    this.cancelConnect?.(new Error("Provider connection reset"));
    ++this.generation;
    this.forceResetResponseState();
    const socket = this.ws;
    this.ws = null;
    if (socket) {
      socket.removeAllListeners();
      socket.on("error", () => {});
      socket.terminate();
    }
    this.state = "idle";
    this.connectionCallback?.(false);
    this.scheduleReconnectRetry();
  }

  private clearResponseTimer(): void {
    this.responseWatchdog.finish("reset");
  }

  private forceResetResponseState(): void {
    this.clearIntegrationResponse();
    this.settleRequest("incomplete");
    this.requestToken = null;
    this.activeResponseId = null;
    this.toolsPending = 0;
    this.isResponding = false;
    this.pendingCommit = false;
    this.pendingText = null;
    this.pendingTextInstructions = null;
    this.pendingCommitInstructions = null;
    this.pendingContinuation = false;
    this.cancelling = false;
    this.clearResponseTimer();
    if (this.responseDoneCallback) {
      this.responseDoneCallback();
    }
  }

  commitAndRespond(instructions = this.nextInstructions): void {
    if (this.state !== "connected") return;
    log.info(
      { isResponding: this.isResponding, pendingCommit: this.pendingCommit },
      "commitAndRespond",
    );
    if (this.isResponding) {
      this.pendingCommit = true;
      this.pendingCommitInstructions = instructions;
      log.info("Queuing commit — waiting for current response to complete");
      return;
    }

    this.installInstructions(instructions);
    this.inputItemId = null;
    this.waitingInputCommit = this.integrationEnabled;
    this.send({ type: "input_audio_buffer.commit" });
    this.isResponding = true;
    this.startResponseTimer();
    this.send({ type: "response.create" });
  }

  updateChannelContext(
    channelContext: PttChannelContext | null,
    dcsContext?: string,
    readOnlyTools?: ProviderSessionConfig["tools"],
  ): void {
    if (this.state !== "connected") return;
    const channelPrompt = channelContext
      ? buildChannelSystemPrompt(channelContext)
      : "";

    let instructions =
      this.sessionConfig?.instructions ?? DEFAULT_SESSION_CONFIG.instructions;
    if (channelPrompt) instructions += `\n\n${channelPrompt}`;
    if (dcsContext) instructions += `\n\n${dcsContext}`;

    this.nextInstructions = instructions;
    this.nextReadOnlyTools = readOnlyTools;
  }

  private installInstructions(instructions: string | null): void {
    for (const itemId of this.queryItems)
      this.send({ type: "conversation.item.delete", item_id: itemId });
    this.queryItems.clear();
    if (instructions !== null)
      this.send({
        type: "session.update",
        session: {
          instructions,
          ...(this.nextReadOnlyTools
            ? {
                tools: [
                  ...(this.sessionConfig?.tools ?? CONVERSATION_TOOLS).filter(
                    (tool) => !isReadOnlyTool(tool.name),
                  ),
                  ...this.nextReadOnlyTools,
                ],
              }
            : {}),
        },
      });
  }

  sendText(text: string, instructions = this.nextInstructions): void {
    if (this.state !== "connected") return;
    if (this.isResponding) {
      if (this.pendingText !== null)
        throw new Error("A text turn is already pending");
      this.pendingText = text;
      this.pendingTextInstructions = instructions;
      return;
    }
    this.installInstructions(instructions);
    this.inputItemId = null;
    this.waitingInputCommit = false;
    this.send({
      type: "conversation.item.create",
      item: {
        type: "message",
        role: "user",
        content: [{ type: "input_text", text }],
      },
    });
    this.isResponding = true;
    this.startResponseTimer();
    this.send({ type: "response.create" });
  }

  onTranscript(callback: TranscriptCallback): void {
    this.transcriptCallback = callback;
  }

  onFunctionCall(callback: FunctionCallCallback): void {
    this.functionCallCallback = callback;
  }

  onAudioRequest(callback: (token: string) => void): void {
    this.requestCallback = callback;
  }

  onAudioGenerationDone(
    callback: (
      token: string,
      outcome: "completed" | "interrupted" | "incomplete",
    ) => void,
  ): void {
    this.generationDoneCallback = callback;
  }

  onAudio(callback: AudioCallback): void {
    this.audioCallback = callback;
  }

  onAudioDone(callback: AudioDoneCallback): void {
    this.audioDoneCallback = callback;
  }

  onResponseText(callback: ResponseTextCallback): void {
    this.responseTextCallback = callback;
  }

  onResponseDone(callback: () => void): void {
    this.responseDoneCallback = callback;
  }
}
