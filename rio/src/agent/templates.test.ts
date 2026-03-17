import { describe, expect, it } from "vitest";
import type { Intent } from "../contracts/index";
import type { IntentDefinition } from "../data/intent-definitions";
import { renderGoldLine } from "./templates";

const makeDefinition = (
  goldLines: Record<string, string>,
  required: string[] = [],
  recommended: string[] = [],
  optional: string[] = [],
): IntentDefinition => ({
  id: "COMMS.GROUND_POWER_ON" as Intent,
  category: "comms",
  triggers: [],
  goldLines,
  slots: { required, recommended, optional },
});

describe("renderGoldLine", () => {
  describe("basic substitution", () => {
    it("substitutes single placeholder", () => {
      const def = makeDefinition({ dcs: "Hello, {NAME}!" });
      const result = renderGoldLine(def, { name: "World" });
      expect(result).toBe("Hello, World!");
    });

    it("substitutes multiple placeholders", () => {
      const def = makeDefinition({
        dcs: "{TANKER}, {CALLSIGN}, request refuel.",
      });
      const result = renderGoldLine(def, {
        tanker: "Texaco",
        callsign: "Viper 1",
      });
      expect(result).toBe("Texaco, Viper 1, request refuel.");
    });

    it("handles underscores in slot names", () => {
      const def = makeDefinition({ dcs: "{OWN_CALLSIGN} checking in." });
      const result = renderGoldLine(def, { own_callsign: "Mustang 21" });
      expect(result).toBe("Mustang 21 checking in.");
    });
  });

  describe("case handling", () => {
    it("matches placeholders case-insensitively", () => {
      const def = makeDefinition({ dcs: "{CARRIER}, {CALLSIGN}, ball." });
      const result = renderGoldLine(def, {
        carrier: "Mother",
        callsign: "Viper 1",
      });
      expect(result).toBe("Mother, Viper 1, ball.");
    });

    it("handles lowercase slot keys", () => {
      const def = makeDefinition({ dcs: "{FUEL_STATE}" });
      const result = renderGoldLine(def, { fuel_state: "4.5" });
      expect(result).toBe("4.5");
    });
  });

  describe("missing placeholders", () => {
    it("preserves unmatched placeholders", () => {
      const def = makeDefinition({ dcs: "{TANKER}, {CALLSIGN}, ready." });
      const result = renderGoldLine(def, { tanker: "Texaco" });
      expect(result).toBe("Texaco, {CALLSIGN}, ready.");
    });

    it("preserves all placeholders when no slots provided", () => {
      const def = makeDefinition({ dcs: "{A}, {B}, {C}" });
      const result = renderGoldLine(def, {});
      expect(result).toBe("{A}, {B}, {C}");
    });
  });

  describe("gold line selection", () => {
    it("prefers dcs template when available", () => {
      const def = makeDefinition({
        dcs: "DCS: {NAME}",
        il2: "IL2: {NAME}",
      });
      const result = renderGoldLine(def, { name: "Test" });
      expect(result).toBe("DCS: Test");
    });

    it("falls back to first template when no dcs", () => {
      const def = makeDefinition({
        msfs: "MSFS: {NAME}",
        xplane: "XPlane: {NAME}",
      });
      const result = renderGoldLine(def, { name: "Test" });
      expect(result).toBe("MSFS: Test");
    });
  });

  describe("real-world templates", () => {
    it("renders tanker request", () => {
      const def = makeDefinition(
        { dcs: "{TANKER}, {CALLSIGN}, request refuel." },
        ["tanker_callsign"],
        ["own_callsign"],
      );
      const result = renderGoldLine(def, {
        tanker: "Texaco",
        callsign: "Viper 1",
      });
      expect(result).toBe("Texaco, Viper 1, request refuel.");
    });

    it("renders ball call", () => {
      const def = makeDefinition(
        { dcs: "{CARRIER}, {CALLSIGN}, ball, {FUEL_STATE}." },
        ["carrier_name", "own_callsign"],
        ["fuel_state"],
      );
      const result = renderGoldLine(def, {
        carrier: "Carrier",
        callsign: "Viper 1",
        fuel_state: "4.5",
      });
      expect(result).toBe("Carrier, Viper 1, ball, 4.5.");
    });

    it("renders marshal checkin", () => {
      const def = makeDefinition(
        { dcs: "{CARRIER}, {CALLSIGN}, marshal, {ALTITUDE}." },
        ["carrier_name", "own_callsign"],
        ["altitude"],
      );
      const result = renderGoldLine(def, {
        carrier: "Marshal",
        callsign: "Mustang 21",
        altitude: "15",
      });
      expect(result).toBe("Marshal, Mustang 21, marshal, 15.");
    });

    it("renders wingman command", () => {
      const def = makeDefinition({ dcs: "{RECIPIENT}, rejoin." }, [
        "recipient",
      ]);
      const result = renderGoldLine(def, { recipient: "Flight" });
      expect(result).toBe("Flight, rejoin.");
    });

    it("renders AWACS request", () => {
      const def = makeDefinition(
        { dcs: "{AWACS}, {CALLSIGN}, request picture." },
        ["awacs_callsign"],
        ["own_callsign"],
      );
      const result = renderGoldLine(def, {
        awacs: "Overlord",
        callsign: "Viper 1",
      });
      expect(result).toBe("Overlord, Viper 1, request picture.");
    });
  });

  describe("edge cases", () => {
    it("handles empty template", () => {
      const def = makeDefinition({ dcs: "" });
      const result = renderGoldLine(def, { name: "Test" });
      expect(result).toBe("");
    });

    it("handles template with no placeholders", () => {
      const def = makeDefinition({ dcs: "Static text only." });
      const result = renderGoldLine(def, { name: "Ignored" });
      expect(result).toBe("Static text only.");
    });

    it("handles adjacent placeholders", () => {
      const def = makeDefinition({ dcs: "{A}{B}{C}" });
      const result = renderGoldLine(def, { a: "1", b: "2", c: "3" });
      expect(result).toBe("123");
    });

    it("handles numeric values in slots", () => {
      const def = makeDefinition({ dcs: "Angels {ALTITUDE}" });
      const result = renderGoldLine(def, { altitude: "15" });
      expect(result).toBe("Angels 15");
    });
  });
});
