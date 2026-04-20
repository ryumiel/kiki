import { randomUUID } from "node:crypto";
import WebSocket from "ws";
import type { CallabilityEntry } from "../contracts/generated-types";
import {
  type BlockedReason,
  CONTRACT_VERSION,
  type Intent,
  type ToolRequest,
  type ToolResponse,
} from "../contracts/index";
import { createLogger } from "../logging";
import {
  encodeBinaryAudioFrame,
  MSG_TYPE_AUDIO_DATA,
} from "../transport/binary-audio";
import { ReconnectBackoff } from "../transport/reconnect-backoff";
import { reloadIpcToken } from "../transport/token";

const log = createLogger("rio:coordinator");

export type { CallabilityEntry } from "../contracts/generated-types";

export type ToolRequestCallback = (request: ToolRequest) => void;
export type ToolResponseHandler = (response: ToolResponse) => void;
/**
 * Called at most once per fatal-latch cycle when Rio decides the Rio↔Core
 * control socket has permanently failed and reconnect is abandoned. The
 * consumer is expected to surface this to the operator (pilot transcript,
 * overlay, etc.) and reset any dependent UI state — the coordinator will
 * never dispatch tool requests again until manual recovery resets the latch
 * via `disconnect()` and/or a subsequent `connectToCore()`, after which a
 * later fatal failure may invoke this callback again.
 */
export type FatalLatchCallback = (reason: string) => void;

type InternalToolResponse = Omit<ToolResponse, "blocked_reason"> & {
  blocked_reason?:
    | BlockedReason
    | "CORE_UNAVAILABLE"
    | "TIMEOUT"
    | "INTENT_NOT_ALLOWLISTED"
    | "RADIO_NOT_SELECTED"
    | "FREQ_MISMATCH"
    | null;
};

type PendingRequest = {
  resolve: (response: InternalToolResponse) => void;
  reject: (error: Error) => void;
  timeout: NodeJS.Timeout;
};

export class RioCoordinator {
  private coreSocket: WebSocket | null = null;
  private audioSocket: WebSocket | null = null;
  private audioWsPort: number | null = null;
  private pendingRequests: Map<string, PendingRequest> = new Map();
  private coreUrl: string;
  private audioUrl: string | null;
  // Two independent backoff instances share the rio:coordinator logger
  // namespace, so each is constructed with an explicit `name` discriminator
  // so operators can tell control and audio reconnect lines apart in logs.
  //
  // Both instances enable the 10s stability gate (#87): after a connect
  // succeeds, `markStable()` only resets currentDelay once the connection
  // has survived 10s without a drop. Flapping reconnects inside the window
  // preserve their escalated delay, so the exponential ladder escalates
  // instead of collapsing every cycle. See ReconnectBackoff.markStable.
  private readonly controlBackoff = new ReconnectBackoff({
    logger: log,
    name: "control",
    stabilityMs: 10_000,
  });
  private readonly audioBackoff = new ReconnectBackoff({
    logger: log,
    name: "audio",
    stabilityMs: 10_000,
  });
  /**
   * Wall-clock ms when the control socket reached `open`. Consumed by the
   * close log line as `connectedDurationMs` for post-deploy tuning of the
   * #87 stability window. `null` when the current cycle has not reached
   * `open`, so pre-handshake failures do not synthesize a bogus duration.
   */
  private controlConnectedAtMs: number | null = null;
  /**
   * Wall-clock ms when the audio socket reached `open`. Same contract as
   * {@link controlConnectedAtMs}, scoped to the subordinate audio socket.
   */
  private audioConnectedAtMs: number | null = null;
  private capabilityMirror: Map<string, CallabilityEntry> = new Map();
  private capabilitySeq = 0;
  private capabilityStale = true;
  private capabilityStreamEnabled: boolean;
  private unknownInputFallbackWarned: Set<string> = new Set();
  private token: string | null;
  /**
   * Idempotent latch: first fatal signal wins. Protects against double-fire
   * when both the defensive client-side version check AND an inbound shutdown
   * envelope carry the same fatal information, which would otherwise produce
   * duplicate error logs and double invoke the fatal callback.
   */
  private fatalLatched = false;
  private fatalLatchCallback: FatalLatchCallback | null = null;

