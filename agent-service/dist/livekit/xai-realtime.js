"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
exports.XaiRealtimeClient = void 0;
const ws_1 = __importDefault(require("ws"));
const audio_ws_1 = require("../transport/audio-ws");
const DEFAULT_SESSION_CONFIG = {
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
const NAVAL_AVIATION_TOOLS = [
    {
        type: "function",
        name: "execute_comm",
        description: "Execute a radio communication in DCS. Use when pilot wants to make a radio call.",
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
                    description: "The callsign of the recipient (e.g., Texaco, Overlord, Stennis)",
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
class XaiRealtimeClient {
    ws = null;
    config;
    state = "idle";
    lastError = null;
    isResponding = false;
    pendingCommit = false;
    transcriptCallback = null;
    functionCallCallback = null;
    audioCallback = null;
    audioDoneCallback = null;
    responseTextCallback = null;
    responseDoneCallback = null;
    constructor(config) {
        this.config = config;
    }
    getStatus() {
        return { state: this.state, error: this.lastError };
    }
    getIsResponding() {
        return this.isResponding;
    }
    async connect() {
        const model = this.config.model || "grok-2-realtime";
        const url = `wss://api.x.ai/v1/realtime?model=${model}`;
        this.state = "connecting";
        return new Promise((resolve, reject) => {
            this.ws = new ws_1.default(url, {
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
                console.error("[xAI Realtime] Error:", error.message);
                reject(error);
            });
            this.ws.on("close", (code, reason) => {
                this.state = "idle";
                console.log(`[xAI Realtime] Closed: ${code} ${reason.toString()}`);
            });
            this.ws.on("message", (data) => {
                this.handleMessage(data.toString());
            });
        });
    }
    async disconnect() {
        if (this.ws) {
            this.ws.close();
            this.ws = null;
        }
        this.state = "idle";
    }
    sendSessionConfig() {
        const sessionConfig = {
            ...DEFAULT_SESSION_CONFIG,
            tools: NAVAL_AVIATION_TOOLS,
        };
        this.send({
            type: "session.update",
            session: sessionConfig,
        });
    }
    send(event) {
        if (this.ws && this.ws.readyState === ws_1.default.OPEN) {
            this.ws.send(JSON.stringify(event));
        }
    }
    handleMessage(data) {
        try {
            const event = JSON.parse(data);
            const eventType = event.type;
            switch (eventType) {
                case "session.created":
                    console.log("[xAI Realtime] Session created");
                    break;
                case "session.updated":
                    console.log("[xAI Realtime] Session configured");
                    break;
                case "conversation.item.input_audio_transcription.completed":
                    if (this.transcriptCallback) {
                        this.transcriptCallback(event.transcript, true);
                    }
                    break;
                case "conversation.item.input_audio_transcription.delta":
                    if (this.transcriptCallback) {
                        this.transcriptCallback(event.delta, false);
                    }
                    break;
                case "response.function_call_arguments.done":
                    this.handleFunctionCall(event);
                    break;
                case "response.output_audio.delta":
                    if (this.audioCallback) {
                        this.audioCallback(event.delta);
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
                        this.responseTextCallback(event.delta, false);
                    }
                    break;
                case "response.output_audio_transcript.done":
                    if (this.responseTextCallback) {
                        this.responseTextCallback(event.text, true);
                    }
                    break;
                case "conversation.item.added":
                    console.log("[xAI Realtime] Conversation item added:", event.item);
                    break;
                case "response.done":
                    console.log("[xAI Realtime] Response complete");
                    this.isResponding = false;
                    if (this.responseDoneCallback) {
                        this.responseDoneCallback();
                    }
                    if (this.pendingCommit) {
                        this.pendingCommit = false;
                        this.commitAndRespond();
                    }
                    break;
                case "error":
                    console.error("[xAI Realtime] Error event:", event.error);
                    break;
                default:
                    break;
            }
        }
        catch (error) {
            console.error("[xAI Realtime] Failed to parse message:", error);
        }
    }
    async handleFunctionCall(event) {
        if (!this.functionCallCallback)
            return;
        const name = event.name;
        const callId = event.call_id;
        const argsStr = event.arguments;
        try {
            const args = JSON.parse(argsStr);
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
            this.send({ type: "response.create" });
        }
        catch (error) {
            console.error("[xAI Realtime] Function call error:", error);
        }
    }
    sendAudio(audioBase64) {
        this.send({
            type: "input_audio_buffer.append",
            audio: audioBase64,
        });
    }
    commitAudio() {
        this.send({ type: "input_audio_buffer.commit" });
    }
    commitAndRespond() {
        if (this.isResponding) {
            this.pendingCommit = true;
            console.log("[xAI] Queuing commit — waiting for current response to complete");
            return;
        }
        this.send({ type: "input_audio_buffer.commit" });
        this.isResponding = true;
        this.send({ type: "response.create" });
    }
    updateChannelContext(channelContext) {
        const channelPrompt = channelContext
            ? (0, audio_ws_1.buildChannelSystemPrompt)(channelContext)
            : "";
        const instructions = channelPrompt
            ? `${DEFAULT_SESSION_CONFIG.instructions}\n\n${channelPrompt}`
            : DEFAULT_SESSION_CONFIG.instructions;
        // xAI uses shallow merge for session.update - sending only `instructions`
        // will NOT wipe `audio`, `turn_detection`, `voice`, or `tools` from the session.
        // This is safe for dynamic context updates.
        this.send({
            type: "session.update",
            session: {
                instructions,
            },
        });
    }
    sendText(text) {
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
    onTranscript(callback) {
        this.transcriptCallback = callback;
    }
    onFunctionCall(callback) {
        this.functionCallCallback = callback;
    }
    onAudio(callback) {
        this.audioCallback = callback;
    }
    onAudioDone(callback) {
        this.audioDoneCallback = callback;
    }
    onResponseText(callback) {
        this.responseTextCallback = callback;
    }
    onResponseDone(callback) {
        this.responseDoneCallback = callback;
    }
}
exports.XaiRealtimeClient = XaiRealtimeClient;
