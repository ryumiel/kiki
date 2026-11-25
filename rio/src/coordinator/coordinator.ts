import { randomUUID } from "node:crypto";
import WebSocket from "ws";
import type { Binding, CallabilityEntry } from "../contracts/generated-types";
import {
  type BlockedReason,
  CONTRACT_VERSION,
  type Intent,
  type ToolRequest,
  type ToolResponse,
} from "../contracts/index";
import { createLogger } from "../logging";
import { ReconnectBackoff } from "../transport/reconnect-backoff";
import { reloadIpcToken } from "../transport/token";
import { createToolSchemaValidator } from "../validation/tool-schema";
import { OwnedAudioConnection, type OwnedAudioEvent } from "./owned-audio";

const log = createLogger("rio:coordinator");

export type { CallabilityEntry } from "../contracts/generated-types";

export type ToolRequestCallback = (request: ToolRequest) => void;
export type ToolResponseHandler = (response: ToolResponse) => void;
export interface DispatchAuthority {
  expectedContext?: Binding;
  authorized(): boolean;
  onSent(traceId: string): void;
}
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

export type InternalToolResponse = Omit<
  ToolResponse,
  "blocked_reason" | "outcome"
> & {
  outcome?: ToolResponse["outcome"] | "rejected" | "unknown";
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
  private readonly validator = createToolSchemaValidator();
  private authenticated = false;
  private connectionGeneration = 0;
  private handshakeResolve: (() => void) | null = null;
  private healthNonce = "";
  private compatible = false;
  private heartbeat: NodeJS.Timeout | null = null;
  private lastHealthAck = 0;
  private connectionCallback: (ready: boolean) => void = () => {};
  private explicitToken = false;
  private requestTimeoutMs = 10_000;
  private coreSocket: WebSocket | null = null;
  private audioSocket: WebSocket | null = null;
  private ownedAudio: OwnedAudioConnection | null = null;
  private ownedAudioCallback: (event: OwnedAudioEvent) => void = () => {};
  private lastAudioRequest = 0;
  private audioWsPort: number | null = null;
  private readonly audioDiagnostics = {
    framesSent: 0,
    pcmBytesSent: 0,
    unavailableFrames: 0,
    sendErrors: 0,
    maxBufferedBytes: 0,
  };
  private lastAudioDiagnosticMs: number | null = null;

  private reportAudioDelivery(reason: string, terminal = false): void {
    const now = performance.now();
    if (
      !terminal &&
      this.lastAudioDiagnosticMs !== null &&
      now - this.lastAudioDiagnosticMs < 5_000
    )
      return;
    this.lastAudioDiagnosticMs = now;
    log.info(
      { reason, ...this.audioDiagnostics },
      "Audio delivery diagnostics (coordinator lifetime)",
    );
  }
  private pendingRequests: Map<string, PendingRequest> = new Map();
  private coreUrl: string;
  private audioUrl: string | null;
  private readonly controlOnly: boolean;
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
    options?: {
      token?: string | null;
      audioUrl?: string | null;
      /** The Frontend voice route owns its media. Other callers retain Core audio. */
      controlOnly?: boolean;
      requestTimeoutMs?: number;
    },
  ) {
    this.coreUrl = coreUrl;
    this.audioUrl = options?.audioUrl ?? null;
    this.controlOnly = options?.controlOnly ?? false;
    this.token = options?.token ?? null;
    this.explicitToken = options?.token != null;
    this.requestTimeoutMs = options?.requestTimeoutMs ?? 10_000;
    const flag = process.env.RIO_ENABLE_CAPABILITY_STREAM;
    this.capabilityStreamEnabled =
      !!flag && ["1", "true", "yes", "on"].includes(flag.toLowerCase());
  }

  async connectToCore(): Promise<void> {
    if (!this.explicitToken) this.token = reloadIpcToken();
    // Reset fatal latch on every entry so a manual reconnect after a fatal
    // works cleanly. Matches the pattern in xai-realtime.ts:connect().
    const generation = ++this.connectionGeneration;
    if (this.coreSocket) {
      this.coreSocket.close();
      this.coreSocket = null;
    }
    this.failPending();
    this.stopHeartbeat();
    this.authenticated = false;
    this.compatible = false;
    this.capabilityStale = true;
    this.fatalLatched = false;
    this.controlBackoff.resume();
    // Reset the open-timestamp so a pre-handshake failure in this cycle
    // cannot synthesize a duration from a prior session's `open`.
    this.controlConnectedAtMs = null;
    return new Promise((resolve, reject) => {
      const socket = new WebSocket(this.coreUrl, {
        maxPayload: 256 * 1024,
        handshakeTimeout: 5000,
      });
      this.coreSocket = socket;
      const timer = setTimeout(() => {
        socket.terminate();
        reject(new Error("Core authentication timeout"));
      }, 5000);
      this.handshakeResolve = () => {
        clearTimeout(timer);
        resolve();
      };
      socket.once("close", () => {
        clearTimeout(timer);
        reject(new Error("Core closed before authentication"));
      });

      this.coreSocket.on("open", () => {
        this.controlConnectedAtMs = Date.now();
        log.info("Connected to core");
        this.sendHandshake();
      });

      this.coreSocket.on("error", (error) => {
        log.error({ err: error }, "Core connection error");
        reject(error);
      });

      this.coreSocket.on("close", () => {
        if (generation !== this.connectionGeneration) return;
        this.authenticated = false;
        this.stopHeartbeat();
        this.capabilityStale = true;
        this.failPending();
        this.connectionCallback(false);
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
          this.ownedAudio?.close();
          this.ownedAudio = null;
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
        if (generation === this.connectionGeneration)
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

      this.healthNonce = new Date().toISOString();
      this.coreSocket.send(
        JSON.stringify({ type: "health", timestamp: this.healthNonce }),
      );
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
      if (!this.explicitToken) this.token = reloadIpcToken();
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
    this.stopHeartbeat();
    this.authenticated = false;
    this.failPending();
    this.connectionCallback(false);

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
   *                            Per docs/adr/ipc-authentication.md the Core token is one-shot per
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
    if (this.controlOnly) return;
    // Re-enable audio backoff scheduling on every entry. Mirrors
    // xai-realtime.ts:connect()'s resume() call — does NOT touch the stored
    // delay, so a caller-driven reconnect mid-cycle preserves the
    // escalation ladder.
    this.audioBackoff.resume();
    // Reset the open-timestamp so a pre-handshake failure in this cycle
    // cannot synthesize a duration from a prior session's `open`.
    this.audioConnectedAtMs = null;

    if (this.audioSocket) {
      this.ownedAudio?.close();
      this.ownedAudio = null;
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

    const socket = this.audioSocket;
    const owned = new OwnedAudioConnection(
      socket,
      () => {
        ++this.audioDiagnostics.sendErrors;
        this.reportAudioDelivery("send_error", true);
      },
      (event) => {
        if (this.ownedAudio === owned) this.ownedAudioCallback(event);
      },
    );
    this.ownedAudio = owned;
    socket.on("open", () => {
      if (this.audioSocket !== socket) return;
      this.audioConnectedAtMs = Date.now();
      log.info("Audio socket connected");
      const msg: Record<string, unknown> = {
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "rio_audio",
        audio_output_version: 1,
      };
      if (this.token) {
        msg.auth_token = this.token;
      }
      socket.send(JSON.stringify(msg));
      this.audioBackoff.markStable();
    });

    socket.on("error", (error) => {
      if (this.audioSocket !== socket) return;
      log.error({ err: error }, "Audio socket error");
    });

    socket.on("close", () => {
      if (this.audioSocket !== socket) return;
      if (this.ownedAudio === owned) this.ownedAudio = null;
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
        timestamp?: string;
      };

      if (
        message.type === "health_ack" &&
        this.compatible &&
        message.timestamp === this.healthNonce
      ) {
        this.lastHealthAck = Date.now();
        if (this.authenticated) return;
        this.authenticated = true;
        this.heartbeat = setInterval(() => {
          if (Date.now() - this.lastHealthAck > 15_000) {
            this.coreSocket?.terminate();
            return;
          }
          this.healthNonce = new Date().toISOString();
          if (this.coreSocket?.readyState === WebSocket.OPEN)
            this.coreSocket.send(
              JSON.stringify({ type: "health", timestamp: this.healthNonce }),
            );
        }, 5000);
        this.handshakeResolve?.();
        this.handshakeResolve = null;
        this.connectionCallback(true);
        if (this.capabilityStreamEnabled)
          this.requestCapabilitySnapshot("session_start");
        return;
      }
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
          // A malformed version cannot establish protocol compatibility.
          log.warn(
            { version: message.version },
            "Core handshake version field is not a string; control and audio remain disabled",
          );
        }
        this.compatible = message.version === CONTRACT_VERSION;
        if (!this.compatible) {
          this.authenticated = false;
          this.stopHeartbeat();
          this.failPending();
          this.connectionCallback(false);
          return;
        }
        if (this.controlOnly) return;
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
        if (
          !this.validator.validateResponse(message.payload) ||
          message.payload.version !== CONTRACT_VERSION
        )
          return;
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

  getCapabilityHints(): {
    stale: boolean;
    entries: readonly CallabilityEntry[];
  } {
    return {
      stale: !this.isReady() || this.capabilityStale,
      entries: [...this.capabilityMirror.values()],
    };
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
    authority?: DispatchAuthority,
  ): Promise<InternalToolResponse> {
    if (
      !this.authenticated ||
      !this.coreSocket ||
      this.coreSocket.readyState !== WebSocket.OPEN ||
      this.pendingRequests.size >= 32 ||
      this.coreSocket.bufferedAmount > 256 * 1024
    ) {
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
    const checklistIntent =
      (intent as string).startsWith("CHK.") ||
      (intent as string).startsWith("CHECKLIST.");
    const payload = checklistIntent
      ? args
      : {
          ...args,
          input:
            intent === "COMMS.GROUND_POWER_ON"
              ? "ics"
              : this.resolveInputSource(intent),
        };

    const request: ToolRequest = {
      version: CONTRACT_VERSION,
      intent,
      payload,
      context_id: authority?.expectedContext
        ? "rio-context-v1"
        : "rio-conversation",
      ...(authority?.expectedContext
        ? { expected_context: authority.expectedContext }
        : {}),
      trace_id: traceId,
      timestamp: new Date().toISOString(),
    };

    if (!this.validator.validateRequest(request))
      throw new Error(
        `Invalid Core request: ${this.validator.requestErrors().join(", ")}`,
      );
    // The check is adjacent to the actual socket send. A queued native
    // proposal whose operation was retired has no Core side effect.
    if (authority && !authority.authorized())
      return {
        version: CONTRACT_VERSION,
        executed: false,
        blocked_reason: "CORE_UNAVAILABLE",
        timestamp: new Date().toISOString(),
      };
    const socket = this.coreSocket;
    if (!socket || socket.readyState !== WebSocket.OPEN)
      return {
        version: CONTRACT_VERSION,
        executed: false,
        blocked_reason: "CORE_UNAVAILABLE",
        timestamp: new Date().toISOString(),
      };
    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pendingRequests.delete(traceId);
        resolve({
          version: CONTRACT_VERSION,
          executed: false,
          blocked_reason: "TIMEOUT",
          outcome: "unknown",
          trace_id: traceId,
          timestamp: new Date().toISOString(),
        });
      }, this.requestTimeoutMs);

      this.pendingRequests.set(traceId, { resolve, reject, timeout });

      try {
        socket.send(
          JSON.stringify({
            type: "tool_request",
            payload: request,
          }),
        );
        authority?.onSent(traceId);
      } catch (error) {
        clearTimeout(timeout);
        this.pendingRequests.delete(traceId);
        reject(error);
        return;
      }

      log.info({ intent, payload }, "Sent tool request");
    });
  }

  beginAudio(token: string): boolean {
    const request = Number(token);
    if (
      !Number.isSafeInteger(request) ||
      request <= this.lastAudioRequest ||
      String(request) !== token
    )
      return false;
    this.lastAudioRequest = request;
    const admitted = this.ownedAudio?.begin(token) ?? false;
    if (!admitted) {
      ++this.audioDiagnostics.unavailableFrames;
      this.reportAudioDelivery("socket_unavailable", true);
    }
    return admitted;
  }

  get audioConnectionId(): string | null {
    return this.isReady() ? (this.ownedAudio?.connectionId ?? null) : null;
  }

  onOwnedAudioEvent(callback: (event: OwnedAudioEvent) => void): void {
    this.ownedAudioCallback = callback;
  }
  appendAudio(token: string, bytes: Buffer): void {
    if (!this.ownedAudio?.data(token, bytes)) return;
    ++this.audioDiagnostics.framesSent;
    this.audioDiagnostics.pcmBytesSent += bytes.length;
    this.audioDiagnostics.maxBufferedBytes = Math.max(
      this.audioDiagnostics.maxBufferedBytes,
      this.audioSocket?.bufferedAmount ?? 0,
    );
    this.reportAudioDelivery("progress");
  }
  finishAudio(token: string): void {
    if (this.ownedAudio?.final(token))
      this.reportAudioDelivery("sender_final", true);
  }
  abortAudio(token: string, reason: "interrupted" | "incomplete"): void {
    this.ownedAudio?.abort(token, reason);
  }
  retireAudio(key: string): boolean {
    return this.ownedAudio?.retire(key) ?? false;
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

  private stopHeartbeat(): void {
    if (this.heartbeat) clearInterval(this.heartbeat);
    this.heartbeat = null;
  }
  isReady(): boolean {
    return this.authenticated;
  }
  onConnectionChanged(callback: (ready: boolean) => void): void {
    this.connectionCallback = callback;
  }
  private failPending(): void {
    for (const [traceId, pending] of this.pendingRequests) {
      clearTimeout(pending.timeout);
      pending.resolve({
        version: CONTRACT_VERSION,
        executed: false,
        blocked_reason: "CORE_UNAVAILABLE",
        outcome: "unknown",
        trace_id: traceId,
      });
    }
    this.pendingRequests.clear();
  }

  disconnect(): void {
    ++this.connectionGeneration;
    this.stopHeartbeat();
    this.authenticated = false;
    this.failPending();
    this.connectionCallback(false);
    this.controlBackoff.stop();
    this.audioBackoff.stop();
    if (this.audioSocket) {
      this.ownedAudio?.close();
      this.ownedAudio = null;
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
