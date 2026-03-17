import { describe, expect, it } from "vitest";
import { recognizeIntent } from "./intent";

describe("recognizeIntent", () => {
  describe("trigger matching", () => {
    it("matches tanker refuel request", () => {
      const result = recognizeIntent("Texaco, Viper 1, request refuel");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
    });

    it("matches ball call", () => {
      const result = recognizeIntent("Carrier, Viper 1, ball, state 4.5");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.BALL_CALL");
    });

    it("matches marshal checkin", () => {
      const result = recognizeIntent("Marshal, Mustang 21, marshal check in");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.MARSHAL_CHECKIN");
    });

    it("matches ready precontact", () => {
      const result = recognizeIntent("Shell, Viper 1, ready precontact");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.TANKER_READY_PRECONTACT");
    });

    it("matches disconnect", () => {
      const result = recognizeIntent("Arco, disconnecting");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.TANKER_REFUELING_COMPLETE");
    });

    it("matches AWACS declare", () => {
      const result = recognizeIntent("Overlord, declare");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.AWACS_DECLARE");
    });

    it("matches AWACS picture", () => {
      const result = recognizeIntent("Magic, request picture");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.AWACS_PICTURE");
    });

    it("matches tower takeoff", () => {
      const result = recognizeIntent("Tower, Viper 1, request takeoff");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.ATC_TOWER_REQUEST_TAKEOFF");
    });

    it("matches wingman rejoin", () => {
      const result = recognizeIntent("Flight, rejoin");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.WINGMAN_REJOIN");
    });

    it("matches wingman engage", () => {
      const result = recognizeIntent("Two, engage bandits");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.WINGMAN_ATTACK");
    });
  });

  describe("case insensitivity", () => {
    it("matches uppercase triggers", () => {
      const result = recognizeIntent("TEXACO, REQUEST REFUEL");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
    });

    it("matches mixed case triggers", () => {
      const result = recognizeIntent("Overlord, Bogey Dope");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.AWACS_DECLARE");
    });
  });

  describe("no match", () => {
    it("returns null for unrecognized transcript", () => {
      const result = recognizeIntent("weather report requested");
      expect(result).toBeNull();
    });

    it("returns null for empty string", () => {
      const result = recognizeIntent("");
      expect(result).toBeNull();
    });

    it("returns null for partial trigger", () => {
      const result = recognizeIntent("refuel please");
      expect(result).toBeNull();
    });
  });

  describe("slot extraction integration", () => {
    it("extracts slots for tanker request", () => {
      const result = recognizeIntent("Texaco, Viper 1, request refuel");
      expect(result).not.toBeNull();
      expect(result!.slots.tanker_callsign).toBe("Texaco");
      expect(result!.slots.own_callsign).toBe("Viper 1");
    });

    it("extracts slots for ball call", () => {
      const result = recognizeIntent("Carrier, Mustang 21, ball, state 4.5");
      expect(result).not.toBeNull();
      expect(result!.slots.carrier_name).toBe("Carrier");
      expect(result!.slots.own_callsign).toBe("Mustang 21");
      expect(result!.slots.fuel_state).toBe("4.5");
    });

    it("extracts slots for AWACS declare", () => {
      const result = recognizeIntent("Overlord, Viper 1, bogey dope");
      expect(result).not.toBeNull();
      expect(result!.slots.awacs_callsign).toBe("Overlord");
      expect(result!.slots.own_callsign).toBe("Viper 1");
    });
  });

  describe("missing slots tracking", () => {
    it("reports missing required slots", () => {
      const result = recognizeIntent("Carrier, ball");
      expect(result).not.toBeNull();
      expect(result!.missingSlots).toContain("own_callsign");
    });

    it("reports no missing slots when all required present", () => {
      const result = recognizeIntent("Carrier, Viper 1, ball");
      expect(result).not.toBeNull();
      expect(result!.missingSlots).toHaveLength(0);
    });
  });

  describe("corrected line generation", () => {
    it("generates corrected line for tanker request", () => {
      const result = recognizeIntent("Texaco, Viper 1, request refuel");
      expect(result).not.toBeNull();
      expect(result!.correctedLine).toContain("request refuel");
    });

    it("generates corrected line for ball call", () => {
      const result = recognizeIntent("Mother, Viper 1, ball, state 4.5");
      expect(result).not.toBeNull();
      expect(result!.correctedLine).toContain("ball");
    });
  });

  describe("confidence score", () => {
    it("returns a confidence score", () => {
      const result = recognizeIntent("Texaco, request refuel");
      expect(result).not.toBeNull();
      expect(result!.confidence).toBeGreaterThan(0);
      expect(result!.confidence).toBeLessThanOrEqual(1);
    });
  });

  describe("first match priority", () => {
    it("returns first matching intent based on definition order", () => {
      const result = recognizeIntent("Shell, Viper 1, ready precontact");
      expect(result).not.toBeNull();
      expect(result!.intent).toBe("COMMS.TANKER_READY_PRECONTACT");
    });
  });
});
