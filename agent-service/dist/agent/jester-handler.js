"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.JesterHandler = void 0;
const jester_1 = require("./jester");
class JesterHandler {
    coordinator;
    intents;
    constructor(coordinator) {
        this.coordinator = coordinator;
        const data = (0, jester_1.loadJesterIntents)();
        this.intents = new Map(data.intents.map((i) => [i.id, i]));
    }
    async execute(intentId) {
        const intent = this.intents.get(intentId);
        if (!intent) {
            return {
                success: false,
                message: `Intent ${intentId} not found in loaded Jester intents`,
                intentId,
            };
        }
        const response = await this.coordinator.sendToolRequest(intentId, {
            sequence: intent.sequence ?? [],
        });
        return {
            success: response.executed,
            message: response.executed
                ? "Jester command executed successfully"
                : `Jester command failed: ${response.blockedReason || "Unknown error"}`,
            voiceFeedback: intent.voice_feedback,
            intentId,
        };
    }
}
exports.JesterHandler = JesterHandler;
