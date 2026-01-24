"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.getMessageDisplayConfig = getMessageDisplayConfig;
exports.formatMessageForDisplay = formatMessageForDisplay;
exports.parseMessagePayload = parseMessagePayload;
function getMessageDisplayConfig(message) {
    const textLength = message.text.length;
    if (isCriticalMessage(message)) {
        return { durationMs: 10000, priority: "critical" };
    }
    if (textLength > 100) {
        return { durationMs: 8000, priority: "normal" };
    }
    if (textLength > 50) {
        return { durationMs: 5000, priority: "normal" };
    }
    return { durationMs: 3000, priority: "normal" };
}
function isCriticalMessage(message) {
    const criticalPatterns = [/wave off/i, /bolter/i, /eject/i, /emergency/i, /mayday/i, /bingo/i];
    return criticalPatterns.some((pattern) => pattern.test(message.text));
}
function formatMessageForDisplay(message) {
    const sender = message.sender || "Unknown";
    return `[${sender}] ${message.text}`;
}
function parseMessagePayload(payload) {
    return {
        text: payload.text,
        sender: payload.sender,
        recipient: payload.recipient,
        timestamp: payload.timestamp ?? 0,
        messageType: parseMessageType(payload.message_type),
        frequencyHz: payload.frequency_hz,
    };
}
function parseMessageType(type) {
    switch (type) {
        case "text":
            return "text";
        case "notification":
            return "notification";
        default:
            return "radio";
    }
}