  constructor(
    coreUrl: string = "ws://127.0.0.1:7200",
    options?: { token?: string | null; audioUrl?: string | null },
  ) {
    this.coreUrl = coreUrl;
    this.audioUrl = options?.audioUrl ?? null;
    this.token = options?.token ?? null;
    const flag = process.env.RIO_ENABLE_CAPABILITY_STREAM;
    this.capabilityStreamEnabled =
      !!flag && ["1", "true", "yes", "on"].includes(flag.toLowerCase());
  }

  async connectToCore(): Promise<void> {
    // Reset fatal latch on every entry so a manual reconnect after a fatal
    // works cleanly. Matches the pattern in xai-realtime.ts:connect().
    this.fatalLatched = false;
    this.controlBackoff.resume();
    // Reset the open-timestamp so a pre-handshake failure in this cycle
    // cannot synthesize a duration from a prior session's `open`.
    this.controlConnectedAtMs = null;
    return new Promise((resolve, reject) => {
      this.coreSocket = new WebSocket(this.coreUrl);

      this.coreSocket.on("open", () => {
        this.controlConnectedAtMs = Date.now();
        log.info("Connected to core");
        this.sendHandshake();
        resolve();
      });

      this.coreSocket.on("error", (error) => {
        log.error({ err: error }, "Core connection error");
        reject(error);
      });

      this.coreSocket.on("close", () => {
        const connectedDurationMs =
          this.controlConnectedAtMs !== null
            ? Date.now() - this.controlConnectedAtMs
            : undefined;
        this.controlConnectedAtMs = null;
        log.info(
          {
            ...(connectedDurationMs !== undefined
              ? { connectedDurationMs }
              : {}),
          },
          "Core connection closed",
        );
        // Audio is subordinate to control; tear it down. The null-check
        // matters: the control socket can close before audio was ever
        // established (e.g., if the handshake never returned audio_ws_port).
        if (this.audioSocket) {
          this.audioSocket.removeAllListeners();
          this.audioSocket.close();
          this.audioSocket = null;
          // The audio `close` handler is detached above, so the
          // handler-driven reset of `audioConnectedAtMs` will not run here.
          // Clear it explicitly so a later subordinate audio open in the
          // next control cycle starts from a clean timestamp.
          this.audioConnectedAtMs = null;
        }
        // backoff.stop() cancels any pending audio reconnect timer AND resets
        // the stored audio delay to base. INTENTIONAL BEHAVIORAL NORMALIZATION
        // #2: pre-refactor this path only called `clearTimeout` on the audio
        // reconnect timer, leaving `audioReconnectDelay` untouched; an
        // escalated audio delay survived a control blip. After the refactor
        // the audio escalation ladder collapses when control is lost, which
        // matches the semantic "control's loss invalidates any in-flight
        // audio retry cycle" and aligns with xai-realtime / state-client's
        // markFatal() behavior. Called out in the PR description alongside
        // the latchReconnect normalization.
        this.audioBackoff.stop();
        this.audioWsPort = null;
        this.scheduleControlRetry();
      });

      this.coreSocket.on("message", (data) => {
        this.handleCoreMessage(data.toString());
      });
    });
  }

  private sendHandshake(): void {
    if (this.coreSocket?.readyState === WebSocket.OPEN) {
      const msg: Record<string, unknown> = {
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "rio",
        capability_stream_v1: this.capabilityStreamEnabled,
      };
      if (this.token) {
        msg.auth_token = this.token;
      }
      this.coreSocket.send(JSON.stringify(msg));

      if (this.capabilityStreamEnabled) {
        this.requestCapabilitySnapshot("session_start");
      }
    }
  }

  /**
   * Single source of truth for arming a control-socket retry. Called from
   * the control close handler and from the .catch() inside its own
   * backoff callback (self-retry on a failed reconnect attempt). Delegates
   * timer, dedup, escalation, and jitter to ReconnectBackoff; owns only
   * the site-specific concerns of reloading the IPC token and invoking
   * connectToCore().
   */
  private scheduleControlRetry(): void {
    this.controlBackoff.schedule(() => {
      // Re-read token in case it was written after initial startup.
      // reloadIpcToken() can throw on a transient file-read failure; the
      // backoff's try/catch around fn absorbs the throw and reschedules.
      this.token = reloadIpcToken();
      this.connectToCore()
        .then(() => {
          this.controlBackoff.markStable();
        })
        .catch(() => {
          // Self-retry: if connectToCore rejects without firing a subsequent
          // close handler (e.g., synchronous teardown in a rare error path),
          // the retry loop must keep itself alive. The control close handler
          // also calls scheduleControlRetry, so both paths converge on this
          // single method. The backoff's pending-timer dedup makes the
          // double-arm safe on the normal rejection-then-close path.
          this.scheduleControlRetry();
        });
    });
  }

