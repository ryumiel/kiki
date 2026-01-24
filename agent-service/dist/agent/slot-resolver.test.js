"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const slot_resolver_1 = require("./slot-resolver");
describe("Slot Resolver", () => {
    const sampleContext = {
        tankers: [
            { callsign: "Texaco", frequency_hz: 265_000_000, modulation: "AM", unit_id: 1 },
            { callsign: "Shell", frequency_hz: 270_000_000, modulation: "AM", unit_id: 2 },
        ],
        awacs: [
            { callsign: "Darkstar", frequency_hz: 251_000_000, modulation: "AM", unit_id: 3 },
        ],
        atc: [],
        fac: [],
        carriers: [
            { callsign: "Lincoln", unit_id: 10, heading: 340, type_name: "CVN-72" },
        ],
    };
    it("creates empty context", () => {
        const ctx = (0, slot_resolver_1.createEmptyContext)();
        expect(ctx.tankers).toHaveLength(0);
        expect(ctx.carriers).toHaveLength(0);
    });
    it("finds recipient by callsign", () => {
        const texaco = (0, slot_resolver_1.findRecipient)(sampleContext, "Texaco");
        expect(texaco).toBeDefined();
        expect(texaco.frequency_hz).toBe(265_000_000);
    });
    it("finds recipient case-insensitive", () => {
        expect((0, slot_resolver_1.findRecipient)(sampleContext, "TEXACO")).toBeDefined();
        expect((0, slot_resolver_1.findRecipient)(sampleContext, "darkstar")).toBeDefined();
    });
    it("checks recipient availability", () => {
        expect((0, slot_resolver_1.isRecipientAvailable)(sampleContext, "Texaco")).toBe(true);
        expect((0, slot_resolver_1.isRecipientAvailable)(sampleContext, "Overlord")).toBe(false);
    });
    it("resolves slots from transcript with explicit recipient", () => {
        const slots = (0, slot_resolver_1.resolveSlots)(sampleContext, "tanker", "Texaco, Sniper 3, request refuel");
        expect(slots.recipient).toBe("Texaco");
        expect(slots.frequency).toBe(265_000_000);
        expect(slots.inferred).toBeFalsy();
    });
    it("infers tanker when only one available", () => {
        const singleTankerContext = {
            ...(0, slot_resolver_1.createEmptyContext)(),
            tankers: [{ callsign: "Texaco", frequency_hz: 265_000_000, modulation: "AM", unit_id: 1 }],
        };
        const slots = (0, slot_resolver_1.resolveSlots)(singleTankerContext, "tanker", "request refuel");
        expect(slots.recipient).toBe("Texaco");
        expect(slots.inferred).toBe(true);
    });
    it("does not infer when multiple tankers available", () => {
        const slots = (0, slot_resolver_1.resolveSlots)(sampleContext, "tanker", "request refuel");
        expect(slots.recipient).toBeUndefined();
    });
    it("formats frequency correctly", () => {
        expect((0, slot_resolver_1.formatFrequencyMhz)(265_000_000)).toBe("265.000");
        expect((0, slot_resolver_1.formatFrequencyMhz)(251_500_000)).toBe("251.500");
    });
});
