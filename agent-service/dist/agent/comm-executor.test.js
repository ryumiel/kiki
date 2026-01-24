"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const comm_executor_1 = require("./comm-executor");
describe("Comm Executor", () => {
    it("loads comm mappings from JSON", () => {
        const data = (0, comm_executor_1.loadCommMappings)();
        expect(data.version).toBe("1.0.0");
        expect(data.aircraft).toBe("F-14B");
        expect(data.mappings.length).toBeGreaterThan(0);
    });
    it("finds tanker refuel mapping", () => {
        const mapping = (0, comm_executor_1.findCommMapping)("COMMS.TANKER_REQUEST_REFUEL");
        expect(mapping).toBeDefined();
        expect(mapping.key_sequence).toEqual([8, 1, 1]);
        expect(mapping.category).toBe("tanker");
    });
    it("finds ball call mapping", () => {
        const mapping = (0, comm_executor_1.findCommMapping)("COMMS.BALL_CALL");
        expect(mapping).toBeDefined();
        expect(mapping.key_sequence).toEqual([8, 4, 4]);
        expect(mapping.category).toBe("carrier");
    });
    it("returns undefined for unknown intent", () => {
        const mapping = (0, comm_executor_1.findCommMapping)("COMMS.UNKNOWN");
        expect(mapping).toBeUndefined();
    });
    it("builds correct tool request", () => {
        const mapping = (0, comm_executor_1.findCommMapping)("COMMS.AWACS_PICTURE");
        const request = (0, comm_executor_1.buildCommToolRequest)(mapping);
        expect(request.tool_id).toBe("dcs.comm.execute");
        expect(request.args.intent_id).toBe("COMMS.AWACS_PICTURE");
        expect(request.args.key_sequence).toEqual([8, 2, 2]);
    });
    it("cooldown check passes when no recent execution", () => {
        const result = (0, comm_executor_1.checkCooldown)("COMMS.TEST_NEW", 10);
        expect(result).toBe(true);
    });
    it("cooldown check fails after recent execution", () => {
        (0, comm_executor_1.recordExecution)("COMMS.TEST_COOLDOWN");
        const result = (0, comm_executor_1.checkCooldown)("COMMS.TEST_COOLDOWN", 60);
        expect(result).toBe(false);
    });
});
