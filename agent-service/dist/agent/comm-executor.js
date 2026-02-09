"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.loadCommMappings = loadCommMappings;
exports.checkCooldown = checkCooldown;
exports.recordExecution = recordExecution;
exports.findCommMapping = findCommMapping;
exports.buildCommToolRequest = buildCommToolRequest;
exports.executeComm = executeComm;
const fs_1 = require("fs");
const path_1 = require("path");
let cachedMappings = null;
function loadCommMappings() {
    if (cachedMappings) {
        return cachedMappings;
    }
    const schemaPath = (0, path_1.join)(__dirname, "../../../shared/schemas/comm-mappings.json");
    try {
        const raw = (0, fs_1.readFileSync)(schemaPath, "utf-8");
        cachedMappings = JSON.parse(raw);
        return cachedMappings;
    }
    catch {
        console.warn("Failed to load comm-mappings.json, using empty defaults");
        return { version: "0.0.0", aircraft: "unknown", mappings: [] };
    }
}
const lastExecutionTime = new Map();
function checkCooldown(intentId, cooldownSeconds) {
    const now = Date.now();
    const lastTime = lastExecutionTime.get(intentId) || 0;
    return now - lastTime >= cooldownSeconds * 1000;
}
function recordExecution(intentId) {
    lastExecutionTime.set(intentId, Date.now());
}
function findCommMapping(intentId) {
    const { mappings } = loadCommMappings();
    return mappings.find((m) => m.intent_id === intentId);
}
function buildCommToolRequest(mapping) {
    return {
        tool_id: "dcs.comm.execute",
        args: {
            intent_id: mapping.intent_id,
            key_sequence: mapping.key_sequence,
        },
    };
}
async function executeComm(intentId, sendToCore) {
    const mapping = findCommMapping(intentId);
    if (!mapping) {
        return {
            status: "failed",
            error: `Unknown comm intent: ${intentId}`,
        };
    }
    const cooldown = mapping.cooldown_seconds || 10;
    if (!checkCooldown(intentId, cooldown)) {
        return {
            status: "blocked",
            reason: "cooldown_active",
            suggestion: `Wait before sending another ${mapping.category} comm`,
        };
    }
    const request = buildCommToolRequest(mapping);
    const response = await sendToCore(request);
    if (response.success) {
        recordExecution(intentId);
        return { status: "executed" };
    }
    return {
        status: "failed",
        error: response.error || "Unknown error",
    };
}
