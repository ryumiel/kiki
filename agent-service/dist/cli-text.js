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
/**
 * CLI text-test for voice pipeline testing.
 *
 * Usage:
 *   echo "Hello Jarvis" | npm run text-test
 *   npm run text-test            # interactive stdin
 */
const dotenv = __importStar(require("dotenv"));
dotenv.config({ path: "../.env" });
const readline = __importStar(require("readline"));
const coordinator_1 = require("./agent/coordinator");
const config_1 = require("./livekit/config");
const xai_realtime_1 = require("./livekit/xai-realtime");
const xaiConfig = (0, config_1.loadXaiConfig)();
if (!xaiConfig) {
    console.error("ERROR: XAI_API_KEY is not set. Set it in .env or as an environment variable.");
    process.exit(1);
}
const client = new xai_realtime_1.XaiRealtimeClient(xaiConfig);
const coreUrl = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const coordinator = new coordinator_1.AgentCoordinator(coreUrl);
let coreConnected = false;
coordinator
    .connectToCore()
    .then(() => {
    coreConnected = true;
    console.error("[cli-text] Connected to Core at", coreUrl);
})
    .catch(() => {
    console.error("[cli-text] Core not available — function calls will return errors");
});
client.onTranscript((text, isFinal) => {
    if (isFinal) {
        console.log(`[Pilot] ${text}`);
    }
});
client.onResponseText((text, isFinal) => {
    if (isFinal) {
        console.log(`[Jarvis] ${text}`);
    }
});
client.onFunctionCall(async (name, args, _callId) => {
    console.log(`[Function Call] ${name}`, JSON.stringify(args));
    if (!coreConnected) {
        return JSON.stringify({
            success: false,
            message: "Core not available",
        });
    }
    try {
        const response = await coordinator.sendToolRequest(args.intent, args);
        return JSON.stringify({
            success: response.executed,
            message: response.executed
                ? `Executed: ${name}`
                : `Blocked: ${response.blockedReason}`,
        });
    }
    catch (err) {
        return JSON.stringify({
            success: false,
            message: `Error dispatching to Core: ${err.message}`,
        });
    }
});
client.onAudio(() => { });
client.onAudioDone(() => { });
async function main() {
    console.error("[cli-text] Connecting to xAI Realtime...");
    await client.connect();
    console.error("[cli-text] Connected. Type or pipe text (one line = one message).");
    const rl = readline.createInterface({
        input: process.stdin,
        terminal: false,
    });
    rl.on("line", (line) => {
        const trimmed = line.trim();
        if (trimmed.length === 0)
            return;
        client.sendText(trimmed);
    });
    rl.on("close", async () => {
        console.error("[cli-text] stdin closed, waiting for pending responses...");
        await new Promise((resolve) => setTimeout(resolve, 5000));
        await client.disconnect();
        process.exit(0);
    });
}
process.on("SIGINT", async () => {
    console.error("\n[cli-text] Interrupted — disconnecting...");
    await client.disconnect();
    process.exit(0);
});
main().catch((err) => {
    console.error("[cli-text] Fatal error:", err.message);
    process.exit(1);
});
