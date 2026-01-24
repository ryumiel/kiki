"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
const intent_1 = require("./intent");
(0, vitest_1.describe)("recognizeIntent", () => {
    (0, vitest_1.describe)("trigger matching", () => {
        (0, vitest_1.it)("matches tanker refuel request", () => {
            const result = (0, intent_1.recognizeIntent)("Texaco, Viper 1, request refuel");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
        });
        (0, vitest_1.it)("matches ball call", () => {
            const result = (0, intent_1.recognizeIntent)("Carrier, Viper 1, ball, state 4.5");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.BALL_CALL");
        });
        (0, vitest_1.it)("matches marshal checkin", () => {
            const result = (0, intent_1.recognizeIntent)("Marshal, Mustang 21, marshal check in");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.MARSHAL_CHECKIN");
        });
        (0, vitest_1.it)("matches ready precontact", () => {
            const result = (0, intent_1.recognizeIntent)("Shell, Viper 1, ready precontact");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.TANKER_READY_PRECONTACT");
        });
        (0, vitest_1.it)("matches disconnect", () => {
            const result = (0, intent_1.recognizeIntent)("Arco, disconnecting");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.TANKER_DISCONNECT");
        });
        (0, vitest_1.it)("matches AWACS declare", () => {
            const result = (0, intent_1.recognizeIntent)("Overlord, declare");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.AWACS_DECLARE");
        });
        (0, vitest_1.it)("matches AWACS picture", () => {
            const result = (0, intent_1.recognizeIntent)("Magic, request picture");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.AWACS_PICTURE");
        });
        (0, vitest_1.it)("matches tower takeoff", () => {
            const result = (0, intent_1.recognizeIntent)("Tower, Viper 1, request takeoff");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.TOWER_TAKEOFF_REQUEST");
        });
        (0, vitest_1.it)("matches wingman rejoin", () => {
            const result = (0, intent_1.recognizeIntent)("Flight, rejoin");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.WINGMAN_REJOIN");
        });
        (0, vitest_1.it)("matches wingman engage", () => {
            const result = (0, intent_1.recognizeIntent)("Two, engage bandits");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.WINGMAN_ENGAGE_BANDITS");
        });
    });
    (0, vitest_1.describe)("case insensitivity", () => {
        (0, vitest_1.it)("matches uppercase triggers", () => {
            const result = (0, intent_1.recognizeIntent)("TEXACO, REQUEST REFUEL");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
        });
        (0, vitest_1.it)("matches mixed case triggers", () => {
            const result = (0, intent_1.recognizeIntent)("Overlord, Bogey Dope");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.AWACS_DECLARE");
        });
    });
    (0, vitest_1.describe)("no match", () => {
        (0, vitest_1.it)("returns null for unrecognized transcript", () => {
            const result = (0, intent_1.recognizeIntent)("weather report requested");
            (0, vitest_1.expect)(result).toBeNull();
        });
        (0, vitest_1.it)("returns null for empty string", () => {
            const result = (0, intent_1.recognizeIntent)("");
            (0, vitest_1.expect)(result).toBeNull();
        });
        (0, vitest_1.it)("returns null for partial trigger", () => {
            const result = (0, intent_1.recognizeIntent)("refuel please");
            (0, vitest_1.expect)(result).toBeNull();
        });
    });
    (0, vitest_1.describe)("slot extraction integration", () => {
        (0, vitest_1.it)("extracts slots for tanker request", () => {
            const result = (0, intent_1.recognizeIntent)("Texaco, Viper 1, request refuel");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.slots.tanker_callsign).toBe("Texaco");
            (0, vitest_1.expect)(result.slots.own_callsign).toBe("Viper 1");
        });
        (0, vitest_1.it)("extracts slots for ball call", () => {
            const result = (0, intent_1.recognizeIntent)("Carrier, Mustang 21, ball, state 4.5");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.slots.carrier_name).toBe("Carrier");
            (0, vitest_1.expect)(result.slots.own_callsign).toBe("Mustang 21");
            (0, vitest_1.expect)(result.slots.fuel_state).toBe("4.5");
        });
        (0, vitest_1.it)("extracts slots for AWACS declare", () => {
            const result = (0, intent_1.recognizeIntent)("Overlord, Viper 1, bogey dope");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.slots.awacs_callsign).toBe("Overlord");
            (0, vitest_1.expect)(result.slots.own_callsign).toBe("Viper 1");
        });
    });
    (0, vitest_1.describe)("missing slots tracking", () => {
        (0, vitest_1.it)("reports missing required slots", () => {
            const result = (0, intent_1.recognizeIntent)("Carrier, ball");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.missingSlots).toContain("own_callsign");
        });
        (0, vitest_1.it)("reports no missing slots when all required present", () => {
            const result = (0, intent_1.recognizeIntent)("Carrier, Viper 1, ball");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.missingSlots).toHaveLength(0);
        });
    });
    (0, vitest_1.describe)("corrected line generation", () => {
        (0, vitest_1.it)("generates corrected line for tanker request", () => {
            const result = (0, intent_1.recognizeIntent)("Texaco, Viper 1, request refuel");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.correctedLine).toContain("request refuel");
        });
        (0, vitest_1.it)("generates corrected line for ball call", () => {
            const result = (0, intent_1.recognizeIntent)("Mother, Viper 1, ball, state 4.5");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.correctedLine).toContain("ball");
        });
    });
    (0, vitest_1.describe)("confidence score", () => {
        (0, vitest_1.it)("returns a confidence score", () => {
            const result = (0, intent_1.recognizeIntent)("Texaco, request refuel");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.confidence).toBeGreaterThan(0);
            (0, vitest_1.expect)(result.confidence).toBeLessThanOrEqual(1);
        });
    });
    (0, vitest_1.describe)("first match priority", () => {
        (0, vitest_1.it)("returns first matching intent based on definition order", () => {
            const result = (0, intent_1.recognizeIntent)("Shell, Viper 1, ready precontact");
            (0, vitest_1.expect)(result).not.toBeNull();
            (0, vitest_1.expect)(result.intent).toBe("COMMS.TANKER_READY_PRECONTACT");
        });
    });
});
