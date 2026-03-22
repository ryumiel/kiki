import { buildJesterToolRequest, recognizeJesterIntent } from "./jester";

describe("Jester Intent Recognition", () => {
  it("recognizes TWS intent", () => {
    const match = recognizeJesterIntent("Jester, TWS");
    expect(match).not.toBeNull();
    expect(match?.intent.id).toBe("JESTER.RADAR_TWS");
    expect(match?.intent.command_id).toBe(3589);
  });

  it("recognizes Phoenix weapon intent", () => {
    const match = recognizeJesterIntent("Jester, select Phoenix");
    expect(match).not.toBeNull();
    expect(match?.intent.id).toBe("JESTER.WEAPON_PHOENIX");
    expect(match?.intent.voice_feedback).toBe("Jester: Phoenix selected");
  });

  it("requires jester prefix", () => {
    const match = recognizeJesterIntent("TWS");
    expect(match).toBeNull();
  });

  it("is case insensitive", () => {
    const match = recognizeJesterIntent("JESTER, SIDEWINDER");
    expect(match).not.toBeNull();
    expect(match?.intent.id).toBe("JESTER.WEAPON_SIDEWINDER");
  });

  it("builds tool request correctly", () => {
    const match = recognizeJesterIntent("Jester, datalink on");
    expect(match).not.toBeNull();
    if (!match) {
      throw new Error("Expected a Jester match for datalink on");
    }
    const request = buildJesterToolRequest(match);

    expect(request.tool_id).toBe("jester.execute");
    expect(request.args.intent_id).toBe("JESTER.DATALINK_ON");
    expect(request.args.sequence).toEqual([4, 1]);
  });

  it("recognizes countermeasures", () => {
    const chaff = recognizeJesterIntent("Jester, chaff");
    expect(chaff?.intent.id).toBe("JESTER.CM_CHAFF");

    const flare = recognizeJesterIntent("Jester, flare");
    expect(flare?.intent.id).toBe("JESTER.CM_FLARE");
  });
});