  /**
   * Permanently abandon the reconnect loop. Idempotent — the first fatal
   * signal wins; subsequent calls are no-ops so log spam and double-fire
   * callbacks do not happen when both the defensive client-side version
   * check AND an inbound shutdown envelope land.
   *
   * Proactively closes the underlying core socket in addition to stopping
   * the backoff. This matters when the Core's graceful Close frame is
   * lost mid-flight (e.g., TCP reset during teardown): without the
   * explicit `close()`, Rio would sit on a zombie socket with the
   * control backoff inactive and never fire its `close` event, stalling
   * audio teardown and the fatal-callback path.
   *
   * Also clears the capability mirror so a later re-`connectToCore()` does
   * not act on stale capability data. Matches the intent of `disconnect()`.
   */
  private latchReconnect(reason: string): void {
    if (this.fatalLatched) return;
    this.fatalLatched = true;

    // backoff.stop() cancels timers AND resets the stored delay to base.
    // INTENTIONAL BEHAVIORAL NORMALIZATION: pre-refactor latchReconnect
    // cancelled the control timer but did NOT reset `reconnectDelay`. After
    // the refactor, a subsequent manual connectToCore() + failure sequence
    // starts from the base delay (3s), matching xai-realtime and
    // state-client's markFatal() behavior. This is an improvement (cleaner
    // state on manual recovery) but it is a real behavior change, not a
    // pure refactor artifact — called out in the PR description.
    this.controlBackoff.stop();
    this.audioBackoff.stop();
    // Clear capability state so a subsequent manual recovery starts fresh.
    this.capabilityMirror.clear();
    this.capabilitySeq = 0;
    this.capabilityStale = true;
    // Proactively close the socket so we don't depend on the Core's Close
    // frame actually flushing. The `close` event will fire and the
    // subordinate audio socket teardown runs through the existing handler;
    // the control backoff's `active=false` state short-circuits the retry
    // when scheduleControlRetry() is re-entered from the close handler.
    // Calling `close()` on an already-closing socket is a no-op per the
    // `ws` library.
    if (this.coreSocket) {
      try {
        this.coreSocket.close();
      } catch (err) {
        log.warn({ err }, "coreSocket.close() threw during fatal latch");
      }
    }
    if (this.fatalLatchCallback) {
      this.fatalLatchCallback(reason);
    }
  }

  /**
   * Register a callback invoked at most once per fatal-latch cycle when the
   * coordinator latches into the fatal state. Consumers should surface the
   * failure to the operator (transcript, overlay) and reset any dependent UI
   * state. `disconnect()` and `connectToCore()` both reset the latch, so a
   * subsequent fatal failure after manual recovery will invoke this callback
   * again.
   */
  onFatalLatch(callback: FatalLatchCallback): void {
    this.fatalLatchCallback = callback;
  }

