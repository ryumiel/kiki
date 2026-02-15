import { resolveAppPaths, ensureDirs, loadEnvFile } from "./paths";

const appPaths = resolveAppPaths();
ensureDirs(appPaths);
loadEnvFile(appPaths);

import { AgentCoordinator } from "./agent/coordinator";
import { JesterHandler } from "./agent/jester-handler";
import { Intent } from "./contracts/index";
import { CoreStateClient, buildStateContextPrompt } from "./core/state-client";
import { LiveKitClient } from "./livekit/client";
import { loadLiveKitConfig, loadXaiConfig } from "./livekit/config";
import { XaiRealtimeClient } from "./livekit/xai-realtime";
import { startAgentServer } from "./transport/ws";
import { startAudioServer } from "./transport/audio-ws";

const port = Number(process.env.AGENT_WS_PORT ?? "7210");
const audioPort = Number(process.env.AUDIO_WS_PORT ?? "8080");
const coreUrl = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const coreHttpUrl = process.env.CORE_HTTP_URL ?? "http://127.0.0.1:7201";

const coordinator = new AgentCoordinator(coreUrl);
const jesterHandler = new JesterHandler(coordinator);

const stateClient = new CoreStateClient(coreHttpUrl);
stateClient.onConnectionChanged((connected) => {
  console.log(`[CoreStateClient] SSE ${connected ? "connected" : "disconnected"}`);
});
stateClient.onEventReceived((event) => {
  console.log(`[CoreStateClient] Event: ${event.payload.eventType}`);
});
stateClient.connect();

const xaiConfig = loadXaiConfig();
let xaiClient: XaiRealtimeClient | null = null;
if (xaiConfig) {
  const client = new XaiRealtimeClient(xaiConfig);
  xaiClient = client;

  client.onTranscript((text, isFinal) => {
    console.log(`[Transcript${isFinal ? " FINAL" : ""}] ${text}`);
    coordinator.sendTranscript(text, "pilot", isFinal);
  });

  client.onAudio((audioBase64) => {
    setAgentState("responding");
    coordinator.sendAudioResponse(audioBase64, 24000, false);
  });

  client.onAudioDone(() => {
    coordinator.sendAudioResponse("", 24000, true);
  });

  client.onResponseText((text, isFinal) => {
    setAgentState("responding");
    coordinator.sendTranscript(text || "", "jarvis", isFinal);
  });

  client.onResponseDone(() => {
    setAgentState("idle");
  });

  client.onFunctionCall(async (name, args, _callId) => {
    console.log(`[Function Call] ${name}`, args);

    switch (name) {
      case "execute_comm": {
        const intent = args.intent as Intent;
        const response = await coordinator.sendToolRequest(intent, {
          recipient: args.recipient,
          callsign: args.callsign,
          position: args.position,
          fuel_state: args.fuel_state,
        });

        if (response.executed) {
          return JSON.stringify({
            success: true,
            message: `Communication sent: ${intent}`,
          });
        } else {
          return JSON.stringify({
            success: false,
            message: `Blocked: ${response.blockedReason}`,
            reason: response.blockedReason,
          });
        }
      }

      case "run_checklist": {
        const checklistId = args.checklist_id as string;
        const action = args.action as string;
        const intent = `CHECKLIST.${checklistId.toUpperCase()}` as Intent;
        const response = await coordinator.sendToolRequest(intent, { action });

        if (response.executed) {
          return JSON.stringify({
            success: true,
            message: `Checklist ${checklistId} ${action}`,
          });
        } else {
          return JSON.stringify({
            success: false,
            message: `Checklist blocked: ${response.blockedReason}`,
          });
        }
      }

      case "system_action": {
        const action = args.action as string;
        const intentMap: Record<string, Intent> = {
          reset_seat: "SYS.RESET_SEAT_POSITION",
          toggle_overlay: "SYS.TOGGLE_PERF_OVERLAY",
        };
        const intent = intentMap[action];
        if (!intent) {
          return JSON.stringify({ success: false, message: "Unknown action" });
        }

        const response = await coordinator.sendToolRequest(intent, {});
        if (response.executed) {
          return JSON.stringify({
            success: true,
            message: `System action completed: ${action}`,
          });
        } else {
          return JSON.stringify({
            success: false,
            message: `System action blocked: ${response.blockedReason}`,
          });
        }
      }

      case "execute_jester": {
        const intentId = args.intent_id as string;
        const result = await jesterHandler.execute(intentId);

        if (result.success && result.voiceFeedback) {
          return JSON.stringify({
            success: true,
            message: result.voiceFeedback,
            intentId: result.intentId,
          });
        } else {
          return JSON.stringify({
            success: result.success,
            message: result.message,
            intentId: result.intentId,
          });
        }
      }

      default:
        return JSON.stringify({ success: false, message: "Unknown function" });
    }
  });

  coordinator
    .connectToCore()
    .then(() => {
      console.log("Connected to core, starting xAI Realtime...");
      return client.connect();
    })
    .then(() => {
      console.log("xAI Realtime connected, status:", client.getStatus());
      setAgentState("idle");
    })
    .catch((error) => {
      console.warn("Connection failed:", error.message);
      console.log("Starting xAI without core connection...");
      client.connect().catch((e) => {
        console.error("xAI connection also failed:", e.message);
      });
    });
} else {
  console.log("XAI_API_KEY not set; skipping xAI Realtime connection.");
  coordinator.connectToCore().catch((error) => {
    console.warn("Core connection failed:", error.message);
  });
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

let pttActive = false;
let audioSentSinceCommit = false;
let agentState: "idle" | "listening" | "processing" | "responding" = "idle";

function setAgentState(newState: typeof agentState): void {
  if (agentState !== newState) {
    agentState = newState;
    coordinator.sendAgentStatus(newState);
  }
}

startAudioServer({
  port: audioPort,
  onAudio: (audioBuffer, channel, isLast) => {
    if (!xaiClient || (channel?.recipient_type !== "JarvisDirect" && channel?.recipient_type !== "Ics")) return;

    if (xaiClient.getStatus().state !== "connected") {
      if (!isLast) {
        console.warn("[Audio] xAI not connected yet, dropping audio");
      }
      return;
    }

    const base64Audio = audioBuffer.toString("base64");

    if (!pttActive && !isLast) {
      const dcsContext = buildStateContextPrompt(stateClient.getState()) || undefined;
      xaiClient.updateChannelContext(channel, dcsContext);
      console.log("[xAI] Channel context updated:", channel?.recipient_type);
      pttActive = true;
      setAgentState("listening");
    }
    
    if (base64Audio) {
      xaiClient.sendAudio(base64Audio);
      audioSentSinceCommit = true;
    }

    if (isLast) {
      pttActive = false;
      if (!audioSentSinceCommit) {
        setAgentState("idle");
        return;
      }

      xaiClient.commitAndRespond();
      audioSentSinceCommit = false;
      setAgentState("processing");
    }
  },
});
