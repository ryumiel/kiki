"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.createEmptyContext = createEmptyContext;
exports.findRecipient = findRecipient;
exports.isRecipientAvailable = isRecipientAvailable;
exports.getRecipientFrequency = getRecipientFrequency;
exports.findCarrier = findCarrier;
exports.resolveSlots = resolveSlots;
exports.formatFrequencyMhz = formatFrequencyMhz;
function createEmptyContext() {
    return {
        tankers: [],
        awacs: [],
        atc: [],
        fac: [],
        carriers: [],
    };
}
function findRecipient(context, callsign) {
    const normalized = callsign.toLowerCase();
    const allProviders = [
        ...context.tankers,
        ...context.awacs,
        ...context.atc,
        ...context.fac,
    ];
    return allProviders.find((p) => p.callsign.toLowerCase().includes(normalized));
}
function isRecipientAvailable(context, callsign) {
    return findRecipient(context, callsign) !== undefined;
}
function getRecipientFrequency(context, callsign) {
    return findRecipient(context, callsign)?.frequency_hz;
}
function findCarrier(context, callsign) {
    const normalized = callsign.toLowerCase();
    return context.carriers.find((c) => c.callsign.toLowerCase().includes(normalized));
}
function resolveSlots(context, category, transcript) {
    const slots = {};
    const knownRecipient = extractRecipientFromTranscript(transcript, context);
    if (knownRecipient) {
        slots.recipient = knownRecipient.callsign;
        slots.frequency = knownRecipient.frequency_hz;
        return slots;
    }
    if (category === "tanker" && context.tankers.length === 1) {
        const tanker = context.tankers[0];
        slots.recipient = tanker.callsign;
        slots.frequency = tanker.frequency_hz;
        slots.inferred = true;
    }
    else if (category === "awacs" && context.awacs.length === 1) {
        const awacs = context.awacs[0];
        slots.recipient = awacs.callsign;
        slots.frequency = awacs.frequency_hz;
        slots.inferred = true;
    }
    else if (category === "carrier" && context.carriers.length === 1) {
        slots.recipient = context.carriers[0].callsign;
        slots.inferred = true;
    }
    return slots;
}
function extractRecipientFromTranscript(transcript, context) {
    const normalized = transcript.toLowerCase();
    const allProviders = [
        ...context.tankers,
        ...context.awacs,
        ...context.atc,
        ...context.fac,
    ];
    for (const provider of allProviders) {
        if (normalized.includes(provider.callsign.toLowerCase())) {
            return provider;
        }
    }
    return undefined;
}
function formatFrequencyMhz(frequencyHz) {
    return (frequencyHz / 1_000_000).toFixed(3);
}