  /**
   * Handle a `{type: "shutdown", reason}` envelope from the Core. Distinguishes
   * fatal reasons (latch, stop reconnecting) from transient ones (keep retrying).
   *
   * Reason vocabulary (see `docs/ipc/core-rio.md` and
   * `crates/kiki-runtime/src/runtime/ws_inbound.rs::DisconnectReason`):
   *   - `version_mismatch`   — FATAL. Permanent until a binary upgrade.
   *   - `auth_failed`        — TRANSIENT. Covers the startup race where Rio
   *                            launches before Core writes the ipc-token
   *                            file; `scheduleControlRetry()` re-reads the
   *                            token file on each retry via `reloadIpcToken()`.
   *                            Per ADR-011 the Core token is one-shot per
   *                            process lifetime — a statically-wrong token
   *                            never self-corrects and the operator must
   *                            restart, but we avoid latching to keep the
   *                            startup-race recovery automatic.
   *   - `pre_handshake_message` — FATAL. Indicates a Rio bug; no recovery
   *                               without a code change.
   *   - `invalid_frame`      — FATAL. Consolidated umbrella reason Core uses
   *                            whenever the client sent a structurally-invalid
   *                            frame Core could not process (oversized text,
   *                            invalid JSON, unknown envelope type pre-auth,
   *                            schema-invalid envelope pre-auth, or a binary
   *                            frame on the control port pre-auth). A
   *                            compatible Rio build produces none of these,
   *                            so we latch to surface the bug.
   *   - unknown              — TRANSIENT (safe default for forward compat).
   */
  private handleShutdownEnvelope(reason: string): void {
    // Idempotency: if the coordinator is already in the fatal state (e.g.,
    // the defensive client-side version check just fired), suppress the
    // envelope entirely so operators do not see two error lines for one
    // fatal event. Matches the "first fatal wins" pattern in
    // `xai-realtime.ts::markFatal`.
    if (this.fatalLatched) return;

    switch (reason) {
      case "version_mismatch":
        log.error(
          { reason },
          "Core signaled fatal shutdown — reconnect abandoned",
        );
        this.latchReconnect(reason);
        break;
      case "pre_handshake_message":
        log.error(
          { reason },
          "Core rejected a pre-handshake message (likely a Rio bug) — reconnect abandoned",
        );
        this.latchReconnect(reason);
        break;
      case "invalid_frame":
        log.error(
          { reason },
          "Core rejected a structurally-invalid frame (likely a Rio bug) — reconnect abandoned",
        );
        this.latchReconnect(reason);
        break;
      case "auth_failed":
        log.warn(
          { reason },
          "Core rejected auth; will retry with fresh token on next attempt",
        );
        break;
      default:
        log.info(
          { reason },
          "Core signaled shutdown with unknown reason; continuing reconnect",
        );
        break;
    }
  }

  private connectAudioSocket(): void {
    // Re-enable audio backoff scheduling on every entry. Mirrors
    // xai-realtime.ts:connect()'s resume() call — does NOT touch the stored
    // delay, so a caller-driven reconnect mid-cycle preserves the
    // escalation ladder.
    this.audioBackoff.resume();
    // Reset the open-timestamp so a pre-handshake failure in this cycle
    // cannot synthesize a duration from a prior session's `open`.
    this.audioConnectedAtMs = null;

    if (this.audioSocket) {
      this.audioSocket.removeAllListeners();
      this.audioSocket.close();
      this.audioSocket = null;
    }

    let audioWsUrl: string;
    if (this.audioUrl) {
      audioWsUrl = this.audioUrl;
    } else if (this.audioWsPort) {
      try {
        const parsed = new URL(this.coreUrl);
        parsed.port = String(this.audioWsPort);
        audioWsUrl = parsed.toString();
      } catch (err) {
        log.error({ err }, "Failed to parse core URL for audio socket");
        return;
      }
    } else {
      return;
    }

    try {
      this.audioSocket = new WebSocket(audioWsUrl);
    } catch (err) {
      log.error({ err }, "Failed to create audio WebSocket");
      return;
    }

    this.audioSocket.on("open", () => {
      this.audioConnectedAtMs = Date.now();
      log.info("Audio socket connected");
      const msg: Record<string, unknown> = {
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "rio_audio",
      };
      if (this.token) {
        msg.auth_token = this.token;
      }
      this.audioSocket?.send(JSON.stringify(msg));
      this.audioBackoff.markStable();
    });

    this.audioSocket.on("error", (error) => {
      log.error({ err: error }, "Audio socket error");
    });

    this.audioSocket.on("close", () => {
      const connectedDurationMs =
        this.audioConnectedAtMs !== null
          ? Date.now() - this.audioConnectedAtMs
          : undefined;
      this.audioConnectedAtMs = null;
      log.info(
        {
          ...(connectedDurationMs !== undefined ? { connectedDurationMs } : {}),
        },
        "Audio socket closed",
      );
      this.audioSocket = null;
      // Audio gate: do not retry audio when control is down. Control's
      // close handler already stopped the audio backoff and will drive a
      // fresh connectAudioSocket() after the control handshake completes,
      // so re-arming here would only race with that path. The gate is
      // site-specific policy, not backoff policy — it stays in the caller.
      if (this.coreSocket?.readyState !== WebSocket.OPEN) return;
      this.audioBackoff.schedule(() => this.connectAudioSocket());
    });
  }

