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
const vitest_1 = require("vitest");
const mockState = {
    connectionHandler: null,
    serverOptions: null,
};
vitest_1.vi.mock("ws", () => {
    function MockWebSocketServer(options) {
        mockState.serverOptions = options;
        this.on = (event, handler) => {
            if (event === "connection") {
                mockState.connectionHandler = handler;
            }
        };
    }
    return { WebSocketServer: MockWebSocketServer };
});
(0, vitest_1.describe)("audio-ws", () => {
    (0, vitest_1.beforeEach)(() => {
        mockState.connectionHandler = null;
        mockState.serverOptions = null;
        vitest_1.vi.resetModules();
    });
    (0, vitest_1.it)("starts server on provided port", async () => {
        const { startAudioServer } = await Promise.resolve().then(() => __importStar(require("./audio-ws")));
        startAudioServer({ port: 8080 });
        (0, vitest_1.expect)(mockState.serverOptions).toEqual({ port: 8080 });
        (0, vitest_1.expect)(mockState.connectionHandler).toBeTypeOf("function");
    });
    (0, vitest_1.it)("logs receipt for audio chunks", async () => {
        const logSpy = vitest_1.vi.spyOn(console, "log").mockImplementation(() => undefined);
        const { startAudioServer } = await Promise.resolve().then(() => __importStar(require("./audio-ws")));
        startAudioServer({ port: 8080 });
        const messageHandlers = {};
        const socket = {
            on: (event, handler) => {
                messageHandlers[event] = handler;
            },
        };
        mockState.connectionHandler?.(socket);
        const payload = {
            audio_chunk: [1, 2, 3],
            context: null,
            timestamp_ms: 123,
        };
        messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));
        (0, vitest_1.expect)(logSpy).toHaveBeenCalledWith("[Audio] Received 3 samples");
        logSpy.mockRestore();
    });
    (0, vitest_1.it)("accepts audio message with is_last: true", async () => {
        const onAudioMock = vitest_1.vi.fn();
        const { startAudioServer } = await Promise.resolve().then(() => __importStar(require("./audio-ws")));
        startAudioServer({ port: 8080, onAudio: onAudioMock });
        const messageHandlers = {};
        const socket = {
            on: (event, handler) => {
                messageHandlers[event] = handler;
            },
        };
        mockState.connectionHandler?.(socket);
        const payload = {
            audio_chunk: [4, 5, 6],
            context: null,
            ptt_channel: null,
            timestamp_ms: 456,
            is_last: true,
        };
        messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));
        (0, vitest_1.expect)(onAudioMock).toHaveBeenCalledWith([4, 5, 6], null, true);
    });
    (0, vitest_1.it)("accepts audio message without is_last field (backward compat)", async () => {
        const onAudioMock = vitest_1.vi.fn();
        const { startAudioServer } = await Promise.resolve().then(() => __importStar(require("./audio-ws")));
        startAudioServer({ port: 8080, onAudio: onAudioMock });
        const messageHandlers = {};
        const socket = {
            on: (event, handler) => {
                messageHandlers[event] = handler;
            },
        };
        mockState.connectionHandler?.(socket);
        const payload = {
            audio_chunk: [7, 8, 9],
            context: null,
            ptt_channel: null,
            timestamp_ms: 789,
        };
        messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));
        (0, vitest_1.expect)(onAudioMock).toHaveBeenCalledWith([7, 8, 9], null, false);
    });
    (0, vitest_1.it)("rejects audio message with invalid is_last type", async () => {
        const onAudioMock = vitest_1.vi.fn();
        const { startAudioServer } = await Promise.resolve().then(() => __importStar(require("./audio-ws")));
        startAudioServer({ port: 8080, onAudio: onAudioMock });
        const messageHandlers = {};
        const socket = {
            on: (event, handler) => {
                messageHandlers[event] = handler;
            },
        };
        mockState.connectionHandler?.(socket);
        const payload = {
            audio_chunk: [10, 11, 12],
            context: null,
            ptt_channel: null,
            timestamp_ms: 999,
            is_last: "true",
        };
        messageHandlers.message?.(Buffer.from(JSON.stringify(payload)));
        (0, vitest_1.expect)(onAudioMock).not.toHaveBeenCalled();
    });
});
