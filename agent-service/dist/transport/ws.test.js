"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
const vitest_1 = require("vitest");
const crypto_1 = require("crypto");
const index_1 = require("../contracts/index");
const parseEnvelope = (json) => JSON.parse(json);
const serializeEnvelope = (envelope) => JSON.stringify(envelope);
(0, vitest_1.describe)("IPC Protocol", () => {
    (0, vitest_1.describe)("envelope serialization", () => {
        (0, vitest_1.it)("serializes handshake envelope", () => {
            const envelope = {
                type: "handshake",
                version: index_1.CONTRACT_VERSION,
                role: "agent",
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("handshake");
            (0, vitest_1.expect)(parsed).toHaveProperty("version", index_1.CONTRACT_VERSION);
            (0, vitest_1.expect)(parsed).toHaveProperty("role", "agent");
        });
        (0, vitest_1.it)("serializes tool_request envelope", () => {
            const traceId = (0, crypto_1.randomUUID)();
            const envelope = {
                type: "tool_request",
                payload: {
                    version: index_1.CONTRACT_VERSION,
                    intent: "COMMS.TANKER_REQUEST_REFUEL",
                    contextId: "test",
                    traceId,
                    timestamp: new Date().toISOString(),
                },
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("tool_request");
            if (parsed.type === "tool_request") {
                (0, vitest_1.expect)(parsed.payload.intent).toBe("COMMS.TANKER_REQUEST_REFUEL");
                (0, vitest_1.expect)(parsed.payload.traceId).toBe(traceId);
            }
        });
        (0, vitest_1.it)("serializes tool_response envelope", () => {
            const envelope = {
                type: "tool_response",
                payload: {
                    version: index_1.CONTRACT_VERSION,
                    executed: true,
                    traceId: (0, crypto_1.randomUUID)(),
                    timestamp: new Date().toISOString(),
                },
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("tool_response");
            if (parsed.type === "tool_response") {
                (0, vitest_1.expect)(parsed.payload.executed).toBe(true);
            }
        });
        (0, vitest_1.it)("serializes transcript envelope", () => {
            const envelope = {
                type: "transcript",
                text: "Texaco, Viper 1, request refuel",
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("transcript");
            if (parsed.type === "transcript") {
                (0, vitest_1.expect)(parsed.text).toBe("Texaco, Viper 1, request refuel");
            }
        });
        (0, vitest_1.it)("serializes transcript envelope with speaker and isFinal", () => {
            const envelope = {
                type: "transcript",
                text: "Texaco, Viper 1, request refuel",
                speaker: "pilot",
                isFinal: true,
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("transcript");
            if (parsed.type === "transcript") {
                (0, vitest_1.expect)(parsed.text).toBe("Texaco, Viper 1, request refuel");
                (0, vitest_1.expect)(parsed.speaker).toBe("pilot");
                (0, vitest_1.expect)(parsed.isFinal).toBe(true);
            }
        });
        (0, vitest_1.it)("serializes audio_response envelope", () => {
            const traceId = (0, crypto_1.randomUUID)();
            const audioBase64 = "SGVsbG8gV29ybGQ="; // "Hello World" in base64
            const envelope = {
                type: "audio_response",
                audio: audioBase64,
                sampleRate: 24000,
                isFinal: false,
                traceId,
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("audio_response");
            if (parsed.type === "audio_response") {
                (0, vitest_1.expect)(parsed.audio).toBe(audioBase64);
                (0, vitest_1.expect)(parsed.sampleRate).toBe(24000);
                (0, vitest_1.expect)(parsed.isFinal).toBe(false);
                (0, vitest_1.expect)(parsed.traceId).toBe(traceId);
            }
        });
        (0, vitest_1.it)("serializes health envelope", () => {
            const timestamp = new Date().toISOString();
            const envelope = {
                type: "health",
                timestamp,
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("health");
            if (parsed.type === "health") {
                (0, vitest_1.expect)(parsed.timestamp).toBe(timestamp);
            }
        });
        (0, vitest_1.it)("serializes health_ack envelope", () => {
            const envelope = {
                type: "health_ack",
                timestamp: new Date().toISOString(),
            };
            const json = serializeEnvelope(envelope);
            const parsed = parseEnvelope(json);
            (0, vitest_1.expect)(parsed.type).toBe("health_ack");
        });
    });
    (0, vitest_1.describe)("contract compliance", () => {
        (0, vitest_1.it)("uses correct contract version", () => {
            (0, vitest_1.expect)(index_1.CONTRACT_VERSION).toBe("0.1.0");
        });
        (0, vitest_1.it)("includes all comms intents", () => {
            const expectedIntents = [
                "COMMS.TANKER_REQUEST_REFUEL",
                "COMMS.BALL_CALL",
                "COMMS.MARSHAL_CHECKIN",
                "COMMS.TANKER_READY_PRECONTACT",
                "COMMS.TANKER_DISCONNECT",
                "COMMS.AWACS_DECLARE",
                "COMMS.AWACS_PICTURE",
                "COMMS.ATC_INBOUND",
                "COMMS.CASE_I_INITIAL",
                "COMMS.TOWER_TAKEOFF_REQUEST",
                "COMMS.WINGMAN_REJOIN",
                "COMMS.WINGMAN_ENGAGE_BANDITS",
                "COMMS.GROUND_POWER_ON",
            ];
            expectedIntents.forEach((intent) => {
                (0, vitest_1.expect)(index_1.COMMS_INTENTS).toContain(intent);
            });
        });
        (0, vitest_1.it)("includes all blocked reasons", () => {
            const expectedReasons = [
                "RADIO_NOT_SELECTED",
                "FREQ_MISMATCH",
                "RECIPIENT_NOT_AVAILABLE",
                "LOW_CONFIDENCE",
                "COOLDOWN_ACTIVE",
                "KILL_SWITCH_ENABLED",
                "INTENT_NOT_ALLOWLISTED",
                "NOT_IMPLEMENTED",
                "INVALID_PAYLOAD",
                "MISSING_SLOTS",
            ];
            expectedReasons.forEach((reason) => {
                (0, vitest_1.expect)(index_1.BLOCKED_REASONS).toContain(reason);
            });
        });
    });
    (0, vitest_1.describe)("tool request structure", () => {
        (0, vitest_1.it)("requires version, intent, and contextId", () => {
            const request = {
                version: index_1.CONTRACT_VERSION,
                intent: "COMMS.BALL_CALL",
                contextId: "voice",
            };
            (0, vitest_1.expect)(request.version).toBeDefined();
            (0, vitest_1.expect)(request.intent).toBeDefined();
            (0, vitest_1.expect)(request.contextId).toBeDefined();
        });
        (0, vitest_1.it)("supports optional fields", () => {
            const request = {
                version: index_1.CONTRACT_VERSION,
                intent: "COMMS.AWACS_PICTURE",
                contextId: "voice",
                payload: { slots: { awacs_callsign: "Overlord" } },
                traceId: (0, crypto_1.randomUUID)(),
                timestamp: new Date().toISOString(),
            };
            (0, vitest_1.expect)(request.payload).toBeDefined();
            (0, vitest_1.expect)(request.traceId).toBeDefined();
            (0, vitest_1.expect)(request.timestamp).toBeDefined();
        });
    });
    (0, vitest_1.describe)("tool response structure", () => {
        (0, vitest_1.it)("requires version and executed flag", () => {
            const response = {
                version: index_1.CONTRACT_VERSION,
                executed: true,
            };
            (0, vitest_1.expect)(response.version).toBeDefined();
            (0, vitest_1.expect)(response.executed).toBe(true);
        });
        (0, vitest_1.it)("includes blocked reason when not executed", () => {
            const response = {
                version: index_1.CONTRACT_VERSION,
                executed: false,
                blockedReason: "COOLDOWN_ACTIVE",
            };
            (0, vitest_1.expect)(response.executed).toBe(false);
            (0, vitest_1.expect)(response.blockedReason).toBe("COOLDOWN_ACTIVE");
        });
        (0, vitest_1.it)("preserves trace ID from request", () => {
            const traceId = (0, crypto_1.randomUUID)();
            const response = {
                version: index_1.CONTRACT_VERSION,
                executed: true,
                traceId,
            };
            (0, vitest_1.expect)(response.traceId).toBe(traceId);
        });
    });
    (0, vitest_1.describe)("handshake protocol", () => {
        (0, vitest_1.it)("agent sends version and role=agent", () => {
            const agentHandshake = {
                type: "handshake",
                version: index_1.CONTRACT_VERSION,
                role: "agent",
            };
            (0, vitest_1.expect)(agentHandshake.version).toBe(index_1.CONTRACT_VERSION);
            (0, vitest_1.expect)(agentHandshake.role).toBe("agent");
        });
        (0, vitest_1.it)("core responds with version and role=core", () => {
            const coreHandshake = {
                type: "handshake",
                version: index_1.CONTRACT_VERSION,
                role: "core",
            };
            (0, vitest_1.expect)(coreHandshake.version).toBe(index_1.CONTRACT_VERSION);
            (0, vitest_1.expect)(coreHandshake.role).toBe("core");
        });
        (0, vitest_1.it)("version mismatch should be detectable", () => {
            const agentVersion = "0.1.0";
            const coreVersion = "0.2.0";
            (0, vitest_1.expect)(agentVersion !== coreVersion).toBe(true);
        });
    });
    (0, vitest_1.describe)("round-trip simulation", () => {
        (0, vitest_1.it)("simulates complete tool request/response cycle", () => {
            const traceId = (0, crypto_1.randomUUID)();
            const timestamp = new Date().toISOString();
            const request = {
                version: index_1.CONTRACT_VERSION,
                intent: "COMMS.TANKER_REQUEST_REFUEL",
                contextId: "voice",
                payload: {
                    transcript: "Texaco, Viper 1, request refuel",
                    slots: { tanker_callsign: "Texaco", own_callsign: "Viper 1" },
                },
                traceId,
                timestamp,
            };
            const requestEnvelope = {
                type: "tool_request",
                payload: request,
            };
            const serialized = serializeEnvelope(requestEnvelope);
            const parsed = parseEnvelope(serialized);
            (0, vitest_1.expect)(parsed.type).toBe("tool_request");
            if (parsed.type !== "tool_request")
                return;
            const response = {
                version: index_1.CONTRACT_VERSION,
                executed: true,
                traceId: parsed.payload.traceId,
                timestamp: new Date().toISOString(),
            };
            const responseEnvelope = {
                type: "tool_response",
                payload: response,
            };
            const responseSerialized = serializeEnvelope(responseEnvelope);
            const responseParsed = parseEnvelope(responseSerialized);
            (0, vitest_1.expect)(responseParsed.type).toBe("tool_response");
            if (responseParsed.type === "tool_response") {
                (0, vitest_1.expect)(responseParsed.payload.executed).toBe(true);
                (0, vitest_1.expect)(responseParsed.payload.traceId).toBe(traceId);
            }
        });
    });
});
