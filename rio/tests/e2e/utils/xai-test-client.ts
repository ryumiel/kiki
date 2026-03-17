/**
 * xAI Realtime test client for e2e tests.
 * Lightweight wrapper that connects to xAI Realtime API, waits for
 * session.updated before allowing sendText(), and captures function_call events.
 * Built directly on WebSocket rather than wrapping XaiRealtimeClient
 * because we need access to session.updated gating (private in production class).
 */
import WebSocket from "ws";

export type FunctionCallResult = {
  name: string;
  args: Record<string, unknown>;
  callId: string;
};

const DEFAULT_TIMEOUT_MS = 30_000;

export class XaiTestClient {
  private ws: WebSocket | null = null;
  private sessionReady = false;
  private pendingFunctionCall: {
    resolve: (result: FunctionCallResult) => void;
    reject: (err: Error) => void;
    timeout: ReturnType<typeof setTimeout>;
  } | null = null;

  private apiKey: string;
  private model: string;

  constructor(apiKey?: string, model: string = "grok-2-realtime") {
    const key = apiKey || process.env.XAI_API_KEY;
    if (!key) throw new Error("XAI_API_KEY required for XaiTestClient");
    this.apiKey = key;
    this.model = model;
  }

  /**
   * Connect to xAI Realtime API and wait for session.updated
   * before resolving, ensuring sendText() is safe to call.
   */
  async connect(): Promise<void> {
    const url = `wss://api.x.ai/v1/realtime?model=${this.model}`;

    return new Promise((resolve, reject) => {
      this.ws = new WebSocket(url, {
        headers: {
          Authorization: `Bearer ${this.apiKey}`,
          "OpenAI-Beta": "realtime=v1",
        },
      });

      this.ws.on("open", () => {
        this.sendSessionConfig();
      });

      this.ws.on("error", (err) => {
        if (!this.sessionReady) reject(err);
      });

      this.ws.on("close", () => {
        if (this.pendingFunctionCall) {
          this.pendingFunctionCall.reject(new Error("Connection closed"));
          this.pendingFunctionCall = null;
        }
      });

      this.ws.on("message", (data) => {
        this.handleMessage(data.toString(), resolve);
      });
    });
  }

  disconnect(): void {
    if (this.ws) {
      this.ws.close();
      this.ws = null;
    }
    this.sessionReady = false;
    if (this.pendingFunctionCall) {
      clearTimeout(this.pendingFunctionCall.timeout);
      this.pendingFunctionCall.reject(new Error("Client disconnected"));
      this.pendingFunctionCall = null;
    }
  }

  /**
   * Send text input and wait for a function_call response.
   * Rejects if xAI responds with text instead of a function_call,
   * or if the timeout expires.
   */
  async sendTextAndWaitForFunctionCall(
    text: string,
    timeoutMs: number = DEFAULT_TIMEOUT_MS,
  ): Promise<FunctionCallResult> {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
      throw new Error("WebSocket not connected");
    }
    if (!this.sessionReady) {
      throw new Error("Session not ready — wait for connect() to resolve");
    }

    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingFunctionCall = null;
        reject(new Error(`No function_call received within ${timeoutMs}ms`));
      }, timeoutMs);

      this.pendingFunctionCall = { resolve, reject, timeout: timer };

      this.send({
        type: "conversation.item.create",
        item: {
          type: "message",
          role: "user",
          content: [{ type: "input_text", text }],
        },
      });
      this.send({ type: "response.create" });
    });
  }

  private sendSessionConfig(): void {
    this.send({
      type: "session.update",
      session: {
        model: this.model,
        modalities: ["text"],
        instructions:
          "You are a naval aviation voice assistant for F-14 Tomcat. " +
          "Extract intents and call the appropriate function. " +
          "Never respond with text — always use a function call.",
        tools: [
          {
            type: "function",
            name: "execute_comm",
            description: "Execute a radio communication in DCS",
            parameters: {
              type: "object",
              properties: {
                intent: {
                  type: "string",
                  enum: [
                    "COMMS.TANKER_REQUEST_REFUEL",
                    "COMMS.BALL_CALL",
                    "COMMS.MARSHAL_CHECKIN",
                    "COMMS.TANKER_READY_PRECONTACT",
                    "COMMS.TANKER_REFUELING_COMPLETE",
                    "COMMS.AWACS_DECLARE",
                    "COMMS.AWACS_PICTURE",
                    "COMMS.ATC_INBOUND",
                    "COMMS.ATC_TOWER_REQUEST_TAKEOFF",
                    "COMMS.WINGMAN_REJOIN",
                    "COMMS.WINGMAN_ATTACK",
                    "COMMS.GROUND_POWER_ON",
                  ],
                },
                recipient: { type: "string" },
                callsign: { type: "string" },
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
                  enum: ["startup", "takeoff", "landing", "refuel"],
                },
                action: {
                  type: "string",
                  enum: ["start", "advance", "abort"],
                },
              },
              required: ["checklist_id", "action"],
            },
          },
          {
            type: "function",
            name: "system_action",
            description: "Execute a system action",
            parameters: {
              type: "object",
              properties: {
                action: {
                  type: "string",
                  enum: ["reset_seat", "toggle_perf_overlay"],
                },
              },
              required: ["action"],
            },
          },
        ],
      },
    });
  }

  private handleMessage(
    data: string,
    onSessionReady?: (value: undefined) => void,
  ): void {
    let event: Record<string, unknown>;
    try {
      event = JSON.parse(data);
    } catch {
      return;
    }

    const eventType = event.type as string;

    switch (eventType) {
      case "session.updated":
        this.sessionReady = true;
        onSessionReady?.();
        break;

      case "response.function_call_arguments.done": {
        const pending = this.pendingFunctionCall;
        if (pending) {
          this.pendingFunctionCall = null;
          try {
            const args = JSON.parse(event.arguments as string) as Record<
              string,
              unknown
            >;
            clearTimeout(pending.timeout);
            pending.resolve({
              name: event.name as string,
              args,
              callId: event.call_id as string,
            });
          } catch (err) {
            clearTimeout(pending.timeout);
            pending.reject(
              new Error(`Failed to parse function_call args: ${err}`),
            );
          }
        }
        break;
      }

      case "response.text.done":
        if (this.pendingFunctionCall) {
          clearTimeout(this.pendingFunctionCall.timeout);
          this.pendingFunctionCall.reject(
            new Error("xAI returned text instead of function_call"),
          );
          this.pendingFunctionCall = null;
        }
        break;

      case "error":
        if (this.pendingFunctionCall) {
          clearTimeout(this.pendingFunctionCall.timeout);
          this.pendingFunctionCall.reject(
            new Error(`xAI error: ${JSON.stringify(event.error)}`),
          );
          this.pendingFunctionCall = null;
        }
        break;
    }
  }

  private send(payload: unknown): void {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(payload));
    }
  }
}
