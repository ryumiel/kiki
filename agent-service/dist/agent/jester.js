"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.JesterHandler = void 0;
exports.isRedundant = isRedundant;
exports.loadJesterIntents = loadJesterIntents;
exports.recognizeJesterIntent = recognizeJesterIntent;
exports.buildJesterToolRequest = buildJesterToolRequest;
const fs_1 = require("fs");
const path_1 = require("path");
function isRedundant(intent, state) {
    switch (intent.id) {
        case 'JESTER.RADAR_TWS_AUTO':
            return state.radar_mode === 'tws_auto';
        case 'JESTER.RADAR_RWS':
            return state.radar_mode === 'rws';
        case 'JESTER.SILENCE':
            return state.jester_silenced;
        case 'JESTER.UNSILENCE':
            return !state.jester_silenced;
        default:
            return false;
    }
}
let cachedIntents = null;
function loadJesterIntents() {
    if (cachedIntents) {
        return cachedIntents;
    }
    const schemaPath = (0, path_1.join)(__dirname, "../../../shared/schemas/jester-intents.json");
    try {
        const raw = (0, fs_1.readFileSync)(schemaPath, "utf-8");
        cachedIntents = JSON.parse(raw);
        return cachedIntents;
    }
    catch {
        console.warn("Failed to load jester-intents.json, using empty defaults");
        return { version: "0.0.0", intents: [] };
    }
}
function recognizeJesterIntent(transcript) {
    const normalized = transcript.toLowerCase();
    if (!normalized.includes("jester")) {
        return null;
    }
    const { intents } = loadJesterIntents();
    const match = intents.find((intent) => intent.triggers.some((trigger) => normalized.includes(trigger.toLowerCase())));
    if (!match) {
        return null;
    }
    return {
        intent: match,
        confidence: 0.85,
    };
}
function buildJesterToolRequest(match) {
    return {
        tool_id: "jester.execute",
        args: {
            intent_id: match.intent.id,
            sequence: match.intent.sequence ?? [],
        },
    };
}
var jester_handler_1 = require("./jester-handler");
Object.defineProperty(exports, "JesterHandler", { enumerable: true, get: function () { return jester_handler_1.JesterHandler; } });
