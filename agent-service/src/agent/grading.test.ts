import { describe, it, expect } from "vitest";
import { gradeIntent, GradeResult } from "./grading";
import { IntentDefinition } from "../data/intent-definitions";

const makeDefinition = (
  required: string[] = [],
  recommended: string[] = [],
  optional: string[] = []
): IntentDefinition => ({
  id: "COMMS.TEST" as any,
  category: "comms",
  triggers: [],
  goldLines: { dcs: "" },
  slots: { required, recommended, optional },
});

describe("gradeIntent", () => {
  describe("scoring weights", () => {
    it("scores required slots at 3 points each", () => {
      const def = makeDefinition(["slot1", "slot2"], [], []);
      const result = gradeIntent(def, { slot1: "value1", slot2: "value2" });
      expect(result.score).toBe(6);
    });

    it("scores recommended slots at 2 points each", () => {
      const def = makeDefinition([], ["slot1", "slot2"], []);
      const result = gradeIntent(def, { slot1: "value1", slot2: "value2" });
      expect(result.score).toBe(4);
    });

    it("scores optional slots at 1 point each", () => {
      const def = makeDefinition([], [], ["slot1", "slot2"]);
      const result = gradeIntent(def, { slot1: "value1", slot2: "value2" });
      expect(result.score).toBe(2);
    });
  });

  describe("max score calculation", () => {
    it("calculates max score correctly", () => {
      const def = makeDefinition(
        ["req1", "req2"],
        ["rec1"],
        ["opt1", "opt2", "opt3"]
      );
      const result = gradeIntent(def, {});
      expect(result.maxScore).toBe(11);
    });

    it("returns 0 max score for empty slot definition", () => {
      const def = makeDefinition([], [], []);
      const result = gradeIntent(def, {});
      expect(result.maxScore).toBe(0);
    });
  });

  describe("partial fills", () => {
    it("scores partial required slot fill", () => {
      const def = makeDefinition(["slot1", "slot2"], [], []);
      const result = gradeIntent(def, { slot1: "value1" });
      expect(result.score).toBe(3);
      expect(result.maxScore).toBe(6);
    });

    it("scores partial recommended slot fill", () => {
      const def = makeDefinition([], ["slot1", "slot2", "slot3"], []);
      const result = gradeIntent(def, { slot1: "value1", slot3: "value3" });
      expect(result.score).toBe(4);
      expect(result.maxScore).toBe(6);
    });

    it("scores partial optional slot fill", () => {
      const def = makeDefinition([], [], ["slot1", "slot2"]);
      const result = gradeIntent(def, { slot2: "value2" });
      expect(result.score).toBe(1);
      expect(result.maxScore).toBe(2);
    });
  });

  describe("mixed slot types", () => {
    it("scores all slot types together", () => {
      const def = makeDefinition(
        ["required1"],
        ["recommended1", "recommended2"],
        ["optional1"]
      );
      const result = gradeIntent(def, {
        required1: "val",
        recommended1: "val",
        optional1: "val",
      });
      expect(result.score).toBe(6);
      expect(result.maxScore).toBe(8);
    });

    it("calculates perfect score", () => {
      const def = makeDefinition(
        ["req1"],
        ["rec1"],
        ["opt1"]
      );
      const result = gradeIntent(def, {
        req1: "val",
        rec1: "val",
        opt1: "val",
      });
      expect(result.score).toBe(result.maxScore);
    });
  });

  describe("empty values", () => {
    it("counts only non-empty slot values", () => {
      const def = makeDefinition(["slot1", "slot2"], [], []);
      const result = gradeIntent(def, { slot1: "", slot2: "value" });
      expect(result.score).toBe(3);
    });

    it("scores zero for all empty values", () => {
      const def = makeDefinition(["slot1"], ["slot2"], ["slot3"]);
      const result = gradeIntent(def, {});
      expect(result.score).toBe(0);
    });
  });

  describe("extra slots", () => {
    it("ignores slots not in definition", () => {
      const def = makeDefinition(["slot1"], [], []);
      const result = gradeIntent(def, { 
        slot1: "value",
        extra_slot: "should be ignored"
      });
      expect(result.score).toBe(3);
      expect(result.maxScore).toBe(3);
    });
  });

  describe("real-world scenarios", () => {
    it("grades tanker request with all slots", () => {
      const def = makeDefinition(
        ["tanker_callsign"],
        ["own_callsign"],
        ["fuel_state"]
      );
      const result = gradeIntent(def, {
        tanker_callsign: "Texaco",
        own_callsign: "Viper 1",
        fuel_state: "5.0",
      });
      expect(result.score).toBe(6);
      expect(result.maxScore).toBe(6);
    });

    it("grades ball call missing optional fuel state", () => {
      const def = makeDefinition(
        ["carrier_name", "own_callsign"],
        ["fuel_state"],
        []
      );
      const result = gradeIntent(def, {
        carrier_name: "Carrier",
        own_callsign: "Viper 1",
      });
      expect(result.score).toBe(6);
      expect(result.maxScore).toBe(8);
    });

    it("grades minimal valid intent", () => {
      const def = makeDefinition(
        ["recipient"],
        ["side"],
        ["position"]
      );
      const result = gradeIntent(def, {
        recipient: "Flight",
      });
      expect(result.score).toBe(3);
      expect(result.maxScore).toBe(6);
    });
  });
});