  private handleCoreMessage(data: string): void {
    try {
      const message = JSON.parse(data) as {
        type: string;
        payload?: ToolResponse;
        seq?: number;
        digest?: string;
        entries?: CallabilityEntry[];
        changed?: CallabilityEntry[];
        audio_ws_port?: number;
        role?: string;
        version?: string;
        reason?: string;
      };

      if (message.type === "shutdown") {
        this.handleShutdownEnvelope(
          typeof message.reason === "string" ? message.reason : "unknown",
        );
        return;
      }

      if (message.type === "handshake" && message.role === "core") {
        // Defensive client-side version check. The Core also validates the
        // client's version on its side and will send a `shutdown` envelope
        // with reason="version_mismatch" on mismatch, but we latch locally
        // too as belt-and-suspenders: (1) against envelope-loss races where
        // the shutdown frame doesn't flush before the socket drops, and
        // (2) against older Core binaries that predate the shutdown
        // envelope and wouldn't know to send one. The `latchReconnect`
        // idempotency guard ensures this path and the shutdown-envelope
        // path do not double-log or double-fire the fatal callback when
        // both land.
        if (typeof message.version === "string") {
          if (message.version !== CONTRACT_VERSION) {
            log.error(
              {
                clientVersion: CONTRACT_VERSION,
                serverVersion: message.version,
              },
              "Core contract version mismatch — reconnect abandoned",
            );
            this.latchReconnect("version_mismatch");
            return;
          }
        } else if (message.version !== undefined) {
          // Core handshake carried a non-string `version` field. This is
          // either a malformed server or an unexpected protocol shift;
          // log a warning so the anomaly is visible but proceed, because
          // a fatal latch on malformed-but-present data is worse than
          // letting the handshake machinery try anyway.
          log.warn(
            { version: message.version },
            "Core handshake version field is not a string; proceeding without defensive check",
          );
        }
        if (typeof message.audio_ws_port === "number") {
          this.audioWsPort = message.audio_ws_port;
          log.info(
            { audioWsPort: this.audioWsPort },
            "Discovered audio WS port from handshake",
          );
          this.connectAudioSocket();
        } else {
          log.warn(
            "Core handshake did not include audio_ws_port; audio disabled",
          );
        }
        return;
      }

      if (message.type === "tool_response" && message.payload) {
        const traceId = message.payload.trace_id;
        if (traceId && this.pendingRequests.has(traceId)) {
          const pending = this.pendingRequests.get(traceId);
          if (!pending) {
            return;
          }
          clearTimeout(pending.timeout);
          this.pendingRequests.delete(traceId);
          pending.resolve(message.payload);
        }
        return;
      }

      if (message.type === "capability_snapshot") {
        if (!this.capabilityStreamEnabled) {
          this.capabilityStale = true;
          return;
        }
        const seq = typeof message.seq === "number" ? message.seq : 0;
        const entries = Array.isArray(message.entries) ? message.entries : [];
        this.applyCapabilitySnapshot(seq, message.digest ?? "", entries);
        return;
      }

      if (message.type === "capability_delta") {
        if (!this.capabilityStreamEnabled) {
          this.capabilityStale = true;
          return;
        }
        const seq = typeof message.seq === "number" ? message.seq : 0;
        const changed = Array.isArray(message.changed) ? message.changed : [];
        this.applyCapabilityDelta(seq, message.digest ?? "", changed);
      }
    } catch (error) {
      log.error({ err: error }, "Failed to parse core message");
    }
  }

  private requestCapabilitySnapshot(reason: string): void {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    this.coreSocket.send(
      JSON.stringify({
        type: "capability_request",
        reason,
      }),
    );
  }

  private applyCapabilitySnapshot(
    seq: number,
    _digest: string,
    entries: CallabilityEntry[],
  ): void {
    if (seq <= 0) {
      this.capabilityStale = true;
      this.requestCapabilitySnapshot("invalid_snapshot_seq");
      return;
    }

    this.capabilityMirror.clear();
    for (const entry of entries) {
      this.capabilityMirror.set(entry.id, entry);
    }

    this.capabilitySeq = seq;
    this.capabilityStale = false;
  }

  private applyCapabilityDelta(
    seq: number,
    _digest: string,
    changed: CallabilityEntry[],
  ): void {
    if (this.capabilitySeq > 0 && seq !== this.capabilitySeq + 1) {
      this.capabilityStale = true;
      this.requestCapabilitySnapshot("sequence_gap");
      return;
    }

    if (seq <= 0) {
      this.capabilityStale = true;
      this.requestCapabilitySnapshot("invalid_delta_seq");
      return;
    }

    for (const entry of changed) {
      this.capabilityMirror.set(entry.id, entry);
    }

    this.capabilitySeq = seq;
    this.capabilityStale = false;
  }

