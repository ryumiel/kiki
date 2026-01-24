"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.renderGoldLine = void 0;
const renderGoldLine = (definition, slots) => {
    const template = definition.goldLines.dcs ?? definition.goldLines[Object.keys(definition.goldLines)[0]];
    const normalizedSlots = Object.fromEntries(Object.entries(slots).map(([key, value]) => [key.toUpperCase(), value]));
    return template.replace(/\{([A-Z0-9_]+)\}/g, (match, key) => {
        const value = normalizedSlots[key];
        return value ?? match;
    });
};
exports.renderGoldLine = renderGoldLine;
