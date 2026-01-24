"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
const slots_1 = require("./slots");
const makeDefinition = (required = [], recommended = [], optional = []) => ({
    id: "COMMS.TEST",
    category: "comms",
    triggers: [],
    goldLines: { dcs: "" },
    slots: { required, recommended, optional },
});
(0, vitest_1.describe)("extractSlots", () => {
    (0, vitest_1.describe)("callsign extraction", () => {
        (0, vitest_1.it)("extracts callsign with number", () => {
            const def = makeDefinition(["own_callsign"]);
            const result = (0, slots_1.extractSlots)("Viper 1 request refuel", def);
            (0, vitest_1.expect)(result.own_callsign).toBe("Viper 1");
        });
        (0, vitest_1.it)("extracts callsign with multi-digit number", () => {
            const def = makeDefinition(["own_callsign"]);
            const result = (0, slots_1.extractSlots)("Mustang 21 checking in", def);
            (0, vitest_1.expect)(result.own_callsign).toBe("Mustang 21");
        });
        (0, vitest_1.it)("title-cases callsign", () => {
            const def = makeDefinition(["own_callsign"]);
            const result = (0, slots_1.extractSlots)("VIPER 1 ready", def);
            (0, vitest_1.expect)(result.own_callsign).toBe("Viper 1");
        });
        (0, vitest_1.it)("returns undefined when no callsign present", () => {
            const def = makeDefinition(["own_callsign"]);
            const result = (0, slots_1.extractSlots)("request refuel", def);
            (0, vitest_1.expect)(result.own_callsign).toBeUndefined();
        });
    });
    (0, vitest_1.describe)("tanker callsign extraction", () => {
        (0, vitest_1.it)("extracts texaco", () => {
            const def = makeDefinition(["tanker_callsign"]);
            const result = (0, slots_1.extractSlots)("Texaco request refuel", def);
            (0, vitest_1.expect)(result.tanker_callsign).toBe("Texaco");
        });
        (0, vitest_1.it)("extracts arco", () => {
            const def = makeDefinition(["tanker_callsign"]);
            const result = (0, slots_1.extractSlots)("approaching arco for refuel", def);
            (0, vitest_1.expect)(result.tanker_callsign).toBe("Arco");
        });
        (0, vitest_1.it)("extracts shell", () => {
            const def = makeDefinition(["tanker_callsign"]);
            const result = (0, slots_1.extractSlots)("shell, viper 1, ready precontact", def);
            (0, vitest_1.expect)(result.tanker_callsign).toBe("Shell");
        });
    });
    (0, vitest_1.describe)("AWACS callsign extraction", () => {
        (0, vitest_1.it)("extracts overlord", () => {
            const def = makeDefinition(["awacs_callsign"]);
            const result = (0, slots_1.extractSlots)("Overlord, bogey dope", def);
            (0, vitest_1.expect)(result.awacs_callsign).toBe("Overlord");
        });
        (0, vitest_1.it)("extracts magic", () => {
            const def = makeDefinition(["awacs_callsign"]);
            const result = (0, slots_1.extractSlots)("Magic, declare", def);
            (0, vitest_1.expect)(result.awacs_callsign).toBe("Magic");
        });
    });
    (0, vitest_1.describe)("ATC unit extraction", () => {
        (0, vitest_1.it)("extracts tower", () => {
            const def = makeDefinition(["atc_unit_name"]);
            const result = (0, slots_1.extractSlots)("Tower, Viper 1, request takeoff", def);
            (0, vitest_1.expect)(result.atc_unit_name).toBe("Tower");
        });
    });
    (0, vitest_1.describe)("carrier name extraction", () => {
        (0, vitest_1.it)("extracts carrier", () => {
            const def = makeDefinition(["carrier_name"]);
            const result = (0, slots_1.extractSlots)("Carrier, Viper 1, inbound", def);
            (0, vitest_1.expect)(result.carrier_name).toBe("Carrier");
        });
        (0, vitest_1.it)("extracts mother", () => {
            const def = makeDefinition(["carrier_name"]);
            const result = (0, slots_1.extractSlots)("Mother, Viper 1, ball", def);
            (0, vitest_1.expect)(result.carrier_name).toBe("Carrier");
        });
        (0, vitest_1.it)("extracts marshal as Marshal", () => {
            const def = makeDefinition(["carrier_name"]);
            const result = (0, slots_1.extractSlots)("Marshal, inbound angels 10", def);
            (0, vitest_1.expect)(result.carrier_name).toBe("Marshal");
        });
    });
    (0, vitest_1.describe)("altitude extraction", () => {
        (0, vitest_1.it)("extracts angels altitude", () => {
            const def = makeDefinition(["altitude"]);
            const result = (0, slots_1.extractSlots)("inbound angels 10", def);
            (0, vitest_1.expect)(result.altitude).toBe("10");
        });
        (0, vitest_1.it)("extracts explicit altitude", () => {
            const def = makeDefinition(["altitude"]);
            const result = (0, slots_1.extractSlots)("climbing to altitude 25", def);
            (0, vitest_1.expect)(result.altitude).toBe("25");
        });
        (0, vitest_1.it)("extracts decimal altitude", () => {
            const def = makeDefinition(["altitude"]);
            const result = (0, slots_1.extractSlots)("angels 3.5", def);
            (0, vitest_1.expect)(result.altitude).toBe("3.5");
        });
    });
    (0, vitest_1.describe)("range extraction", () => {
        (0, vitest_1.it)("extracts nm range", () => {
            const def = makeDefinition(["range"]);
            const result = (0, slots_1.extractSlots)("bogey 15nm", def);
            (0, vitest_1.expect)(result.range).toBe("15nm");
        });
        (0, vitest_1.it)("extracts miles range", () => {
            const def = makeDefinition(["range"]);
            const result = (0, slots_1.extractSlots)("target 20 miles", def);
            (0, vitest_1.expect)(result.range).toBe("20miles");
        });
        (0, vitest_1.it)("extracts decimal range", () => {
            const def = makeDefinition(["range"]);
            const result = (0, slots_1.extractSlots)("2.5nm out", def);
            (0, vitest_1.expect)(result.range).toBe("2.5nm");
        });
    });
    (0, vitest_1.describe)("fuel state extraction", () => {
        (0, vitest_1.it)("extracts fuel state", () => {
            const def = makeDefinition(["fuel_state"]);
            const result = (0, slots_1.extractSlots)("ball state 4.5", def);
            (0, vitest_1.expect)(result.fuel_state).toBe("4.5");
        });
        (0, vitest_1.it)("extracts integer fuel state", () => {
            const def = makeDefinition(["fuel_state"]);
            const result = (0, slots_1.extractSlots)("state 8", def);
            (0, vitest_1.expect)(result.fuel_state).toBe("8");
        });
    });
    (0, vitest_1.describe)("recipient extraction", () => {
        (0, vitest_1.it)("extracts flight", () => {
            const def = makeDefinition(["recipient"]);
            const result = (0, slots_1.extractSlots)("flight, rejoin", def);
            (0, vitest_1.expect)(result.recipient).toBe("Flight");
        });
        (0, vitest_1.it)("extracts wingman", () => {
            const def = makeDefinition(["recipient"]);
            const result = (0, slots_1.extractSlots)("wingman, cover me", def);
            (0, vitest_1.expect)(result.recipient).toBe("Wingman");
        });
        (0, vitest_1.it)("extracts numbered elements", () => {
            const def = makeDefinition(["recipient"]);
            (0, vitest_1.expect)((0, slots_1.extractSlots)("two, engage bandits", def).recipient).toBe("Two");
            (0, vitest_1.expect)((0, slots_1.extractSlots)("three, form up", def).recipient).toBe("Three");
            (0, vitest_1.expect)((0, slots_1.extractSlots)("four, rejoin", def).recipient).toBe("Four");
        });
    });
    (0, vitest_1.describe)("command extraction", () => {
        (0, vitest_1.it)("extracts cover me command", () => {
            const def = makeDefinition(["command"]);
            const result = (0, slots_1.extractSlots)("wingman cover me", def);
            (0, vitest_1.expect)(result.command).toBe("cover_me");
        });
        (0, vitest_1.it)("extracts engage command", () => {
            const def = makeDefinition(["command"]);
            const result = (0, slots_1.extractSlots)("two engage bandits", def);
            (0, vitest_1.expect)(result.command).toBe("engage_bandits");
        });
    });
    (0, vitest_1.describe)("slot filtering", () => {
        (0, vitest_1.it)("only returns allowed slots", () => {
            const def = makeDefinition(["tanker_callsign"], [], []);
            const result = (0, slots_1.extractSlots)("Texaco, Viper 1, request refuel", def);
            (0, vitest_1.expect)(result.tanker_callsign).toBe("Texaco");
            (0, vitest_1.expect)(result.own_callsign).toBeUndefined();
        });
        (0, vitest_1.it)("includes recommended and optional slots", () => {
            const def = makeDefinition(["tanker_callsign"], ["own_callsign"], ["fuel_state"]);
            const result = (0, slots_1.extractSlots)("Texaco, Viper 1, state 5", def);
            (0, vitest_1.expect)(result.tanker_callsign).toBe("Texaco");
            (0, vitest_1.expect)(result.own_callsign).toBe("Viper 1");
            (0, vitest_1.expect)(result.fuel_state).toBe("5");
        });
    });
    (0, vitest_1.describe)("complex transcripts", () => {
        (0, vitest_1.it)("extracts multiple slots from ball call", () => {
            const def = makeDefinition(["carrier_name", "own_callsign"], ["fuel_state"], []);
            const result = (0, slots_1.extractSlots)("Carrier, Viper 1, ball, state 4.5", def);
            (0, vitest_1.expect)(result.carrier_name).toBe("Carrier");
            (0, vitest_1.expect)(result.own_callsign).toBe("Viper 1");
            (0, vitest_1.expect)(result.fuel_state).toBe("4.5");
        });
        (0, vitest_1.it)("extracts slots from marshal checkin", () => {
            const def = makeDefinition(["carrier_name", "own_callsign"], ["altitude"], []);
            const result = (0, slots_1.extractSlots)("Marshal, Mustang 21, inbound angels 15", def);
            (0, vitest_1.expect)(result.carrier_name).toBe("Marshal");
            (0, vitest_1.expect)(result.own_callsign).toBe("Mustang 21");
            (0, vitest_1.expect)(result.altitude).toBe("15");
        });
    });
});
