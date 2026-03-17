import {
  createEmptyContext,
  findRecipient,
  formatFrequencyMhz,
  isRecipientAvailable,
  type MissionContext,
  resolveSlots,
} from "./slot-resolver";

describe("Slot Resolver", () => {
  const sampleContext: MissionContext = {
    tankers: [
      {
        callsign: "Texaco",
        frequency_hz: 265_000_000,
        modulation: "AM",
        unit_id: 1,
      },
      {
        callsign: "Shell",
        frequency_hz: 270_000_000,
        modulation: "AM",
        unit_id: 2,
      },
    ],
    awacs: [
      {
        callsign: "Darkstar",
        frequency_hz: 251_000_000,
        modulation: "AM",
        unit_id: 3,
      },
    ],
    atc: [],
    fac: [],
    carriers: [
      { callsign: "Lincoln", unit_id: 10, heading: 340, type_name: "CVN-72" },
    ],
  };

  it("creates empty context", () => {
    const ctx = createEmptyContext();
    expect(ctx.tankers).toHaveLength(0);
    expect(ctx.carriers).toHaveLength(0);
  });

  it("finds recipient by callsign", () => {
    const texaco = findRecipient(sampleContext, "Texaco");
    expect(texaco).toBeDefined();
    expect(texaco!.frequency_hz).toBe(265_000_000);
  });

  it("finds recipient case-insensitive", () => {
    expect(findRecipient(sampleContext, "TEXACO")).toBeDefined();
    expect(findRecipient(sampleContext, "darkstar")).toBeDefined();
  });

  it("checks recipient availability", () => {
    expect(isRecipientAvailable(sampleContext, "Texaco")).toBe(true);
    expect(isRecipientAvailable(sampleContext, "Overlord")).toBe(false);
  });

  it("resolves slots from transcript with explicit recipient", () => {
    const slots = resolveSlots(
      sampleContext,
      "tanker",
      "Texaco, Sniper 3, request refuel",
    );
    expect(slots.recipient).toBe("Texaco");
    expect(slots.frequency).toBe(265_000_000);
    expect(slots.inferred).toBeFalsy();
  });

  it("infers tanker when only one available", () => {
    const singleTankerContext: MissionContext = {
      ...createEmptyContext(),
      tankers: [
        {
          callsign: "Texaco",
          frequency_hz: 265_000_000,
          modulation: "AM",
          unit_id: 1,
        },
      ],
    };
    const slots = resolveSlots(singleTankerContext, "tanker", "request refuel");
    expect(slots.recipient).toBe("Texaco");
    expect(slots.inferred).toBe(true);
  });

  it("does not infer when multiple tankers available", () => {
    const slots = resolveSlots(sampleContext, "tanker", "request refuel");
    expect(slots.recipient).toBeUndefined();
  });

  it("formats frequency correctly", () => {
    expect(formatFrequencyMhz(265_000_000)).toBe("265.000");
    expect(formatFrequencyMhz(251_500_000)).toBe("251.500");
  });
});
