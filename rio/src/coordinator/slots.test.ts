import { describe, expect, it } from "vitest";
import type { Intent } from "../contracts/index";
import type { IntentDefinition } from "../data/intent-definitions";
import { extractSlots } from "./slots";

const makeDefinition = (
  required: string[] = [],
  recommended: string[] = [],
  optional: string[] = [],
): IntentDefinition => ({
  id: "COMMS.GROUND_POWER_ON" as Intent,
  category: "comms",
  triggers: [],
  goldLines: { dcs: "" },
  slots: { required, recommended, optional },
});

describe("extractSlots", () => {
  describe("callsign extraction", () => {
    it("extracts callsign with number", () => {
      const def = makeDefinition(["own_callsign"]);
      const result = extractSlots("Viper 1 request refuel", def);
      expect(result.own_callsign).toBe("Viper 1");
    });

    it("extracts callsign with multi-digit number", () => {
      const def = makeDefinition(["own_callsign"]);
      const result = extractSlots("Mustang 21 checking in", def);
      expect(result.own_callsign).toBe("Mustang 21");
    });

    it("title-cases callsign", () => {
      const def = makeDefinition(["own_callsign"]);
      const result = extractSlots("VIPER 1 ready", def);
      expect(result.own_callsign).toBe("Viper 1");
    });

    it("returns undefined when no callsign present", () => {
      const def = makeDefinition(["own_callsign"]);
      const result = extractSlots("request refuel", def);
      expect(result.own_callsign).toBeUndefined();
    });
  });

  describe("tanker callsign extraction", () => {
    it("extracts texaco", () => {
      const def = makeDefinition(["tanker_callsign"]);
      const result = extractSlots("Texaco request refuel", def);
      expect(result.tanker_callsign).toBe("Texaco");
    });

    it("extracts arco", () => {
      const def = makeDefinition(["tanker_callsign"]);
      const result = extractSlots("approaching arco for refuel", def);
      expect(result.tanker_callsign).toBe("Arco");
    });

    it("extracts shell", () => {
      const def = makeDefinition(["tanker_callsign"]);
      const result = extractSlots("shell, viper 1, ready precontact", def);
      expect(result.tanker_callsign).toBe("Shell");
    });
  });

  describe("AWACS callsign extraction", () => {
    it("extracts overlord", () => {
      const def = makeDefinition(["awacs_callsign"]);
      const result = extractSlots("Overlord, bogey dope", def);
      expect(result.awacs_callsign).toBe("Overlord");
    });

    it("extracts magic", () => {
      const def = makeDefinition(["awacs_callsign"]);
      const result = extractSlots("Magic, declare", def);
      expect(result.awacs_callsign).toBe("Magic");
    });
  });

  describe("ATC unit extraction", () => {
    it("extracts tower", () => {
      const def = makeDefinition(["atc_unit_name"]);
      const result = extractSlots("Tower, Viper 1, request takeoff", def);
      expect(result.atc_unit_name).toBe("Tower");
    });
  });

  describe("carrier name extraction", () => {
    it("extracts carrier", () => {
      const def = makeDefinition(["carrier_name"]);
      const result = extractSlots("Carrier, Viper 1, inbound", def);
      expect(result.carrier_name).toBe("Carrier");
    });

    it("extracts mother", () => {
      const def = makeDefinition(["carrier_name"]);
      const result = extractSlots("Mother, Viper 1, ball", def);
      expect(result.carrier_name).toBe("Carrier");
    });

    it("extracts marshal as Marshal", () => {
      const def = makeDefinition(["carrier_name"]);
      const result = extractSlots("Marshal, inbound angels 10", def);
      expect(result.carrier_name).toBe("Marshal");
    });
  });

  describe("altitude extraction", () => {
    it("extracts angels altitude", () => {
      const def = makeDefinition(["altitude"]);
      const result = extractSlots("inbound angels 10", def);
      expect(result.altitude).toBe("10");
    });

    it("extracts explicit altitude", () => {
      const def = makeDefinition(["altitude"]);
      const result = extractSlots("climbing to altitude 25", def);
      expect(result.altitude).toBe("25");
    });

    it("extracts decimal altitude", () => {
      const def = makeDefinition(["altitude"]);
      const result = extractSlots("angels 3.5", def);
      expect(result.altitude).toBe("3.5");
    });
  });

  describe("range extraction", () => {
    it("extracts nm range", () => {
      const def = makeDefinition(["range"]);
      const result = extractSlots("bogey 15nm", def);
      expect(result.range).toBe("15nm");
    });

    it("extracts miles range", () => {
      const def = makeDefinition(["range"]);
      const result = extractSlots("target 20 miles", def);
      expect(result.range).toBe("20miles");
    });

    it("extracts decimal range", () => {
      const def = makeDefinition(["range"]);
      const result = extractSlots("2.5nm out", def);
      expect(result.range).toBe("2.5nm");
    });
  });

  describe("fuel state extraction", () => {
    it("extracts fuel state", () => {
      const def = makeDefinition(["fuel_state"]);
      const result = extractSlots("ball state 4.5", def);
      expect(result.fuel_state).toBe("4.5");
    });

    it("extracts integer fuel state", () => {
      const def = makeDefinition(["fuel_state"]);
      const result = extractSlots("state 8", def);
      expect(result.fuel_state).toBe("8");
    });
  });

  describe("recipient extraction", () => {
    it("extracts flight", () => {
      const def = makeDefinition(["recipient"]);
      const result = extractSlots("flight, rejoin", def);
      expect(result.recipient).toBe("Flight");
    });

    it("extracts wingman", () => {
      const def = makeDefinition(["recipient"]);
      const result = extractSlots("wingman, cover me", def);
      expect(result.recipient).toBe("Wingman");
    });

    it("extracts numbered elements", () => {
      const def = makeDefinition(["recipient"]);
      expect(extractSlots("two, engage bandits", def).recipient).toBe("Two");
      expect(extractSlots("three, form up", def).recipient).toBe("Three");
      expect(extractSlots("four, rejoin", def).recipient).toBe("Four");
    });
  });

  describe("command extraction", () => {
    it("extracts cover me command", () => {
      const def = makeDefinition(["command"]);
      const result = extractSlots("wingman cover me", def);
      expect(result.command).toBe("cover_me");
    });

    it("extracts engage command", () => {
      const def = makeDefinition(["command"]);
      const result = extractSlots("two engage bandits", def);
      expect(result.command).toBe("engage_bandits");
    });
  });

  describe("slot filtering", () => {
    it("only returns allowed slots", () => {
      const def = makeDefinition(["tanker_callsign"], [], []);
      const result = extractSlots("Texaco, Viper 1, request refuel", def);
      expect(result.tanker_callsign).toBe("Texaco");
      expect(result.own_callsign).toBeUndefined();
    });

    it("includes recommended and optional slots", () => {
      const def = makeDefinition(
        ["tanker_callsign"],
        ["own_callsign"],
        ["fuel_state"],
      );
      const result = extractSlots("Texaco, Viper 1, state 5", def);
      expect(result.tanker_callsign).toBe("Texaco");
      expect(result.own_callsign).toBe("Viper 1");
      expect(result.fuel_state).toBe("5");
    });
  });

  describe("complex transcripts", () => {
    it("extracts multiple slots from ball call", () => {
      const def = makeDefinition(
        ["carrier_name", "own_callsign"],
        ["fuel_state"],
        [],
      );
      const result = extractSlots("Carrier, Viper 1, ball, state 4.5", def);
      expect(result.carrier_name).toBe("Carrier");
      expect(result.own_callsign).toBe("Viper 1");
      expect(result.fuel_state).toBe("4.5");
    });

    it("extracts slots from marshal checkin", () => {
      const def = makeDefinition(
        ["carrier_name", "own_callsign"],
        ["altitude"],
        [],
      );
      const result = extractSlots(
        "Marshal, Mustang 21, inbound angels 15",
        def,
      );
      expect(result.carrier_name).toBe("Marshal");
      expect(result.own_callsign).toBe("Mustang 21");
      expect(result.altitude).toBe("15");
    });
  });
});
