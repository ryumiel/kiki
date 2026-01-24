"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.loadJesterIntents = loadJesterIntents;
exports.recognizeJesterIntent = recognizeJesterIntent;
exports.buildJesterToolRequest = buildJesterToolRequest;
const fs_1 = require("fs");
const path_1 = require("path");
let cachedIntents = null;
function loadJesterIntents() {
    if (cachedIntents) {
        return cachedIntents;
    }
    const schemaPath = (0, path_1.join)(__dirname, "../../shared/schemas/jester-intents.json");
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
            sequence: match.intent.sequence,
        },
    };
}
