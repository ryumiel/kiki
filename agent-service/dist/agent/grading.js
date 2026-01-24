"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.gradeIntent = void 0;
const scoreSlots = (slots, values, points) => slots.reduce((total, slot) => (values[slot] ? total + points : total), 0);
const gradeIntent = (definition, values) => {
    const requiredScore = scoreSlots(definition.slots.required, values, 3);
    const recommendedScore = scoreSlots(definition.slots.recommended, values, 2);
    const optionalScore = scoreSlots(definition.slots.optional, values, 1);
    return {
        score: requiredScore + recommendedScore + optionalScore,
        maxScore: definition.slots.required.length * 3 +
            definition.slots.recommended.length * 2 +
            definition.slots.optional.length,
    };
};
exports.gradeIntent = gradeIntent;
