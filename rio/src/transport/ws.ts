import { randomUUID } from "node:crypto";
import { WebSocketServer } from "ws";

import { recognizeIntent } from "../agent/intent";
import {
  CONTRACT_VERSION,
  type ToolRequest,
  type ToolResponse,
} from "../contracts/index";
import { createLogger } from "../logging";
import { createToolSchemaValidator } from "../validation/tool-schema";
import { resolveBindHost } from "./bind";
import { verifyToken } from "./token";

const log = createLogger("rio:transport-ws");

export type AgentEnvelope =
  | {
      type: "handshake";
      version: string;
      role: "agent" | "core";
      capability_stream_v1?: boolean;
      auth_token?: string;
    }
  | { type: "tool_request"; payload: ToolRequest }
  | { type: "tool_response"; payload: ToolResponse }
  | { type: "transcript"; text: string; speaker?: string; is_final?: boolean }
  | {
      type: "audio_response";
      audio: string;
      sample_rate: number;
      is_final: boolean;
      trace_id?: string;
    }
  | { type: "health"; timestamp: string }
  | { type: "health_ack"; timestamp: string }
  | {
      type: "capability_snapshot";
      seq: number;
      digest: string;
      entries: Array<Record<string, unknown>>;
    }
  | {
      type: "capability_delta";
      seq: number;
      digest: string;
      changed: Array<Record<string, unknown>>;
    }
  | { type: "capability_request"; reason: string };

export type AgentServerOptions = {
  port: number;
  token?: string | null;
};

const isHandshake = (
  message: AgentEnvelope,
): message is AgentEnvelope & { type: "handshake" } =>
  message.type === "handshake";

const isToolRequest = (
  message: AgentEnvelope,
): message is AgentEnvelope & { type: "tool_request" } =>
  message.type === "tool_request";

const isTranscript = (
  message: AgentEnvelope,
): message is AgentEnvelope & { type: "transcript" } =>
  message.type === "transcript";

const isHealth = (
  message: AgentEnvelope,
): message is AgentEnvelope & { type: "health" } => message.type === "health";

const isToolResponse = (
  message: AgentEnvelope,
): message is AgentEnvelope & { type: "tool_response" } =>
  message.type === "tool_response";

export const startAgentServer = ({ port, token }: AgentServerOptions): void => {
  const host = resolveBindHost();
  const server = new WebSocketServer({ host, port });
  const validator = createToolSchemaValidator();

  server.on("connection", (socket) => {
    const handshake: AgentEnvelope = {
      type: "handshake",
      version: CONTRACT_VERSION,
      role: "agent",
    };

    socket.send(JSON.stringify(handshake));

    let handshakeComplete = false;

    socket.on("message", (data) => {
      let parsed: unknown;
      try {
        parsed = JSON.parse(data.toString());
      } catch (err) {
        log.warn({ err }, "Failed to parse incoming message, dropping");
        return;
      }
      if (
        !parsed ||
        typeof parsed !== "object" ||
        typeof (parsed as { type?: unknown }).type !== "string"
      ) {
        return;
      }
      const payload = parsed as AgentEnvelope;

      if (token && !handshakeComplete && !isHandshake(payload)) {
        log.warn("IPC auth failed: message received before handshake");
        socket.close(1008, "Unauthorized");
        return;
      }

      if (isHandshake(payload)) {
        if (handshakeComplete) return; // already authenticated, ignore duplicate
        if (payload.version !== CONTRACT_VERSION) {
          socket.close(1008, "Version mismatch");
          return;
        }
        if (payload.role !== "core") {
          socket.close(1008, "Unexpected role");
          return;
        }
        if (token) {
          const provided =
            typeof payload.auth_token === "string" ? payload.auth_token : "";
          if (!verifyToken(token, provided)) {
            log.warn("IPC auth failed: invalid token");
            socket.close(1008, "Unauthorized");
            return;
          }
          log.debug("IPC auth succeeded");
        }
        handshakeComplete = true;
      }

      if (isTranscript(payload)) {
        const match = recognizeIntent(payload.text);

        if (match) {
          const request: ToolRequest = {
            version: CONTRACT_VERSION,
            intent: match.intent,
            payload: {
              transcript: payload.text,
              confidence: match.confidence,
              slots: match.slots,
              correctedLine: match.correctedLine,
              missingSlots: match.missingSlots,
            },
            contextId: "voice",
            traceId: randomUUID(),
            timestamp: new Date().toISOString(),
          };

          if (!validator.validateRequest(request)) {
            log.warn(
              { errors: validator.requestErrors() },
              "Tool request failed validation",
            );
            return;
          }

          socket.send(
            JSON.stringify({
              type: "tool_request",
              payload: request,
            } satisfies AgentEnvelope),
          );
        }

        return;
      }

      if (isHealth(payload)) {
        const response: AgentEnvelope = {
          type: "health_ack",
          timestamp: new Date().toISOString(),
        };

        socket.send(JSON.stringify(response));
        return;
      }

      if (isToolRequest(payload)) {
        if (!validator.validateRequest(payload.payload)) {
          log.warn(
            { errors: validator.requestErrors() },
            "Incoming tool request failed validation",
          );
          return;
        }

        const response: ToolResponse = {
          version: CONTRACT_VERSION,
          executed: false,
          blockedReason: "NOT_IMPLEMENTED",
          traceId: payload.payload.traceId,
          timestamp: new Date().toISOString(),
        };

        if (!validator.validateResponse(response)) {
          log.warn(
            { errors: validator.responseErrors() },
            "Tool response failed validation",
          );
          return;
        }

        socket.send(
          JSON.stringify({
            type: "tool_response",
            payload: response,
          } satisfies AgentEnvelope),
        );
        return;
      }

      if (isToolResponse(payload)) {
        if (!validator.validateResponse(payload.payload)) {
          log.warn(
            { errors: validator.responseErrors() },
            "Incoming tool response failed validation",
          );
          return;
        }

        const status = payload.payload.executed ? "executed" : "blocked";
        log.info(
          { status, payload: payload.payload },
          "Tool response received",
        );
      }
    });
  });

  log.info({ host, port }, "Agent WS server listening");
};
