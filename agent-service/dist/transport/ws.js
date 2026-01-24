"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.startAgentServer = void 0;
const crypto_1 = require("crypto");
const ws_1 = require("ws");
const intent_1 = require("../agent/intent");
const index_1 = require("../contracts/index");
const tool_schema_1 = require("../validation/tool-schema");
const isHandshake = (message) => message.type === "handshake";
const isToolRequest = (message) => message.type === "tool_request";
const isTranscript = (message) => message.type === "transcript";
const isHealth = (message) => message.type === "health";
const isToolResponse = (message) => message.type === "tool_response";
const startAgentServer = ({ port }) => {
    const server = new ws_1.WebSocketServer({ port });
    const validator = (0, tool_schema_1.createToolSchemaValidator)();
    server.on("connection", (socket) => {
        const handshake = {
            type: "handshake",
            version: index_1.CONTRACT_VERSION,
            role: "agent",
        };
        socket.send(JSON.stringify(handshake));
        socket.on("message", (data) => {
            const payload = JSON.parse(data.toString());
            if (isHandshake(payload)) {
                if (payload.version !== index_1.CONTRACT_VERSION) {
                    socket.close(1008, "Version mismatch");
                    return;
                }
                if (payload.role !== "core") {
                    socket.close(1008, "Unexpected role");
                    return;
                }
            }
            if (isTranscript(payload)) {
                const match = (0, intent_1.recognizeIntent)(payload.text);
                if (match) {
                    const request = {
                        version: index_1.CONTRACT_VERSION,
                        intent: match.intent,
                        payload: {
                            transcript: payload.text,
                            confidence: match.confidence,
                            slots: match.slots,
                            correctedLine: match.correctedLine,
                            missingSlots: match.missingSlots,
                        },
                        contextId: "voice",
                        traceId: (0, crypto_1.randomUUID)(),
                        timestamp: new Date().toISOString(),
                    };
                    if (!validator.validateRequest(request)) {
                        console.warn("Tool request failed validation", validator.requestErrors());
                        return;
                    }
                    socket.send(JSON.stringify({ type: "tool_request", payload: request }));
                }
                return;
            }
            if (isHealth(payload)) {
                const response = {
                    type: "health_ack",
                    timestamp: new Date().toISOString(),
                };
                socket.send(JSON.stringify(response));
                return;
            }
            if (isToolRequest(payload)) {
                if (!validator.validateRequest(payload.payload)) {
                    console.warn("Incoming tool request failed validation", validator.requestErrors());
                    return;
                }
                const response = {
                    version: index_1.CONTRACT_VERSION,
                    executed: false,
                    blockedReason: "NOT_IMPLEMENTED",
                    traceId: payload.payload.traceId,
                    timestamp: new Date().toISOString(),
                };
                if (!validator.validateResponse(response)) {
                    console.warn("Tool response failed validation", validator.responseErrors());
                    return;
                }
                socket.send(JSON.stringify({ type: "tool_response", payload: response }));
                return;
            }
            if (isToolResponse(payload)) {
                if (!validator.validateResponse(payload.payload)) {
                    console.warn("Incoming tool response failed validation", validator.responseErrors());
                    return;
                }
                const status = payload.payload.executed ? "executed" : "blocked";
                console.log(`Tool response received (${status})`, payload.payload);
            }
        });
    });
    console.log(`Agent WS server listening on :${port}`);
};
exports.startAgentServer = startAgentServer;
