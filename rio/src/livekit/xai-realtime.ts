import WebSocket from "ws";
import type { PttChannelContext } from "../transport/audio-ws";
import { buildChannelSystemPrompt } from "../transport/audio-ws";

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

  constructor(config: XaiRealtimeConfig) {
    this.config = config;
  }

  getStatus(): { state: XaiClientState; error: string | null } {
    return { state: this.state, error: this.lastError };
  }

  getIsResponding(): boolean {
    return this.isResponding;
  }

  async connect(): Promise<void> {
    const model = (this.config.model || DEFAULT_SESSION_CONFIG.model).trim();
    const url = `wss://api.x.ai/v1/realtime?model=${encodeURIComponent(model)}`;

    this.state = "connecting";

    return new Promise((resolve, reject) => {
      this.ws = new WebSocket(url, {
        headers: {
          Authorization: `Bearer ${this.config.apiKey}`,
        },
      });

      this.ws.on("open", () => {
        this.state = "connected";
        this.lastError = null;
        console.log("[xAI Realtime] Connected");
        this.sendSessionConfig();
        resolve();
      });

      this.ws.on("error", (error) => {
        this.state = "error";
        this.lastError = error.message;
        this.isResponding = false;
        this.pendingCommit = false;
        this.clearResponseTimer();
        if (this.responseDoneCallback) {
          this.responseDoneCallback();
        }
        console.error("[xAI Realtime] Error:", error.message);
        reject(error);
      });

      this.ws.on("close", (code, reason) => {
        this.state = "idle";
        this.isResponding = false;
        this.pendingCommit = false;
        this.clearResponseTimer();
        if (this.responseDoneCallback) {
          this.responseDoneCallback();
        }
        console.log(`[xAI Realtime] Closed: ${code} ${reason.toString()}`);
      });

      this.ws.on("message", (data) => {
        this.handleMessage(data.toString());
      });
    });
  }

  async disconnect(): Promise<void> {
    this.clearResponseTimer();
    this.isResponding = false;
    this.pendingCommit = false;
    if (this.responseDoneCallback) {
      this.responseDoneCallback();
    }
    if (this.ws) {
      this.ws.close();
      this.ws = null;
    }
    this.state = "idle";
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
      console.log(
        `[xAI] Send dropped: type=${eventType} ws=${this.ws ? `readyState=${this.ws.readyState}` : "null"}`,
      );
    }
  }

  private handleMessage(data: string): void {
    try {
      const event = JSON.parse(data) as Record<string, unknown>;
      const eventType = event.type as string;

      switch (eventType) {
        case "session.created":
          console.log("[xAI Realtime] Session created");
          break;

        case "session.updated":
          console.debug("[xAI Realtime] Session configured");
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
          console.log("[xAI Realtime] Audio response complete");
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
          console.debug("[xAI Realtime] Conversation item added:", event.item);
          break;

        case "response.done": {
          this.clearResponseTimer();
          const responseDone = event as ResponseDoneEvent;
          console.log(
            `[xAI] response.done: status=${responseDone.response?.status ?? "unknown"}`,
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
          console.error("[xAI Realtime] Error event:", event.error);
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
      console.error("[xAI Realtime] Failed to parse message:", error);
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
      console.log(`[xAI Realtime] Function call: ${name}`, args);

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
      console.error("[xAI Realtime] Function call error:", error);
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

      console.warn("[xAI] Response timeout (30s) - sending response.cancel");
      this.send({ type: "response.cancel" });
      this.cancelSent = true;

      this.responseTimer = setTimeout(() => {
        console.warn(
          "[xAI] Grace period expired - force resetting response state",
        );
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
    console.log(
      `[xAI] commitAndRespond: isResponding=${this.isResponding} pendingCommit=${this.pendingCommit}`,
    );
    if (this.isResponding) {
      this.pendingCommit = true;
      console.log(
        "[xAI] Queuing commit — waiting for current response to complete",
      );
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
