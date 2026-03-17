import { randomUUID } from "crypto";
import WebSocket from "ws";

import {
  type BlockedReason,
  CONTRACT_VERSION,
  type Intent,
  type ToolRequest,
  type ToolResponse,
} from "../contracts/index";
import {
  encodeBinaryAudioFrame,
  MSG_TYPE_AUDIO_DATA,
} from "../transport/binary-audio";

export type ToolRequestCallback = (request: ToolRequest) => void;
export type ToolResponseHandler = (response: ToolResponse) => void;

export type CallabilityEntry = {
  id: string;
  kind: "comms" | "jester" | "checklist" | "system";
  recipient_class?: string;
  routing_category?: string;
  callable: boolean;
  blocked_reason?: string;
  cooldown_remaining_ms?: number;
};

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

export class AgentCoordinator {
  private coreSocket: WebSocket | null = null;
  private pendingRequests: Map<string, PendingRequest> = new Map();
  private coreUrl: string;
  private reconnectTimer: NodeJS.Timeout | null = null;
  private reconnectDelay = 3000;
  private shouldReconnect = false;
  private capabilityMirror: Map<string, CallabilityEntry> = new Map();
  private capabilitySeq = 0;
  private capabilityDigest: string | null = null;
  private capabilityStale = true;
  private capabilityStreamEnabled: boolean;
  private unknownInputFallbackWarned: Set<string> = new Set();

  constructor(coreUrl: string = "ws://127.0.0.1:7200") {
    this.coreUrl = coreUrl;
    const flag = process.env.AGENT_ENABLE_CAPABILITY_STREAM;
    this.capabilityStreamEnabled =
      !!flag && ["1", "true", "yes", "on"].includes(flag.toLowerCase());
  }

  async connectToCore(): Promise<void> {
    this.shouldReconnect = true;
    return new Promise((resolve, reject) => {
      this.coreSocket = new WebSocket(this.coreUrl);

      this.coreSocket.on("open", () => {
        console.log("[AgentCoordinator] Connected to core");
        this.sendHandshake();
        resolve();
      });

      this.coreSocket.on("error", (error) => {
        console.error(
          "[AgentCoordinator] Core connection error:",
          error.message,
        );
        reject(error);
      });

      this.coreSocket.on("close", () => {
        console.log("[AgentCoordinator] Core connection closed");
        this.scheduleReconnect();
      });

      this.coreSocket.on("message", (data) => {
        this.handleCoreMessage(data.toString());
      });
    });
  }

  private sendHandshake(): void {
    if (this.coreSocket?.readyState === WebSocket.OPEN) {
      this.coreSocket.send(
        JSON.stringify({
          type: "handshake",
          version: CONTRACT_VERSION,
          role: "agent",
          capability_stream_v1: this.capabilityStreamEnabled,
        }),
      );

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
      console.log("[AgentCoordinator] Attempting reconnect to core...");
      this.connectToCore()
        .then(() => {
          this.reconnectDelay = 3000;
        })
        .catch(() => {
          this.scheduleReconnect();
        });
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
      };

      if (message.type === "tool_response" && message.payload) {
        const traceId = message.payload.traceId;
        if (traceId && this.pendingRequests.has(traceId)) {
          const pending = this.pendingRequests.get(traceId)!;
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
      console.error("[AgentCoordinator] Failed to parse core message:", error);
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
    digest: string,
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
    this.capabilityDigest = digest;
    this.capabilityStale = false;
  }

  private applyCapabilityDelta(
    seq: number,
    digest: string,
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
    this.capabilityDigest = digest;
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
      console.warn(
        `[AgentCoordinator] No capability metadata for intent '${intentId}', defaulting payload.input='radio'`,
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

      this.coreSocket!.send(
        JSON.stringify({
          type: "tool_request",
          payload: request,
        }),
      );

      console.log(`[AgentCoordinator] Sent tool request: ${intent}`, payload);
    });
  }

  sendAudioResponse(audio: string, sampleRate: number, isFinal: boolean): void {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    const pcm16Bytes = audio ? Buffer.from(audio, "base64") : Buffer.alloc(0);
    const frame = encodeBinaryAudioFrame(
      MSG_TYPE_AUDIO_DATA,
      sampleRate,
      isFinal,
      pcm16Bytes,
    );
    this.coreSocket.send(frame);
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

  sendAgentStatus(
    state: "idle" | "listening" | "processing" | "responding",
  ): void {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    this.coreSocket.send(
      JSON.stringify({
        type: "agent_status",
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
    this.capabilityDigest = null;
    this.capabilityStale = true;
    this.reconnectDelay = 3000;
    this.unknownInputFallbackWarned.clear();
  }
}
