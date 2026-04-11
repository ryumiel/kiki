import WebSocket from "ws";
import { createLogger } from "../logging";
import type { PttChannelContext } from "../transport/audio-ws";
import { buildChannelSystemPrompt } from "../transport/audio-ws";
import { ReconnectBackoff } from "../transport/reconnect-backoff";
import { classifyConnectionFailure } from "./connection-error";

const log = createLogger("rio:xai-realtime");

export interface XaiRealtimeConfig {
  apiKey: string;
  model?: string;
  voice?: string;
}

export type XaiClientState = "idle" | "connecting" | "connected" | "error";

export interface XaiSessionConfig {
  model: string;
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
) => Promise<string>;
export type AudioCallback = (audioBase64: string) => void;
export type AudioDoneCallback = () => void;
export type ResponseTextCallback = (text: string, isFinal: boolean) => void;
type ResponseDoneEvent = {
  response?: {
    status?: string;
  };
};

const DEFAULT_SESSION_CONFIG: Omit<XaiSessionConfig, "tools"> = {
  model: "grok-2-realtime",
  instructions: `You are a naval aviation voice assistant for F-14 Tomcat pilots in DCS World.
You help with radio communications, checklists, and cockpit procedures.
Keep responses brief and use proper aviation phraseology.
When the pilot wants to make a radio call, extract the intent and call the appropriate function.
When the pilot asks for a checklist, use the checklist function.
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

const NAVAL_AVIATION_TOOLS: XaiTool[] = [
  {
    type: "function",
    name: "execute_comm",
    description:
      "Execute a radio communication in DCS. Use when pilot wants to make a radio call.",
    parameters: {
      type: "object",
      properties: {
        intent: {
          type: "string",
          enum: [
            "COMMS.TANKER_REQUEST_REFUEL",
            "COMMS.TANKER_REJOIN",
            "COMMS.AWACS_DECLARE",
            "COMMS.AWACS_BOGEY_DOPE",
            "COMMS.AWACS_PICTURE",
            "COMMS.BALL_CALL",
            "COMMS.MARSHAL_CHECKIN",
            "COMMS.TOWER_INBOUND",
            "COMMS.TOWER_GEAR_CHECK",
            "COMMS.WINGMAN_TALLY",
            "COMMS.WINGMAN_VISUAL",
            "COMMS.GROUND_POWER_ON",
          ],
          description: "The communication intent to execute",
        },
        recipient: {
          type: "string",
          description:
            "The callsign of the recipient (e.g., Texaco, Overlord, Stennis)",
        },
        callsign: {
          type: "string",
          description: "The pilot's callsign (e.g., Sniper 3-1)",
        },
        position: {
          type: "string",
          description: "Position relative to recipient if relevant",
        },
        fuel_state: {
          type: "string",
          description: "Fuel state in thousands of pounds if relevant",
        },
      },
      required: ["intent"],
    },
  },
  {
    type: "function",
    name: "run_checklist",
    description: "Start, advance, or abort a checklist",
    parameters: {
      type: "object",
      properties: {
        checklist_id: {
          type: "string",
          enum: ["startup", "taxi", "takeoff", "landing", "refuel", "shutdown"],
          description: "The checklist to operate on",
        },
        action: {
          type: "string",
          enum: ["start", "next", "abort", "repeat"],
          description: "The action to take on the checklist",
        },
      },
      required: ["checklist_id", "action"],
    },
  },
  {
    type: "function",
    name: "system_action",
    description: "Execute a system action like resetting VR seat position",
    parameters: {
      type: "object",
      properties: {
        action: {
          type: "string",
          enum: ["reset_seat", "toggle_overlay"],
          description: "The system action to execute",
        },
      },
      required: ["action"],
    },
  },
];

export class XaiRealtimeClient {
  private ws: WebSocket | null = null;
  private config: XaiRealtimeConfig;
  private state: XaiClientState = "idle";
  private lastError: string | null = null;
  private isResponding = false;
  private pendingCommit = false;
  private responseTimer: ReturnType<typeof setTimeout> | null = null;
  private cancelSent = false;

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
    return this.isResponding;
  }

  async connect(): Promise<void> {
    const url = "wss://api.x.ai/v1/realtime";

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
      this.ws.close();
      this.ws = null;
    }

    this.state = "connecting";

    return new Promise((resolve, reject) => {
      this.ws = new WebSocket(url, {
        headers: {
          Authorization: `Bearer ${this.config.apiKey}`,
        },
      });

      // Register unexpected-response BEFORE open/error/close. Without this listener, the `ws`
      // library calls abortHandshake() and the 401/403 surfaces as a generic error message
      // ("Unexpected server response: NNN"). With it, the error event is suppressed, so we must
      // explicitly tear down the socket and settle the connect promise here.
      this.ws.on("unexpected-response", (_req, res) => {
        const status = res.statusCode ?? 0;
        // Drain the body so the underlying socket can be released.
        res.resume();
        const { fatal, reason } = classifyConnectionFailure({ status });
        log.warn({ status, fatal }, "WebSocket handshake rejected");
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
        reject(new Error(reason));
        if (!fatal) this.scheduleReconnectRetry();
      });

      this.ws.on("open", () => {
        this.state = "connected";
        this.lastError = null;
        this.lastErrorFatal = false;
        this.isResponding = false;
        this.pendingCommit = false;
        this.clearResponseTimer();
        this.connectedAtMs = Date.now();
        log.info("Connected");
        this.sendSessionConfig();
        resolve();
      });

      this.ws.on("error", (error) => {
        // Idempotency: once fatal, trailing events must not overwrite
        // lastError, state, or re-run side effects. First fatal wins.
        if (this.lastErrorFatal) {
          reject(error);
          return;
        }
        this.state = "error";
        this.lastError = error.message;
        this.isResponding = false;
        this.pendingCommit = false;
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
              err: error,
              ...(this.connectedAtMs !== null
                ? { connectedDurationMs: Date.now() - this.connectedAtMs }
                : {}),
            },
            "Error",
          );
        }
        reject(error);
      });

      this.ws.on("close", (code, reason) => {
        // Idempotency: once fatal, trailing close events (e.g., from a
        // stray terminate or a racing server-side close) must not clobber
        // the fatal state="error" or re-fire callbacks. First fatal wins.
        if (this.lastErrorFatal) return;

        this.state = "idle";
        this.isResponding = false;
        this.pendingCommit = false;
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
            reason: reason.toString(),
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
        this.handleMessage(data.toString());
      });
    });
  }

  private markFatal(reason: string): void {
    // Idempotent: a racing second event (e.g., close after unexpected-response,
    // or a stray duplicate close) must not overwrite the original reason, spam
    // the error log, or re-mutate state. The first fatal wins.
    if (this.lastErrorFatal) return;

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
    this.backoff.stop();
    this.clearResponseTimer();
    this.isResponding = false;
    this.pendingCommit = false;
    if (this.responseDoneCallback) {
      this.responseDoneCallback();
    }
    if (this.ws) {
      this.ws.removeAllListeners();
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

  private sendSessionConfig(): void {
    const model = (this.config.model || DEFAULT_SESSION_CONFIG.model).trim();
    const voice = (this.config.voice || DEFAULT_SESSION_CONFIG.voice).trim();

    const sessionConfig: XaiSessionConfig = {
      ...DEFAULT_SESSION_CONFIG,
      model,
      voice,
      tools: NAVAL_AVIATION_TOOLS,
    };

    this.send({
      type: "session.update",
      session: sessionConfig,
    });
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

      switch (eventType) {
        case "session.created":
          log.info("Session created");
          break;

        case "session.updated":
          log.debug("Session configured");
          break;

        case "conversation.item.input_audio_transcription.completed":
          if (this.transcriptCallback) {
            this.transcriptCallback((event.transcript as string) ?? "", true);
          }
          break;

        case "conversation.item.input_audio_transcription.delta":
          if (this.transcriptCallback) {
            this.transcriptCallback(event.delta as string, false);
          }
          break;

        case "response.function_call_arguments.done":
          this.handleFunctionCall(event);
          break;

        case "response.output_audio.delta":
          if (this.audioCallback) {
            this.audioCallback(event.delta as string);
          }
          break;

        case "response.output_audio.done":
          log.info("Audio response complete");
          if (this.audioDoneCallback) {
            this.audioDoneCallback();
          }
          break;

        case "response.output_audio_transcript.delta":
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
          log.debug({ item: event.item }, "Conversation item added");
          break;

        case "response.done": {
          this.clearResponseTimer();
          const responseDone = event as ResponseDoneEvent;
          log.info(
            { status: responseDone.response?.status ?? "unknown" },
            "response.done",
          );
          this.isResponding = false;
          if (this.responseDoneCallback) {
            this.responseDoneCallback();
          }
          if (this.pendingCommit) {
            this.pendingCommit = false;
            this.commitAndRespond();
          }
          break;
        }

        case "error":
          log.error({ err: event.error }, "Error event");
          this.isResponding = false;
          this.pendingCommit = false;
          this.clearResponseTimer();
          if (this.responseDoneCallback) {
            this.responseDoneCallback();
          }
          break;

        default:
          break;
      }
    } catch (error) {
      log.error({ err: error }, "Failed to parse message");
    }
  }

  private async handleFunctionCall(
    event: Record<string, unknown>,
  ): Promise<void> {
    if (!this.functionCallCallback) return;

    const name = event.name as string;
    const callId = event.call_id as string;
    const argsStr = event.arguments as string;

    try {
      const args = JSON.parse(argsStr) as Record<string, unknown>;
      log.info({ name, args }, "Function call");

      const result = await this.functionCallCallback(name, args, callId);

      this.send({
        type: "conversation.item.create",
        item: {
          type: "function_call_output",
          call_id: callId,
          output: result,
        },
      });

      this.isResponding = true;
      this.startResponseTimer();
      this.send({ type: "response.create" });
    } catch (error) {
      log.error({ err: error }, "Function call error");
    }
  }

  sendAudio(audioBase64: string): void {
    this.send({
      type: "input_audio_buffer.append",
      audio: audioBase64,
    });
  }

  commitAudio(): void {
    this.send({ type: "input_audio_buffer.commit" });
  }

  private startResponseTimer(): void {
    this.clearResponseTimer();
    this.cancelSent = false;
    this.responseTimer = setTimeout(() => {
      if (this.cancelSent) {
        return;
      }

      log.warn("Response timeout (30s) - sending response.cancel");
      this.send({ type: "response.cancel" });
      this.cancelSent = true;

      this.responseTimer = setTimeout(() => {
        log.warn("Grace period expired - force resetting response state");
        this.forceResetResponseState();
      }, 2000);
    }, 30000);
  }

  private clearResponseTimer(): void {
    if (this.responseTimer !== null) {
      clearTimeout(this.responseTimer);
      this.responseTimer = null;
    }
    this.cancelSent = false;
  }

  private forceResetResponseState(): void {
    this.isResponding = false;
    this.pendingCommit = false;
    this.clearResponseTimer();
    if (this.responseDoneCallback) {
      this.responseDoneCallback();
    }
  }

  commitAndRespond(): void {
    log.info(
      { isResponding: this.isResponding, pendingCommit: this.pendingCommit },
      "commitAndRespond",
    );
    if (this.isResponding) {
      this.pendingCommit = true;
      log.info("Queuing commit — waiting for current response to complete");
      return;
    }

    this.send({ type: "input_audio_buffer.commit" });
    this.isResponding = true;
    this.startResponseTimer();
    this.send({ type: "response.create" });
  }

  updateChannelContext(
    channelContext: PttChannelContext | null,
    dcsContext?: string,
  ): void {
    const channelPrompt = channelContext
      ? buildChannelSystemPrompt(channelContext)
      : "";

    let instructions = DEFAULT_SESSION_CONFIG.instructions;
    if (channelPrompt) instructions += `\n\n${channelPrompt}`;
    if (dcsContext) instructions += `\n\n${dcsContext}`;

    this.send({
      type: "session.update",
      session: {
        instructions,
      },
    });
  }

  sendText(text: string): void {
    this.send({
      type: "conversation.item.create",
      item: {
        type: "message",
        role: "user",
        content: [{ type: "input_text", text }],
      },
    });
    this.isResponding = true;
    this.send({ type: "response.create" });
  }

  onTranscript(callback: TranscriptCallback): void {
    this.transcriptCallback = callback;
  }

  onFunctionCall(callback: FunctionCallCallback): void {
    this.functionCallCallback = callback;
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
