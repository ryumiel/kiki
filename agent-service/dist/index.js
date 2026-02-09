"use strict";
var __createBinding = (this && this.__createBinding) || (Object.create ? (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    var desc = Object.getOwnPropertyDescriptor(m, k);
    if (!desc || ("get" in desc ? !m.__esModule : desc.writable || desc.configurable)) {
      desc = { enumerable: true, get: function() { return m[k]; } };
    }
    Object.defineProperty(o, k2, desc);
}) : (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    o[k2] = m[k];
}));
var __setModuleDefault = (this && this.__setModuleDefault) || (Object.create ? (function(o, v) {
    Object.defineProperty(o, "default", { enumerable: true, value: v });
}) : function(o, v) {
    o["default"] = v;
});
var __importStar = (this && this.__importStar) || (function () {
    var ownKeys = function(o) {
        ownKeys = Object.getOwnPropertyNames || function (o) {
            var ar = [];
            for (var k in o) if (Object.prototype.hasOwnProperty.call(o, k)) ar[ar.length] = k;
            return ar;
        };
        return ownKeys(o);
    };
    return function (mod) {
        if (mod && mod.__esModule) return mod;
        var result = {};
        if (mod != null) for (var k = ownKeys(mod), i = 0; i < k.length; i++) if (k[i] !== "default") __createBinding(result, mod, k[i]);
        __setModuleDefault(result, mod);
        return result;
    };
})();
Object.defineProperty(exports, "__esModule", { value: true });
const dotenv = __importStar(require("dotenv"));
dotenv.config({ path: "../.env" });
const coordinator_1 = require("./agent/coordinator");
const jester_handler_1 = require("./agent/jester-handler");
const client_1 = require("./livekit/client");
const config_1 = require("./livekit/config");
const xai_realtime_1 = require("./livekit/xai-realtime");
const ws_1 = require("./transport/ws");
const audio_ws_1 = require("./transport/audio-ws");
const port = Number(process.env.AGENT_WS_PORT ?? "7210");
const audioPort = Number(process.env.AUDIO_WS_PORT ?? "8080");
const coreUrl = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const coordinator = new coordinator_1.AgentCoordinator(coreUrl);
const jesterHandler = new jester_handler_1.JesterHandler(coordinator);
const xaiConfig = (0, config_1.loadXaiConfig)();
let xaiClient = null;
if (xaiConfig) {
    const client = new xai_realtime_1.XaiRealtimeClient(xaiConfig);
    xaiClient = client;
    client.onTranscript((text, isFinal) => {
        console.log(`[Transcript${isFinal ? " FINAL" : ""}] ${text}`);
        coordinator.sendTranscript(text, "pilot", isFinal);
    });
    client.onAudio((audioBase64) => {
        coordinator.sendAudioResponse(audioBase64, 24000, false);
    });
    client.onAudioDone(() => {
        coordinator.sendAudioResponse("", 24000, true);
    });
    client.onResponseText((text, isFinal) => {
        coordinator.sendTranscript(text, "jarvis", isFinal);
    });
    client.onFunctionCall(async (name, args, _callId) => {
        console.log(`[Function Call] ${name}`, args);
        switch (name) {
            case "execute_comm": {
                const intent = args.intent;
                const response = await coordinator.sendToolRequest(intent, {
                    recipient: args.recipient,
                    callsign: args.callsign,
                    position: args.position,
                    fuel_state: args.fuel_state,
                });
                if (response.executed) {
                    return JSON.stringify({
                        success: true,
                        message: `Communication sent: ${intent}`,
                    });
                }
                else {
                    return JSON.stringify({
                        success: false,
                        message: `Blocked: ${response.blockedReason}`,
                        reason: response.blockedReason,
                    });
                }
            }
            case "run_checklist": {
                const checklistId = args.checklist_id;
                const action = args.action;
                const intent = `CHECKLIST.${checklistId.toUpperCase()}`;
                const response = await coordinator.sendToolRequest(intent, { action });
                if (response.executed) {
                    return JSON.stringify({
                        success: true,
                        message: `Checklist ${checklistId} ${action}`,
                    });
                }
                else {
                    return JSON.stringify({
                        success: false,
                        message: `Checklist blocked: ${response.blockedReason}`,
                    });
                }
            }
            case "system_action": {
                const action = args.action;
                const intentMap = {
                    reset_seat: "SYS.RESET_SEAT_POSITION",
                    toggle_overlay: "SYS.TOGGLE_PERF_OVERLAY",
                };
                const intent = intentMap[action];
                if (!intent) {
                    return JSON.stringify({ success: false, message: "Unknown action" });
                }
                const response = await coordinator.sendToolRequest(intent, {});
                if (response.executed) {
                    return JSON.stringify({
                        success: true,
                        message: `System action completed: ${action}`,
                    });
                }
                else {
                    return JSON.stringify({
                        success: false,
                        message: `System action blocked: ${response.blockedReason}`,
                    });
                }
            }
            case "execute_jester": {
                const intentId = args.intent_id;
                const result = await jesterHandler.execute(intentId);
                if (result.success && result.voiceFeedback) {
                    return JSON.stringify({
                        success: true,
                        message: result.voiceFeedback,
                        intentId: result.intentId,
                    });
                }
                else {
                    return JSON.stringify({
                        success: result.success,
                        message: result.message,
                        intentId: result.intentId,
                    });
                }
            }
            default:
                return JSON.stringify({ success: false, message: "Unknown function" });
        }
    });
    coordinator
        .connectToCore()
        .then(() => {
        console.log("Connected to core, starting xAI Realtime...");
        return client.connect();
    })
        .then(() => {
        console.log("xAI Realtime connected, status:", client.getStatus());
    })
        .catch((error) => {
        console.warn("Connection failed:", error.message);
        console.log("Starting xAI without core connection...");
        client.connect().catch((e) => {
            console.error("xAI connection also failed:", e.message);
        });
    });
}
else {
    console.log("XAI_API_KEY not set; skipping xAI Realtime connection.");
    coordinator.connectToCore().catch((error) => {
        console.warn("Core connection failed:", error.message);
    });
}
const liveKitConfig = (0, config_1.loadLiveKitConfig)();
if (liveKitConfig) {
    const client = new client_1.LiveKitClient(liveKitConfig);
    client
        .connect()
        .then(() => {
        const status = client.getStatus();
        console.log("LiveKit status", status);
    })
        .catch((error) => {
        console.warn("LiveKit connection failed", error);
    });
}
else {
    console.log("LiveKit config not set; skipping connection.");
}
(0, ws_1.startAgentServer)({ port });
let pttActive = false;
let audioSentSinceCommit = false;
(0, audio_ws_1.startAudioServer)({
    port: audioPort,
    onAudio: (audioChunk, channel, isLast) => {
        if (!xaiClient || channel?.recipient_type !== "JarvisDirect")
            return;
        const pcm16 = new Int16Array(audioChunk);
        const base64Audio = Buffer.from(pcm16.buffer).toString("base64");
        if (!pttActive && !isLast) {
            xaiClient.updateChannelContext(channel);
            console.log("[xAI] Channel context updated:", channel?.recipient_type);
            pttActive = true;
        }
        if (base64Audio) {
            xaiClient.sendAudio(base64Audio);
            audioSentSinceCommit = true;
        }
        if (isLast) {
            pttActive = false;
            if (!audioSentSinceCommit) {
                return;
            }
            xaiClient.commitAndRespond();
            audioSentSinceCommit = false;
        }
    },
});
