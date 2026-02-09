"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.startAudioServer = exports.buildChannelSystemPrompt = exports.formatChannelLog = void 0;
const ws_1 = require("ws");
const isAudioMessage = (payload) => {
    if (!payload || typeof payload !== "object")
        return false;
    const message = payload;
    if (!Array.isArray(message.audio_chunk))
        return false;
    if (typeof message.timestamp_ms !== "number")
        return false;
    if (!(message.context === null || typeof message.context === "object"))
        return false;
    if (message.ptt_channel !== null &&
        message.ptt_channel !== undefined &&
        typeof message.ptt_channel !== "object")
        return false;
    if (message.is_last !== undefined && typeof message.is_last !== "boolean")
        return false;
    return true;
};
const formatChannelLog = (ctx) => {
    if (ctx.recipient_type === "JarvisDirect") {
        return "[Audio] Receiving on JarvisDirect — Jarvis";
    }
    if (ctx.recipient_type === "Ics") {
        return "[Audio] Receiving on ICS — Intercom";
    }
    if (ctx.recipient_type === "ReservedMp") {
        return "[Audio] Receiving on ReservedMp — Multiplayer (reserved)";
    }
    const radio = ctx.radio_name ?? "Unknown";
    const freq = ctx.frequency_mhz != null ? `${ctx.frequency_mhz} MHz` : "unknown freq";
    const rcpt = ctx.recipient ? `${ctx.recipient}` : "no recipient";
    return `[Audio] Receiving on ${ctx.channel} — ${radio} ${freq} — ${rcpt}`;
};
exports.formatChannelLog = formatChannelLog;
const buildChannelSystemPrompt = (ctx) => {
    if (ctx.recipient_type === "JarvisDirect") {
        return "Pilot is speaking directly to you (Jarvis). This is a casual interaction, not a radio call.";
    }
    if (ctx.recipient_type === "Ics") {
        return "Pilot is on the intercom (ICS). This is internal crew communication, not an external radio call.";
    }
    if (ctx.recipient_type === "ReservedMp") {
        return "Pilot is on a multiplayer channel. Do not respond as this is reserved for player-to-player communication.";
    }
    const radio = ctx.radio_name ?? "unknown radio";
    const freq = ctx.frequency_mhz != null ? `${ctx.frequency_mhz} MHz` : "unknown frequency";
    const rcptLabel = ctx.recipient ?? "an unknown station";
    return `Pilot is transmitting on ${ctx.channel} (${radio} ${freq}) to ${rcptLabel}. Respond as if you are handling this radio communication.`;
};
exports.buildChannelSystemPrompt = buildChannelSystemPrompt;
const startAudioServer = (options) => {
    const { port } = options;
    const server = new ws_1.WebSocketServer({ port });
    server.on("connection", (socket) => {
        socket.on("message", (data) => {
            let payload;
            try {
                payload = JSON.parse(data.toString());
            }
            catch {
                return;
            }
            if (!isAudioMessage(payload)) {
                return;
            }
            if (payload.ptt_channel) {
                console.log((0, exports.formatChannelLog)(payload.ptt_channel));
            }
            console.log(`[Audio] Received ${payload.audio_chunk.length} samples`);
            if (options.onAudio) {
                options.onAudio(payload.audio_chunk, payload.ptt_channel, payload.is_last ?? false);
            }
        });
    });
    console.log(`Audio WS server listening on :${port}`);
};
exports.startAudioServer = startAudioServer;
