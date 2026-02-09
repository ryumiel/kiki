"use strict";
var __createBinding = (this && this.__createBinding) || (Object.create ? (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    var desc = Object.getOwnPropertyDescriptor(m, k);
    if (!desc || ("get" in desc ? !m.__esModule : desc.writable || desc.configurable)) {
      desc = { enumerable: true, get: function() { return m[k]; } };
    }
    Object.defineProperty(o, k2, desc);
}) : (function(o, m, k, k2) {
    if (k2 === undefined) k2 = k;
    o[k2] = m[k];
}));
var __setModuleDefault = (this && this.__setModuleDefault) || (Object.create ? (function(o, v) {
    Object.defineProperty(o, "default", { enumerable: true, value: v });
}) : function(o, v) {
    o["default"] = v;
});
var __importStar = (this && this.__importStar) || (function () {
    var ownKeys = function(o) {
        ownKeys = Object.getOwnPropertyNames || function (o) {
            var ar = [];
            for (var k in o) if (Object.prototype.hasOwnProperty.call(o, k)) ar[ar.length] = k;
            return ar;
        };
        return ownKeys(o);
    };
    return function (mod) {
        if (mod && mod.__esModule) return mod;
        var result = {};
        if (mod != null) for (var k = ownKeys(mod), i = 0; i < k.length; i++) if (k[i] !== "default") __createBinding(result, mod, k[i]);
        __setModuleDefault(result, mod);
        return result;
    };
})();
Object.defineProperty(exports, "__esModule", { value: true });
const jester_handler_1 = require("./jester-handler");
const jester = __importStar(require("./jester"));
vi.mock("./jester", async () => {
    const actual = await vi.importActual("./jester");
    return {
        ...actual,
        loadJesterIntents: vi.fn(),
    };
});
const mockCoordinator = {
    sendToolRequest: vi.fn(),
};
describe("JesterHandler", () => {
    let handler;
    const mockIntents = {
        version: "1.0.0",
        intents: [
            {
                id: "JESTER.TEST_INTENT",
                voice_feedback: "Acknowledged, test intent",
                sequence: [1, 2, 3],
                triggers: ["test intent"],
                category: "radar",
                type: "direct",
                verified: true,
                description: "Test intent"
            }
        ]
    };
    beforeEach(() => {
        vi.mocked(jester.loadJesterIntents).mockReturnValue(mockIntents);
        handler = new jester_handler_1.JesterHandler(mockCoordinator);
        vi.clearAllMocks();
    });
    it("executes valid intent and returns voice feedback", async () => {
        vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
            executed: true,
        });
        const result = await handler.execute("JESTER.TEST_INTENT");
        expect(result.success).toBe(true);
        expect(result.voiceFeedback).toBe("Acknowledged, test intent");
        expect(result.message).toBe("Jester command executed successfully");
    });
    it("returns error for unknown intent", async () => {
        const result = await handler.execute("UNKNOWN_INTENT");
        expect(result.success).toBe(false);
        expect(result.message).toContain("not found");
        expect(result.intentId).toBe("UNKNOWN_INTENT");
    });
    it("handles blocked response from coordinator", async () => {
        vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
            executed: false,
            blockedReason: "CORE_UNAVAILABLE",
        });
        const result = await handler.execute("JESTER.TEST_INTENT");
        expect(result.success).toBe(false);
        expect(result.message).toContain("CORE_UNAVAILABLE");
    });
    it("sends correct intent to coordinator", async () => {
        vi.mocked(mockCoordinator.sendToolRequest).mockResolvedValue({
            executed: true,
        });
        await handler.execute("JESTER.TEST_INTENT");
        expect(mockCoordinator.sendToolRequest).toHaveBeenCalledWith("JESTER.TEST_INTENT", { sequence: [1, 2, 3] });
    });
    it("loads all intents from schema", () => {
        const newHandler = new jester_handler_1.JesterHandler(mockCoordinator);
        expect(jester.loadJesterIntents).toHaveBeenCalled();
        expect(newHandler).toBeDefined();
    });
});
