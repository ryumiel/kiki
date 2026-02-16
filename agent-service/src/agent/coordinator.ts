import { randomUUID } from "crypto";
import WebSocket from "ws";

import { CONTRACT_VERSION, Intent, ToolRequest, ToolResponse, BlockedReason } from "../contracts/index";
import { encodeBinaryAudioFrame, MSG_TYPE_AUDIO_DATA } from "../transport/binary-audio";

export type ToolRequestCallback = (request: ToolRequest) => void;
export type ToolResponseHandler = (response: ToolResponse) => void;

/**
 * Determines the input source ("radio" or "ics") for an intent.
 * 
 * Priority:
 * 1. If intent starts with "JESTER." → "ics"
 * 2. If intent starts with "COMMS.GROUND_" → "ics"
 * 3. Otherwise → "radio"
 */
export function determineInputSource(intent: Intent): "radio" | "ics" {
  const intentStr = intent as string;
  
  if (intentStr.startsWith("JESTER.")) {
    return "ics";
  }
  
  if (intentStr.startsWith("COMMS.GROUND_")) {
    return "ics";
  }
  
  return "radio";
}

type InternalToolResponse = Omit<ToolResponse, "blockedReason"> & {
  blockedReason?: BlockedReason | "CORE_UNAVAILABLE" | "TIMEOUT" | "INTENT_NOT_ALLOWLISTED" | "RADIO_NOT_SELECTED" | "FREQ_MISMATCH" | null;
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
  private reconnectInterval: NodeJS.Timeout | null = null;

  constructor(coreUrl: string = "ws://127.0.0.1:7200") {
    this.coreUrl = coreUrl;
  }

  async connectToCore(): Promise<void> {
    return new Promise((resolve, reject) => {
      this.coreSocket = new WebSocket(this.coreUrl);

      this.coreSocket.on("open", () => {
        console.log("[AgentCoordinator] Connected to core");
        this.sendHandshake();
        resolve();
      });

      this.coreSocket.on("error", (error) => {
        console.error("[AgentCoordinator] Core connection error:", error.message);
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
        })
      );
    }
  }

  private scheduleReconnect(): void {
    if (this.reconnectInterval) return;

    this.reconnectInterval = setInterval(() => {
      console.log("[AgentCoordinator] Attempting reconnect to core...");
      this.connectToCore()
        .then(() => {
          if (this.reconnectInterval) {
            clearInterval(this.reconnectInterval);
            this.reconnectInterval = null;
          }
        })
        .catch(() => {});
    }, 5000);
  }

  private handleCoreMessage(data: string): void {
    try {
      const message = JSON.parse(data) as { type: string; payload?: ToolResponse };

      if (message.type === "tool_response" && message.payload) {
        const traceId = message.payload.traceId;
        if (traceId && this.pendingRequests.has(traceId)) {
          const pending = this.pendingRequests.get(traceId)!;
          clearTimeout(pending.timeout);
          this.pendingRequests.delete(traceId);
          pending.resolve(message.payload);
        }
      }
    } catch (error) {
      console.error("[AgentCoordinator] Failed to parse core message:", error);
    }
  }

  async sendToolRequest(
    intent: Intent,
    args: Record<string, unknown>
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

    const traceId = randomUUID();
    const inputSource = determineInputSource(intent);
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
        })
      );

      console.log(`[AgentCoordinator] Sent tool request: ${intent}`, payload);
    });
  }

  sendAudioResponse(audio: string, sampleRate: number, isFinal: boolean): void {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    const pcm16Bytes = audio ? Buffer.from(audio, "base64") : Buffer.alloc(0);
    const frame = encodeBinaryAudioFrame(MSG_TYPE_AUDIO_DATA, sampleRate, isFinal, pcm16Bytes);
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
      })
    );
  }

  sendAgentStatus(state: "idle" | "listening" | "processing" | "responding"): void {
    if (!this.coreSocket || this.coreSocket.readyState !== WebSocket.OPEN) {
      return;
    }

    this.coreSocket.send(
      JSON.stringify({
        type: "agent_status",
        state,
      })
    );
  }

  disconnect(): void {
    if (this.reconnectInterval) {
      clearInterval(this.reconnectInterval);
      this.reconnectInterval = null;
    }
    if (this.coreSocket) {
      this.coreSocket.close();
      this.coreSocket = null;
    }
    for (const [, pending] of this.pendingRequests) {
      clearTimeout(pending.timeout);
    }
    this.pendingRequests.clear();
  }
}
