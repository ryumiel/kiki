/**
 * WebSocket test client for Core IPC e2e tests.
 * Follows the server-first handshake pattern from trigger-tool.ts.
 * Validates responses against contracts/tool-response.schema.json.
 */

import { randomUUID } from "node:crypto";
import type { ValidateFunction } from "ajv";
import Ajv2020 from "ajv/dist/2020";
import addFormats from "ajv-formats";
import WebSocket from "ws";
import {
  CONTRACT_VERSION,
  type Intent,
  type ToolRequest,
  type ToolResponse,
} from "../../../src/contracts/index";

const { loadSchema } = require("../../../scripts/load-schema");

const DEFAULT_CORE_URL = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const DEFAULT_TOOL_TIMEOUT_MS = 10_000;
const CONTEXT_ID = "e2e-test";

export class WsTestClient {
  private ws: WebSocket | null = null;
  private handshakeDone = false;
  private pendingRequests = new Map<
    string,
    {
      resolve: (resp: ToolResponse) => void;
      reject: (err: Error) => void;
      timeout: ReturnType<typeof setTimeout>;
    }
  >();
  private responseValidator: ValidateFunction;
  private url: string;

  constructor(url: string = DEFAULT_CORE_URL) {
    this.url = url;
    const ajv = new Ajv2020({ allErrors: true });
    addFormats(ajv);
    this.responseValidator = ajv.compile(
      loadSchema("tool-response.schema.json"),
    );
  }

  /**
   * Connect to Core, wait for server handshake, reply with agent handshake.
   * Resolves once the handshake exchange is complete.
   */
  async connect(): Promise<void> {
    return new Promise((resolve, reject) => {
      this.ws = new WebSocket(this.url);

      this.ws.on("error", (err) => {
        if (!this.handshakeDone) reject(err);
      });

      this.ws.on("close", () => {
        this.rejectAllPending("Connection closed");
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
    this.handshakeDone = false;
    this.rejectAllPending("Client disconnected");
  }

  /**
   * Send a tool_request and wait for the matching tool_response.
   * Uses trace_id correlation. Validates response against JSON schema.
   */
  async sendToolRequest(
    intent: Intent,
    payload: Record<string, unknown> = {},
    timeoutMs: number = DEFAULT_TOOL_TIMEOUT_MS,
  ): Promise<ToolResponse> {
    if (!this.ws || this.ws.readyState !== WebSocket.OPEN) {
      throw new Error("WebSocket not connected");
    }
    if (!this.handshakeDone) {
      throw new Error("Handshake not completed");
    }

    const traceId = randomUUID();
    const request: ToolRequest = {
      version: CONTRACT_VERSION,
      intent,
      payload,
      context_id: CONTEXT_ID,
      trace_id: traceId,
      timestamp: new Date().toISOString(),
    };

    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pendingRequests.delete(traceId);
        reject(
          new Error(
            `Tool request timed out after ${timeoutMs}ms (intent: ${intent})`,
          ),
        );
      }, timeoutMs);

      this.pendingRequests.set(traceId, { resolve, reject, timeout: timer });

      this.ws?.send(JSON.stringify({ type: "tool_request", payload: request }));
    });
  }

  private handleMessage(
    data: string,
    onHandshake?: (value: undefined) => void,
  ): void {
    let msg: {
      type: string;
      payload?: ToolResponse;
      role?: string;
      timestamp?: string;
    };
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }

    switch (msg.type) {
      case "handshake":
        if (!this.handshakeDone) {
          this.ws?.send(
            JSON.stringify({
              type: "handshake",
              version: CONTRACT_VERSION,
              role: "rio",
            }),
          );
          this.handshakeDone = true;
          onHandshake?.();
        }
        break;

      case "health":
        this.ws?.send(
          JSON.stringify({ type: "health_ack", timestamp: msg.timestamp }),
        );
        break;

      case "tool_response":
        this.handleToolResponse(msg.payload);
        break;
    }
  }

  private handleToolResponse(payload: ToolResponse | undefined): void {
    if (!payload) return;

    const valid = this.responseValidator(payload);
    if (!valid) {
      const errors = this.responseValidator.errors
        ?.map((e) => `${e.instancePath} ${e.message}`)
        .join("; ");
      console.warn(`[WsTestClient] Schema validation failed: ${errors}`);
    }

    const traceId = payload.trace_id;
    if (traceId && this.pendingRequests.has(traceId)) {
      const pending = this.pendingRequests.get(traceId);
      if (!pending) {
        return;
      }
      clearTimeout(pending.timeout);
      this.pendingRequests.delete(traceId);
      pending.resolve(payload);
    }
  }

  private rejectAllPending(reason: string): void {
    for (const [, pending] of this.pendingRequests) {
      clearTimeout(pending.timeout);
      pending.reject(new Error(reason));
    }
    this.pendingRequests.clear();
  }
}
