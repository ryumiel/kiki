"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
const templates_1 = require("./templates");
const makeDefinition = (goldLines, required = [], recommended = [], optional = []) => ({
    id: "COMMS.TEST",
    category: "comms",
    triggers: [],
    goldLines,
    slots: { required, recommended, optional },
});
(0, vitest_1.describe)("renderGoldLine", () => {
    (0, vitest_1.describe)("basic substitution", () => {
        (0, vitest_1.it)("substitutes single placeholder", () => {
            const def = makeDefinition({ dcs: "Hello, {NAME}!" });
            const result = (0, templates_1.renderGoldLine)(def, { name: "World" });
            (0, vitest_1.expect)(result).toBe("Hello, World!");
        });
        (0, vitest_1.it)("substitutes multiple placeholders", () => {
            const def = makeDefinition({ dcs: "{TANKER}, {CALLSIGN}, request refuel." });
            const result = (0, templates_1.renderGoldLine)(def, {
                tanker: "Texaco",
                callsign: "Viper 1",
            });
            (0, vitest_1.expect)(result).toBe("Texaco, Viper 1, request refuel.");
        });
        (0, vitest_1.it)("handles underscores in slot names", () => {
            const def = makeDefinition({ dcs: "{OWN_CALLSIGN} checking in." });
            const result = (0, templates_1.renderGoldLine)(def, { own_callsign: "Mustang 21" });
            (0, vitest_1.expect)(result).toBe("Mustang 21 checking in.");
        });
    });
    (0, vitest_1.describe)("case handling", () => {
        (0, vitest_1.it)("matches placeholders case-insensitively", () => {
            const def = makeDefinition({ dcs: "{CARRIER}, {CALLSIGN}, ball." });
            const result = (0, templates_1.renderGoldLine)(def, {
                carrier: "Mother",
                callsign: "Viper 1",
            });
            (0, vitest_1.expect)(result).toBe("Mother, Viper 1, ball.");
        });
        (0, vitest_1.it)("handles lowercase slot keys", () => {
            const def = makeDefinition({ dcs: "{FUEL_STATE}" });
            const result = (0, templates_1.renderGoldLine)(def, { fuel_state: "4.5" });
            (0, vitest_1.expect)(result).toBe("4.5");
        });
    });
    (0, vitest_1.describe)("missing placeholders", () => {
        (0, vitest_1.it)("preserves unmatched placeholders", () => {
            const def = makeDefinition({ dcs: "{TANKER}, {CALLSIGN}, ready." });
            const result = (0, templates_1.renderGoldLine)(def, { tanker: "Texaco" });
            (0, vitest_1.expect)(result).toBe("Texaco, {CALLSIGN}, ready.");
        });
        (0, vitest_1.it)("preserves all placeholders when no slots provided", () => {
            const def = makeDefinition({ dcs: "{A}, {B}, {C}" });
            const result = (0, templates_1.renderGoldLine)(def, {});
            (0, vitest_1.expect)(result).toBe("{A}, {B}, {C}");
        });
    });
    (0, vitest_1.describe)("gold line selection", () => {
        (0, vitest_1.it)("prefers dcs template when available", () => {
            const def = makeDefinition({
                dcs: "DCS: {NAME}",
                il2: "IL2: {NAME}",
            });
            const result = (0, templates_1.renderGoldLine)(def, { name: "Test" });
            (0, vitest_1.expect)(result).toBe("DCS: Test");
        });
        (0, vitest_1.it)("falls back to first template when no dcs", () => {
            const def = makeDefinition({
                msfs: "MSFS: {NAME}",
                xplane: "XPlane: {NAME}",
            });
            const result = (0, templates_1.renderGoldLine)(def, { name: "Test" });
            (0, vitest_1.expect)(result).toBe("MSFS: Test");
        });
    });
    (0, vitest_1.describe)("real-world templates", () => {
        (0, vitest_1.it)("renders tanker request", () => {
            const def = makeDefinition({ dcs: "{TANKER}, {CALLSIGN}, request refuel." }, ["tanker_callsign"], ["own_callsign"]);
            const result = (0, templates_1.renderGoldLine)(def, {
                tanker: "Texaco",
                callsign: "Viper 1",
            });
            (0, vitest_1.expect)(result).toBe("Texaco, Viper 1, request refuel.");
        });
        (0, vitest_1.it)("renders ball call", () => {
            const def = makeDefinition({ dcs: "{CARRIER}, {CALLSIGN}, ball, {FUEL_STATE}." }, ["carrier_name", "own_callsign"], ["fuel_state"]);
            const result = (0, templates_1.renderGoldLine)(def, {
                carrier: "Carrier",
                callsign: "Viper 1",
                fuel_state: "4.5",
            });
            (0, vitest_1.expect)(result).toBe("Carrier, Viper 1, ball, 4.5.");
        });
        (0, vitest_1.it)("renders marshal checkin", () => {
            const def = makeDefinition({ dcs: "{CARRIER}, {CALLSIGN}, marshal, {ALTITUDE}." }, ["carrier_name", "own_callsign"], ["altitude"]);
            const result = (0, templates_1.renderGoldLine)(def, {
                carrier: "Marshal",
                callsign: "Mustang 21",
                altitude: "15",
            });
            (0, vitest_1.expect)(result).toBe("Marshal, Mustang 21, marshal, 15.");
        });
        (0, vitest_1.it)("renders wingman command", () => {
            const def = makeDefinition({ dcs: "{RECIPIENT}, rejoin." }, ["recipient"]);
            const result = (0, templates_1.renderGoldLine)(def, { recipient: "Flight" });
            (0, vitest_1.expect)(result).toBe("Flight, rejoin.");
        });
        (0, vitest_1.it)("renders AWACS request", () => {
            const def = makeDefinition({ dcs: "{AWACS}, {CALLSIGN}, request picture." }, ["awacs_callsign"], ["own_callsign"]);
            const result = (0, templates_1.renderGoldLine)(def, {
                awacs: "Overlord",
                callsign: "Viper 1",
            });
            (0, vitest_1.expect)(result).toBe("Overlord, Viper 1, request picture.");
        });
    });
    (0, vitest_1.describe)("edge cases", () => {
        (0, vitest_1.it)("handles empty template", () => {
            const def = makeDefinition({ dcs: "" });
            const result = (0, templates_1.renderGoldLine)(def, { name: "Test" });
            (0, vitest_1.expect)(result).toBe("");
        });
        (0, vitest_1.it)("handles template with no placeholders", () => {
            const def = makeDefinition({ dcs: "Static text only." });
            const result = (0, templates_1.renderGoldLine)(def, { name: "Ignored" });
            (0, vitest_1.expect)(result).toBe("Static text only.");
        });
        (0, vitest_1.it)("handles adjacent placeholders", () => {
            const def = makeDefinition({ dcs: "{A}{B}{C}" });
            const result = (0, templates_1.renderGoldLine)(def, { a: "1", b: "2", c: "3" });
            (0, vitest_1.expect)(result).toBe("123");
        });
        (0, vitest_1.it)("handles numeric values in slots", () => {
            const def = makeDefinition({ dcs: "Angels {ALTITUDE}" });
            const result = (0, templates_1.renderGoldLine)(def, { altitude: "15" });
            (0, vitest_1.expect)(result).toBe("Angels 15");
        });
    });
});
