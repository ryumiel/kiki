import * as dotenv from "dotenv";
dotenv.config({ path: "../.env" });

import { LiveKitClient } from "./livekit/client";
import { loadLiveKitConfig, loadXaiConfig } from "./livekit/config";
import { XaiRealtimeClient } from "./livekit/xai-realtime";
import { startAgentServer } from "./transport/ws";

const port = Number(process.env.AGENT_WS_PORT ?? "7210");

const xaiConfig = loadXaiConfig();
if (xaiConfig) {
  const xaiClient = new XaiRealtimeClient(xaiConfig);

  xaiClient.onTranscript((text, isFinal) => {
    console.log(`[Transcript${isFinal ? " FINAL" : ""}] ${text}`);
  });

  xaiClient.onFunctionCall(async (name, args, _callId) => {
    console.log(`[Function Call] ${name}`, args);

    switch (name) {
      case "execute_comm":
        return JSON.stringify({
          success: true,
          message: `Comm intent ${args.intent} acknowledged`,
        });
      case "run_checklist":
        return JSON.stringify({
          success: true,
          message: `Checklist ${args.checklist_id} ${args.action}`,
        });
      case "system_action":
        return JSON.stringify({
          success: true,
          message: `System action ${args.action} executed`,
        });
      default:
        return JSON.stringify({ success: false, message: "Unknown function" });
    }
  });

  xaiClient
    .connect()
    .then(() => {
      console.log("xAI Realtime connected, status:", xaiClient.getStatus());
    })
    .catch((error) => {
      console.warn("xAI Realtime connection failed:", error.message);
    });
} else {
  console.log("XAI_API_KEY not set; skipping xAI Realtime connection.");
}

const liveKitConfig = loadLiveKitConfig();
if (liveKitConfig) {
  const client = new LiveKitClient(liveKitConfig);
  client
    .connect()
    .then(() => {
      const status = client.getStatus();
      console.log("LiveKit status", status);
    })
    .catch((error) => {
      console.warn("LiveKit connection failed", error);
    });
} else {
  console.log("LiveKit config not set; skipping connection.");
}

startAgentServer({ port });