  private resolveInputSource(intent: Intent): "radio" | "ics" {
    const capability = this.capabilityMirror.get(intent as string);
    if (
      capability?.recipient_class === "Jester" ||
      capability?.routing_category === "ground"
    ) {
      return "ics";
    }

    const intentId = intent as string;
    if (!capability && !this.unknownInputFallbackWarned.has(intentId)) {
      this.unknownInputFallbackWarned.add(intentId);
      log.warn(
        { intentId },
        "No capability metadata, defaulting payload.input='radio'",
      );
    }

    return "radio";
  }

  async sendToolRequest(
    intent: Intent,
    args: Record<string, unknown>,
  ): Promise<InternalToolResponse> {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return {
        version: CONTRACT_VERSION,
        executed: false,
        blocked_reason: "CORE_UNAVAILABLE",
        trace_id: randomUUID(),
        timestamp: new Date().toISOString(),
      };
    }

    if (this.capabilityStreamEnabled) {
      if (this.capabilityStale) {
        if (!(intent as string).startsWith("SYS.")) {
          return {
            version: CONTRACT_VERSION,
            executed: false,
            blocked_reason: "INTENT_NOT_ALLOWLISTED",
            trace_id: randomUUID(),
            timestamp: new Date().toISOString(),
          };
        }
      } else {
        const capability = this.capabilityMirror.get(intent as string);
        if (!capability || !capability.callable) {
          return {
            version: CONTRACT_VERSION,
            executed: false,
            blocked_reason:
              (capability?.blocked_reason as InternalToolResponse["blocked_reason"]) ??
              "INTENT_NOT_ALLOWLISTED",
            trace_id: randomUUID(),
            timestamp: new Date().toISOString(),
          };
        }
      }
    }

    const traceId = randomUUID();
    const inputSource = this.resolveInputSource(intent);
    const payload = {
      ...args,
      input: inputSource,
    };

    const request: ToolRequest = {
      version: CONTRACT_VERSION,
      intent,
      payload,
      context_id: "xai-voice",
      trace_id: traceId,
      timestamp: new Date().toISOString(),
    };

    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pendingRequests.delete(traceId);
        resolve({
          version: CONTRACT_VERSION,
          executed: false,
          blocked_reason: "TIMEOUT",
          trace_id: traceId,
          timestamp: new Date().toISOString(),
        });
      }, 10000);

      this.pendingRequests.set(traceId, { resolve, reject, timeout });

      this.coreSocket?.send(
        JSON.stringify({
          type: "tool_request",
          payload: request,
        }),
      );

      log.info({ intent, payload }, "Sent tool request");
    });
  }

  sendAudioResponseBinary(
    pcmBuffer: Buffer,
    sampleRate: number,
    isFinal: boolean,
  ): void {
    if (!this.audioSocket || this.audioSocket.readyState !== WebSocket.OPEN) {
      return;
    }
    const frame = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_DATA,
      sampleRate,
      isFinal,
      pcmBuffer,
    );
    this.audioSocket.send(frame);
  }

  sendTranscript(text: string, speaker: string, isFinal: boolean): void {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    this.coreSocket.send(
      JSON.stringify({
        type: "transcript",
        text,
        speaker,
        is_final: isFinal,
      }),
    );
  }

  sendRioStatus(
    state: "idle" | "listening" | "processing" | "responding",
  ): void {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    this.coreSocket.send(
      JSON.stringify({
        type: "rio_status",
        state,
      }),
    );
  }

  disconnect(): void {
    this.controlBackoff.stop();
    this.audioBackoff.stop();
    if (this.audioSocket) {
      this.audioSocket.close();
      this.audioSocket = null;
    }
    if (this.coreSocket) {
      this.coreSocket.close();
      this.coreSocket = null;
    }
    for (const [, pending] of this.pendingRequests) {
      clearTimeout(pending.timeout);
    }
    this.pendingRequests.clear();
    this.capabilityMirror.clear();
    this.capabilitySeq = 0;
    this.capabilityStale = true;
    this.audioWsPort = null;
    this.unknownInputFallbackWarned.clear();
    // Reset fatal latch so a manual `connectToCore()` after `disconnect()`
    // can re-enter the reconnect state machine cleanly.
    this.fatalLatched = false;
  }
}
