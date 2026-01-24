"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const jester_1 = require("./jester");
describe("Jester Intent Recognition", () => {
    it("recognizes TWS Auto intent", () => {
        const match = (0, jester_1.recognizeJesterIntent)("Jester, TWS Auto");
        expect(match).not.toBeNull();
        expect(match.intent.id).toBe("JESTER.RADAR_TWS_AUTO");
        expect(match.intent.sequence).toEqual([1, 1]);
    });
    it("recognizes Phoenix weapon intent", () => {
        const match = (0, jester_1.recognizeJesterIntent)("Jester, select Phoenix");
        expect(match).not.toBeNull();
        expect(match.intent.id).toBe("JESTER.WEAPON_PHOENIX");
        expect(match.intent.voice_feedback).toBe("Jester: Phoenix selected");
    });
    it("requires jester prefix", () => {
        const match = (0, jester_1.recognizeJesterIntent)("TWS Auto");
        expect(match).toBeNull();
    });
    it("is case insensitive", () => {
        const match = (0, jester_1.recognizeJesterIntent)("JESTER, SIDEWINDER");
        expect(match).not.toBeNull();
        expect(match.intent.id).toBe("JESTER.WEAPON_SIDEWINDER");
    });
    it("builds tool request correctly", () => {
        const match = (0, jester_1.recognizeJesterIntent)("Jester, datalink on");
        const request = (0, jester_1.buildJesterToolRequest)(match);
        expect(request.tool_id).toBe("jester.execute");
        expect(request.args.intent_id).toBe("JESTER.DATALINK_ON");
        expect(request.args.sequence).toEqual([4, 1]);
    });
    it("recognizes countermeasures", () => {
        const chaff = (0, jester_1.recognizeJesterIntent)("Jester, chaff");
        expect(chaff.intent.id).toBe("JESTER.CM_CHAFF");
        const flare = (0, jester_1.recognizeJesterIntent)("Jester, flare");
        expect(flare.intent.id).toBe("JESTER.CM_FLARE");
    });
});
