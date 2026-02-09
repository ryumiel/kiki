"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
exports.AgentCoordinator = void 0;
const crypto_1 = require("crypto");
const ws_1 = __importDefault(require("ws"));
const index_1 = require("../contracts/index");
class AgentCoordinator {
    coreSocket = null;
    pendingRequests = new Map();
    coreUrl;
    reconnectInterval = null;
    constructor(coreUrl = "ws://127.0.0.1:7200") {
        this.coreUrl = coreUrl;
    }
    async connectToCore() {
        return new Promise((resolve, reject) => {
            this.coreSocket = new ws_1.default(this.coreUrl);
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
    sendHandshake() {
        if (this.coreSocket?.readyState === ws_1.default.OPEN) {
            this.coreSocket.send(JSON.stringify({
                type: "handshake",
                version: index_1.CONTRACT_VERSION,
                role: "agent",
            }));
        }
    }
    scheduleReconnect() {
        if (this.reconnectInterval)
            return;
        this.reconnectInterval = setInterval(() => {
            console.log("[AgentCoordinator] Attempting reconnect to core...");
            this.connectToCore()
                .then(() => {
                if (this.reconnectInterval) {
                    clearInterval(this.reconnectInterval);
                    this.reconnectInterval = null;
                }
            })
                .catch(() => { });
        }, 5000);
    }
    handleCoreMessage(data) {
        try {
            const message = JSON.parse(data);
            if (message.type === "tool_response" && message.payload) {
                const traceId = message.payload.traceId;
                if (traceId && this.pendingRequests.has(traceId)) {
                    const pending = this.pendingRequests.get(traceId);
                    clearTimeout(pending.timeout);
                    this.pendingRequests.delete(traceId);
                    pending.resolve(message.payload);
                }
            }
        }
        catch (error) {
            console.error("[AgentCoordinator] Failed to parse core message:", error);
        }
    }
    async sendToolRequest(intent, args) {
        if (!this.coreSocket || this.coreSocket.readyState !== ws_1.default.OPEN) {
            return {
                version: index_1.CONTRACT_VERSION,
                executed: false,
                blockedReason: "CORE_UNAVAILABLE",
                traceId: (0, crypto_1.randomUUID)(),
                timestamp: new Date().toISOString(),
            };
        }
        const traceId = (0, crypto_1.randomUUID)();
        const request = {
            version: index_1.CONTRACT_VERSION,
            intent,
            payload: args,
            contextId: "xai-voice",
            traceId,
            timestamp: new Date().toISOString(),
        };
        return new Promise((resolve, reject) => {
            const timeout = setTimeout(() => {
                this.pendingRequests.delete(traceId);
                resolve({
                    version: index_1.CONTRACT_VERSION,
                    executed: false,
                    blockedReason: "TIMEOUT",
                    traceId,
                    timestamp: new Date().toISOString(),
                });
            }, 10000);
            this.pendingRequests.set(traceId, { resolve, reject, timeout });
            this.coreSocket.send(JSON.stringify({
                type: "tool_request",
                payload: request,
            }));
            console.log(`[AgentCoordinator] Sent tool request: ${intent}`, args);
        });
    }
    sendAudioResponse(audio, sampleRate, isFinal) {
        if (!this.coreSocket || this.coreSocket.readyState !== ws_1.default.OPEN) {
            return;
        }
        this.coreSocket.send(JSON.stringify({
            type: "audio_response",
            audio,
            sampleRate,
            isFinal,
        }));
    }
    sendTranscript(text, speaker, isFinal) {
        if (!this.coreSocket || this.coreSocket.readyState !== ws_1.default.OPEN) {
            return;
        }
        this.coreSocket.send(JSON.stringify({
            type: "transcript",
            text,
            speaker,
            isFinal,
        }));
    }
    disconnect() {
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
exports.AgentCoordinator = AgentCoordinator;
