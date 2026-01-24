"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
const grading_1 = require("./grading");
const makeDefinition = (required = [], recommended = [], optional = []) => ({
    id: "COMMS.TEST",
    category: "comms",
    triggers: [],
    goldLines: { dcs: "" },
    slots: { required, recommended, optional },
});
(0, vitest_1.describe)("gradeIntent", () => {
    (0, vitest_1.describe)("scoring weights", () => {
        (0, vitest_1.it)("scores required slots at 3 points each", () => {
            const def = makeDefinition(["slot1", "slot2"], [], []);
            const result = (0, grading_1.gradeIntent)(def, { slot1: "value1", slot2: "value2" });
            (0, vitest_1.expect)(result.score).toBe(6);
        });
        (0, vitest_1.it)("scores recommended slots at 2 points each", () => {
            const def = makeDefinition([], ["slot1", "slot2"], []);
            const result = (0, grading_1.gradeIntent)(def, { slot1: "value1", slot2: "value2" });
            (0, vitest_1.expect)(result.score).toBe(4);
        });
        (0, vitest_1.it)("scores optional slots at 1 point each", () => {
            const def = makeDefinition([], [], ["slot1", "slot2"]);
            const result = (0, grading_1.gradeIntent)(def, { slot1: "value1", slot2: "value2" });
            (0, vitest_1.expect)(result.score).toBe(2);
        });
    });
    (0, vitest_1.describe)("max score calculation", () => {
        (0, vitest_1.it)("calculates max score correctly", () => {
            const def = makeDefinition(["req1", "req2"], ["rec1"], ["opt1", "opt2", "opt3"]);
            const result = (0, grading_1.gradeIntent)(def, {});
            (0, vitest_1.expect)(result.maxScore).toBe(11);
        });
        (0, vitest_1.it)("returns 0 max score for empty slot definition", () => {
            const def = makeDefinition([], [], []);
            const result = (0, grading_1.gradeIntent)(def, {});
            (0, vitest_1.expect)(result.maxScore).toBe(0);
        });
    });
    (0, vitest_1.describe)("partial fills", () => {
        (0, vitest_1.it)("scores partial required slot fill", () => {
            const def = makeDefinition(["slot1", "slot2"], [], []);
            const result = (0, grading_1.gradeIntent)(def, { slot1: "value1" });
            (0, vitest_1.expect)(result.score).toBe(3);
            (0, vitest_1.expect)(result.maxScore).toBe(6);
        });
        (0, vitest_1.it)("scores partial recommended slot fill", () => {
            const def = makeDefinition([], ["slot1", "slot2", "slot3"], []);
            const result = (0, grading_1.gradeIntent)(def, { slot1: "value1", slot3: "value3" });
            (0, vitest_1.expect)(result.score).toBe(4);
            (0, vitest_1.expect)(result.maxScore).toBe(6);
        });
        (0, vitest_1.it)("scores partial optional slot fill", () => {
            const def = makeDefinition([], [], ["slot1", "slot2"]);
            const result = (0, grading_1.gradeIntent)(def, { slot2: "value2" });
            (0, vitest_1.expect)(result.score).toBe(1);
            (0, vitest_1.expect)(result.maxScore).toBe(2);
        });
    });
    (0, vitest_1.describe)("mixed slot types", () => {
        (0, vitest_1.it)("scores all slot types together", () => {
            const def = makeDefinition(["required1"], ["recommended1", "recommended2"], ["optional1"]);
            const result = (0, grading_1.gradeIntent)(def, {
                required1: "val",
                recommended1: "val",
                optional1: "val",
            });
            (0, vitest_1.expect)(result.score).toBe(6);
            (0, vitest_1.expect)(result.maxScore).toBe(8);
        });
        (0, vitest_1.it)("calculates perfect score", () => {
            const def = makeDefinition(["req1"], ["rec1"], ["opt1"]);
            const result = (0, grading_1.gradeIntent)(def, {
                req1: "val",
                rec1: "val",
                opt1: "val",
            });
            (0, vitest_1.expect)(result.score).toBe(result.maxScore);
        });
    });
    (0, vitest_1.describe)("empty values", () => {
        (0, vitest_1.it)("counts only non-empty slot values", () => {
            const def = makeDefinition(["slot1", "slot2"], [], []);
            const result = (0, grading_1.gradeIntent)(def, { slot1: "", slot2: "value" });
            (0, vitest_1.expect)(result.score).toBe(3);
        });
        (0, vitest_1.it)("scores zero for all empty values", () => {
            const def = makeDefinition(["slot1"], ["slot2"], ["slot3"]);
            const result = (0, grading_1.gradeIntent)(def, {});
            (0, vitest_1.expect)(result.score).toBe(0);
        });
    });
    (0, vitest_1.describe)("extra slots", () => {
        (0, vitest_1.it)("ignores slots not in definition", () => {
            const def = makeDefinition(["slot1"], [], []);
            const result = (0, grading_1.gradeIntent)(def, {
                slot1: "value",
                extra_slot: "should be ignored"
            });
            (0, vitest_1.expect)(result.score).toBe(3);
            (0, vitest_1.expect)(result.maxScore).toBe(3);
        });
    });
    (0, vitest_1.describe)("real-world scenarios", () => {
        (0, vitest_1.it)("grades tanker request with all slots", () => {
            const def = makeDefinition(["tanker_callsign"], ["own_callsign"], ["fuel_state"]);
            const result = (0, grading_1.gradeIntent)(def, {
                tanker_callsign: "Texaco",
                own_callsign: "Viper 1",
                fuel_state: "5.0",
            });
            (0, vitest_1.expect)(result.score).toBe(6);
            (0, vitest_1.expect)(result.maxScore).toBe(6);
        });
        (0, vitest_1.it)("grades ball call missing optional fuel state", () => {
            const def = makeDefinition(["carrier_name", "own_callsign"], ["fuel_state"], []);
            const result = (0, grading_1.gradeIntent)(def, {
                carrier_name: "Carrier",
                own_callsign: "Viper 1",
            });
            (0, vitest_1.expect)(result.score).toBe(6);
            (0, vitest_1.expect)(result.maxScore).toBe(8);
        });
        (0, vitest_1.it)("grades minimal valid intent", () => {
            const def = makeDefinition(["recipient"], ["side"], ["position"]);
            const result = (0, grading_1.gradeIntent)(def, {
                recipient: "Flight",
            });
            (0, vitest_1.expect)(result.score).toBe(3);
            (0, vitest_1.expect)(result.maxScore).toBe(6);
        });
    });
});
