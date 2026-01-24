"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.recognizeIntent = void 0;
const intent_definitions_1 = require("../data/intent-definitions");
const slots_1 = require("./slots");
const templates_1 = require("./templates");
const intentDefinitions = (0, intent_definitions_1.loadIntentDefinitions)().intents;
const recognizeIntent = (transcript) => {
    const normalized = transcript.toLowerCase();
    const match = intentDefinitions.find((definition) => definition.triggers.some((trigger) => normalized.includes(trigger.toLowerCase())));
    if (!match) {
        return null;
    }
    const slots = (0, slots_1.extractSlots)(transcript, match);
    const missingSlots = match.slots.required.filter((slot) => !slots[slot]);
    if (missingSlots.length > 0) {
        console.warn(`Missing required slots for ${match.id}`, missingSlots);
    }
    return {
        intent: match.id,
        confidence: 0.75,
        slots,
        correctedLine: (0, templates_1.renderGoldLine)(match, slots),
        missingSlots,
    };
};
exports.recognizeIntent = recognizeIntent;
