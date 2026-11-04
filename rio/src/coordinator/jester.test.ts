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

describe("Jester PROXY recognition", () => {
  it.each([
    [
      "Jester, enable lantirn auto designation",
      "JESTER.LANTIRN_AUTO_DESIGNATE_ON",
    ],
    [
      "Jester, disable lantirn auto designation",
      "JESTER.LANTIRN_AUTO_DESIGNATE_OFF",
    ],
    ["pause Jester", "JESTER.PAUSE"],
    ["resume Jester", "JESTER.RESUME"],
    ["Jester, lantirn stop tracking", "JESTER.LANTIRN_STOP_TRACKING"],
  ])("recognizes %s distinctly", (text, id) => {
    const match = recognizeJesterIntent(text);
    expect(match?.intent.id).toBe(id);
    expect(buildJesterToolRequest(match!).args).toEqual({ intent_id: id });
  });
  it.each([
    "unit",
    "zone",
  ])("preserves %s index without raw encoding", (kind) => {
    const match = recognizeJesterIntent(`Jester, lantirn track ${kind} 99`);
    expect(match?.intent.id).toBe(`JESTER.LANTIRN_TRACK_${kind.toUpperCase()}`);
    expect(buildJesterToolRequest(match!).args.index).toBe(99);
    for (const suffix of ["", "0", "101", "1.5", "unknown"]) {
      expect(
        recognizeJesterIntent(`Jester, lantirn track ${kind} ${suffix}`),
      ).toBeNull();
    }
  });
});

describe("Jester tuning recognition", () => {
  it.each([1, 15, 30])("recognizes preset %s", (channel) => {
    const match = recognizeJesterIntent(`Jester, tune radio preset ${channel}`);
    expect(match?.intent.id).toBe("JESTER.TUNE_ARC182_PRESET");
    expect(buildJesterToolRequest(match!).args).toEqual({
      intent_id: "JESTER.TUNE_ARC182_PRESET",
      channel,
    });
  });
  it.each([
    "X",
    "Y",
  ] as const)("prefers direct tuning over the legacy menu for band %s", (band) => {
    for (const mode of ["TR", "AA"]) {
      const match = recognizeJesterIntent(
        `Jester tune tacan 126${band} ${mode}`,
      );
      expect(match?.intent.id).toBe("JESTER.TUNE_TACAN");
      expect(buildJesterToolRequest(match!).args).toEqual({
        intent_id: "JESTER.TUNE_TACAN",
        channel: 126,
        band,
        mode,
      });
    }
    expect(recognizeJesterIntent("Jester tacan")?.intent.id).toBe(
      "JESTER.NAV_TACAN",
    );
  });
  it.each([
    "Jester tune radio preset 0",
    "Jester tune radio preset 31",
    "Jester tune radio preset 1.5",
    "Jester tune tacan 63",
    "Jester tune tacan 127X TR",
    "Jester tune tacan 63Z TR",
    "Jester tune tacan 63X REC",
  ])("rejects incomplete or invalid tuning: %s", (text) => {
    expect(recognizeJesterIntent(text)).toBeNull();
  });
});

it("preserves existing speech-control recognition and bare TACAN menu requests", () => {
  expect(recognizeJesterIntent("Jester resume talking")?.intent.id).toBe(
    "JESTER.UNSILENCE",
  );
  expect(recognizeJesterIntent("Jester tune tacan")?.intent.id).toBe(
    "JESTER.NAV_TACAN",
  );
});
