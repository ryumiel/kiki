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
import { reloadIpcToken } from "../transport/token";

const log = createLogger("rio:coordinator");

export type { CallabilityEntry } from "../contracts/generated-types";

export type ToolRequestCallback = (request: ToolRequest) => void;
export type ToolResponseHandler = (response: ToolResponse) => void;

type InternalToolResponse = Omit<ToolResponse, "blockedReason"> & {
  blockedReason?:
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
  private audioReconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private audioReconnectDelay = 3000;
  private pendingRequests: Map<string, PendingRequest> = new Map();
  private coreUrl: string;
  private audioUrl: string | null;
  private reconnectTimer: NodeJS.Timeout | null = null;
  private reconnectDelay = 3000;
  private shouldReconnect = false;
  private capabilityMirror: Map<string, CallabilityEntry> = new Map();
  private capabilitySeq = 0;
  private capabilityStale = true;
  private capabilityStreamEnabled: boolean;
  private unknownInputFallbackWarned: Set<string> = new Set();
  private token: string | null;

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
    this.shouldReconnect = true;
    return new Promise((resolve, reject) => {
      this.coreSocket = new WebSocket(this.coreUrl);

      this.coreSocket.on("open", () => {
        log.info("Connected to core");
        this.sendHandshake();
        resolve();
      });

      this.coreSocket.on("error", (error) => {
        log.error({ err: error }, "Core connection error");
        reject(error);
      });

      this.coreSocket.on("close", () => {
        log.info("Core connection closed");
        // Audio is subordinate to control; tear it down
        if (this.audioSocket) {
          this.audioSocket.removeAllListeners();
          this.audioSocket.close();
          this.audioSocket = null;
        }
        if (this.audioReconnectTimer) {
          clearTimeout(this.audioReconnectTimer);
          this.audioReconnectTimer = null;
        }
        this.audioWsPort = null;
        this.scheduleReconnect();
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

  private scheduleReconnect(): void {
    if (!this.shouldReconnect) return;
    if (this.reconnectTimer) return;

    const delay = this.reconnectDelay;
    this.reconnectDelay = Math.min(this.reconnectDelay * 1.5, 30000);

    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      log.info("Attempting reconnect to core...");
      // Re-read token in case it was written after initial startup
      this.token = reloadIpcToken();
      this.connectToCore()
        .then(() => {
          this.reconnectDelay = 3000;
        })
        .catch(() => {
          this.scheduleReconnect();
        });
    }, delay);
  }

  private connectAudioSocket(): void {
    if (this.audioSocket) {
      this.audioSocket.removeAllListeners();
      this.audioSocket.close();
      this.audioSocket = null;
    }

    let audioWsUrl: string;
    if (this.audioUrl) {
      audioWsUrl = this.audioUrl;
    } else if (this.audioWsPort) {
      const parsed = new URL(this.coreUrl);
      parsed.port = String(this.audioWsPort);
      audioWsUrl = parsed.toString();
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
      this.audioReconnectDelay = 3000;
    });

    this.audioSocket.on("error", (error) => {
      log.error({ err: error }, "Audio socket error");
    });

    this.audioSocket.on("close", () => {
      log.info("Audio socket closed");
      this.audioSocket = null;
      this.scheduleAudioReconnect();
    });
  }

  private scheduleAudioReconnect(): void {
    if (!this.shouldReconnect) return;
    if (this.audioReconnectTimer) return;
    // Do not attempt audio reconnect if control socket is disconnected
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    const delay = this.audioReconnectDelay;
    this.audioReconnectDelay = Math.min(this.audioReconnectDelay * 1.5, 30000);

    this.audioReconnectTimer = setTimeout(() => {
      this.audioReconnectTimer = null;
      log.info("Attempting audio socket reconnect...");
      this.connectAudioSocket();
    }, delay);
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
      };

      if (message.type === "handshake" && message.role === "core") {
        if (typeof message.audio_ws_port === "number") {
          this.audioWsPort = message.audio_ws_port;
          log.info(
            { audioWsPort: this.audioWsPort },
            "Discovered audio WS port from handshake",
          );
          this.connectAudioSocket();
        } else {
          log.info(
            "Core handshake did not include audio_ws_port; audio on control socket",
          );
        }
        return;
      }

      if (message.type === "tool_response" && message.payload) {
        const traceId = message.payload.traceId;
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
        blockedReason: "CORE_UNAVAILABLE",
        traceId: randomUUID(),
        timestamp: new Date().toISOString(),
      };
    }

    if (this.capabilityStreamEnabled) {
      if (this.capabilityStale) {
        if (!(intent as string).startsWith("SYS.")) {
          return {
            version: CONTRACT_VERSION,
            executed: false,
            blockedReason: "INTENT_NOT_ALLOWLISTED",
            traceId: randomUUID(),
            timestamp: new Date().toISOString(),
          };
        }
      } else {
        const capability = this.capabilityMirror.get(intent as string);
        if (!capability || !capability.callable) {
          return {
            version: CONTRACT_VERSION,
            executed: false,
            blockedReason:
              (capability?.blocked_reason as InternalToolResponse["blockedReason"]) ??
              "INTENT_NOT_ALLOWLISTED",
            traceId: randomUUID(),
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
      contextId: "xai-voice",
      traceId,
      timestamp: new Date().toISOString(),
    };

    return new Promise((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pendingRequests.delete(traceId);
        resolve({
          version: CONTRACT_VERSION,
          executed: false,
          blockedReason: "TIMEOUT",
          traceId,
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
    const frame = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_DATA,
      sampleRate,
      isFinal,
      pcmBuffer,
    );

    // Prefer dedicated audio socket; fall back to control socket
    if (this.audioSocket?.readyState === WebSocket.OPEN) {
      this.audioSocket.send(frame);
      return;
    }
    // Fall back to control socket only when Core didn't advertise an audio
    // port (older Core that still accepts binary on :7200).
    if (
      this.audioWsPort === null &&
      this.coreSocket?.readyState === WebSocket.OPEN
    ) {
      this.coreSocket.send(frame);
      return;
    }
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
    this.shouldReconnect = false;
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.audioReconnectTimer) {
      clearTimeout(this.audioReconnectTimer);
      this.audioReconnectTimer = null;
    }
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
    this.reconnectDelay = 3000;
    this.audioReconnectDelay = 3000;
    this.audioWsPort = null;
    this.unknownInputFallbackWarned.clear();
  }
}
