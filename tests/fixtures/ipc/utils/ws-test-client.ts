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
} from "../../contracts/index";

const { loadSchema } = require("../../../../scripts/contracts/load-schema.js");

const DEFAULT_CORE_URL = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const DEFAULT_TOOL_TIMEOUT_MS = 10_000;
const DEFAULT_HANDSHAKE_TIMEOUT_MS = 5_000;
const CONTEXT_ID = "e2e-test";

export interface WsTestClientOptions {
  /** Client-to-server credentials; omitted when Core permits tokenless IPC. */
  authToken?: string;
  /** Bounds waiting for Core's required server-first handshake. */
  handshakeTimeoutMs?: number;
}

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
  private authToken: string | undefined;
  private handshakeTimeoutMs: number;
  private handshakeTimer: ReturnType<typeof setTimeout> | null = null;
  private rejectConnect: ((error: Error) => void) | null = null;

  constructor(
    url: string = DEFAULT_CORE_URL,
    options: WsTestClientOptions = {},
  ) {
    this.url = url;
    this.authToken = Object.hasOwn(options, "authToken")
      ? options.authToken
      : process.env.KIKI_IPC_TOKEN;
    this.handshakeTimeoutMs =
      options.handshakeTimeoutMs ?? DEFAULT_HANDSHAKE_TIMEOUT_MS;
    const ajv = new Ajv2020({ allErrors: true });
    addFormats(ajv);
    this.responseValidator = ajv.compile(
      loadSchema("tool-response.schema.json"),
    );
  }

  /**
   * Connect to Core, wait for its server-first handshake, then send Rio's
   * credentialed handshake. Resolves after that handshake is sent; a later
   * correlated tool response is the proof that the round trip succeeded.
   */
  async connect(): Promise<void> {
    return new Promise((resolve, reject) => {
      const settle = (error?: Error) => {
        if (this.handshakeTimer) {
          clearTimeout(this.handshakeTimer);
          this.handshakeTimer = null;
        }
        if (!this.rejectConnect) return;
        this.rejectConnect = null;
        if (error) {
          reject(error);
        } else {
          resolve();
        }
      };

      this.rejectConnect = (error) => settle(error);
      this.handshakeTimer = setTimeout(() => {
        settle(new Error("Timed out waiting for server handshake"));
        this.ws?.close();
      }, this.handshakeTimeoutMs);

      const socket = new WebSocket(this.url);
      this.ws = socket;

      socket.on("error", (err) => {
        if (!this.handshakeDone) settle(err);
      });

      socket.on("close", () => {
        this.rejectAllPending("Connection closed");
        if (!this.handshakeDone) {
          settle(new Error("Connection closed before server handshake"));
        }
      });

      socket.on("message", (data) => {
        this.handleMessage(
          data.toString(),
          () => settle(),
          (error) => settle(error),
        );
      });
    });
  }

  disconnect(): void {
    if (this.handshakeTimer) {
      clearTimeout(this.handshakeTimer);
      this.handshakeTimer = null;
    }
    this.rejectConnect?.(new Error("Client disconnected before handshake"));
    this.rejectConnect = null;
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
    onHandshakeError?: (error: Error) => void,
  ): void {
    let msg: {
      type: string;
      payload?: ToolResponse;
      role?: string;
      version?: string;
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
          if (msg.version !== CONTRACT_VERSION || msg.role !== "core") {
            onHandshakeError?.(new Error("Invalid server handshake from Core"));
            this.ws?.close();
            return;
          }

          const handshake: Record<string, string> = {
            type: "handshake",
            version: CONTRACT_VERSION,
            role: "rio",
          };
          if (this.authToken !== undefined) {
            handshake.auth_token = this.authToken;
          }

          this.ws?.send(JSON.stringify(handshake), (error) => {
            if (error) {
              onHandshakeError?.(error);
              return;
            }
            this.handshakeDone = true;
            onHandshake?.();
          });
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

    const traceId = payload.trace_id;
    const pending = traceId ? this.pendingRequests.get(traceId) : undefined;
    if (traceId && pending) {
      clearTimeout(pending.timeout);
      this.pendingRequests.delete(traceId);
    }

    if (!this.responseValidator(payload)) {
      const errors = this.responseValidator.errors
        ?.map((e) => `${e.instancePath || "/"} ${e.message}`)
        .join("; ");
      const message = `[WsTestClient] Schema validation failed: ${errors}`;
      if (pending) pending.reject(new Error(message));
      else console.warn(message);
      return;
    }

    pending?.resolve(payload);
  }

  private rejectAllPending(reason: string): void {
    for (const [, pending] of this.pendingRequests) {
      clearTimeout(pending.timeout);
      pending.reject(new Error(reason));
    }
    this.pendingRequests.clear();
  }
}
