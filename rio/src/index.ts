import { ensureDirs, loadApiKeyFromEnvFile, resolveAppPaths } from "./paths";
import { loadXaiSettingsFromSettingsJson } from "./settings";

const appPaths = resolveAppPaths();
ensureDirs(appPaths);
loadApiKeyFromEnvFile(appPaths);

import { AgentCoordinator } from "./agent/coordinator";
import { JesterHandler } from "./agent/jester-handler";
import type { BlockedReason, Intent } from "./contracts/index";
import { buildStateContextPrompt, CoreStateClient } from "./core/state-client";
import { LiveKitClient } from "./livekit/client";
import { loadLiveKitConfig, loadXaiConfig } from "./livekit/config";
import { XaiRealtimeClient } from "./livekit/xai-realtime";
import { createLogger } from "./logging";
import { getSessionContext, startAudioServer } from "./transport/audio-ws";
import { loadIpcToken } from "./transport/token";
import { startAgentServer } from "./transport/ws";

const log = createLogger("rio:index");

/**
 * Maps blocked reasons to specific TTS messages for voice feedback.
 * Handles both new Phase 3 reasons and legacy reasons for backward compatibility.
 */
function getBlockedReasonMessage(
  reason:
    | BlockedReason
    | "CORE_UNAVAILABLE"
    | "TIMEOUT"
    | "INTENT_NOT_ALLOWLISTED"
    | "RADIO_NOT_SELECTED"
    | "FREQ_MISMATCH"
    | null
    | undefined,
): string {
  if (!reason) {
    return "Command blocked for unknown reason.";
  }

  switch (reason) {
    // New Phase 3 reasons (specific, helpful messages)
    case "INTENT_UNKNOWN":
      return "I don't recognize that command.";
    case "RADIO_NOT_ACTIVE":
      return "No radio is active. Press your PTT button.";
    case "RADIO_NOT_TUNED":
      return "No radio is tuned to that recipient's frequency.";
    case "FREQ_NO_RECIPIENT":
      return "No one is listening on this frequency.";
    case "RECIPIENT_MISMATCH":
      return "That command doesn't match the recipient on this frequency.";
    case "WRONG_INPUT":
      return "Wrong input source. Use radio for comms, intercom for Jester.";
    case "GROUND_ONLY":
      return "Ground crew commands only work when on the ground.";

    // Existing reasons (kept unchanged)
    case "COOLDOWN_ACTIVE":
      return "Command is on cooldown. Please wait.";
    case "KILL_SWITCH_ENABLED":
      return "Kill switch is enabled. Commands are blocked.";
    case "NOT_IMPLEMENTED":
      return "This command is not yet implemented.";
    case "RECIPIENT_NOT_AVAILABLE":
      return "That recipient is not available.";

    // Legacy reasons (backward compatibility during Phase 4 rollout)
    case "INTENT_NOT_ALLOWLISTED":
      return "I don't recognize that command.";
    case "RADIO_NOT_SELECTED":
      return "No radio is active. Press your PTT button.";
    case "FREQ_MISMATCH":
      return "No radio is tuned to that recipient's frequency.";

    // Agent-internal reasons (from coordinator.ts)
    case "CORE_UNAVAILABLE":
      return "Core is not connected. Please check the connection.";
    case "TIMEOUT":
      return "Command timed out. Please try again.";

    default:
      return `Command blocked: ${reason}`;
  }
}

const port = Number(process.env.AGENT_WS_PORT ?? "7210");
const audioPort = Number(process.env.AUDIO_WS_PORT ?? "8080");
const coreUrl = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const coreHttpUrl = process.env.CORE_HTTP_URL ?? "http://127.0.0.1:7201";

const ipcToken = loadIpcToken();

const coordinator = new AgentCoordinator(coreUrl, { token: ipcToken });
const jesterHandler = new JesterHandler(coordinator);

const stateClient = new CoreStateClient(coreHttpUrl, { token: ipcToken });
stateClient.onConnectionChanged((connected) => {
  log.info({ connected }, `SSE ${connected ? "connected" : "disconnected"}`);
});
stateClient.onEventReceived((event) => {
  log.info({ kind: event.payload.kind }, "Event received");
});
stateClient.connect();

const xaiOverrides = loadXaiSettingsFromSettingsJson(appPaths);
const xaiConfig = loadXaiConfig(xaiOverrides);
let xaiClient: XaiRealtimeClient | null = null;
if (xaiConfig) {
  const client = new XaiRealtimeClient(xaiConfig);
  xaiClient = client;

  client.onTranscript((text, isFinal) => {
    if (isFinal) {
      const session = getSessionContext();
      const delta = session.pttStartMs ? Date.now() - session.pttStartMs : null;
      log.info({ text, deltaMs: delta }, "Transcript final");
    }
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
    coordinator.sendTranscript(text || "", "kiki", isFinal);
  });

  client.onResponseDone(() => {
    const session = getSessionContext();
    const delta = session.pttStartMs ? Date.now() - session.pttStartMs : null;
    log.info({ deltaMs: delta }, "Response complete");
    setAgentState("idle");
  });

  client.onFunctionCall(async (name, args, _callId) => {
    log.info({ name, args }, "Function call");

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
            message: getBlockedReasonMessage(response.blockedReason),
            reason: response.blockedReason,
          });
        }
      }

      case "run_checklist": {
        const checklistId = args.checklist_id as string;
        const action = args.action as string;
        const intent = `CHK.${checklistId.toUpperCase()}` as Intent;
        const response = await coordinator.sendToolRequest(intent, { action });

        if (response.executed) {
          return JSON.stringify({
            success: true,
            message: `Checklist ${checklistId} ${action}`,
          });
        } else {
          return JSON.stringify({
            success: false,
            message: getBlockedReasonMessage(response.blockedReason),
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
            message: getBlockedReasonMessage(response.blockedReason),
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
      log.info("Connected to core, starting xAI Realtime...");
      return client.connect();
    })
    .then(() => {
      log.info({ status: client.getStatus() }, "xAI Realtime connected");
      setAgentState("idle");
    })
    .catch((error) => {
      log.warn({ err: error }, "Connection failed");
      log.info("Starting xAI without core connection...");
      client.connect().catch((e) => {
        log.error({ err: e }, "xAI connection also failed");
      });
    });
} else {
  log.info("XAI_API_KEY not set; skipping xAI Realtime connection.");
  coordinator.connectToCore().catch((error) => {
    log.warn({ err: error }, "Core connection failed");
  });
}

const liveKitConfig = loadLiveKitConfig();
if (liveKitConfig) {
  const client = new LiveKitClient(liveKitConfig);
  client
    .connect()
    .then(() => {
      const status = client.getStatus();
      log.info({ status }, "LiveKit status");
    })
    .catch((error) => {
      log.warn({ err: error }, "LiveKit connection failed");
    });
} else {
  log.info("LiveKit config not set; skipping connection.");
}

startAgentServer({ port, token: ipcToken });

let pttActive = false;
let audioSentSinceCommit = false;
let fallbackInProgress = false; // true when a fallback session owns pttActive
let agentState: "idle" | "listening" | "processing" | "responding" = "idle";
let audioChunkCount = 0;
let audioTotalBytes = 0;

function setAgentState(newState: typeof agentState): void {
  if (agentState !== newState) {
    agentState = newState;
    coordinator.sendAgentStatus(newState);
  }
}

startAudioServer({
  port: audioPort,
  token: ipcToken,
  onAudio: (audioBuffer, channel, isLast) => {
    const session = getSessionContext();
    const sid = session.sessionId ?? "?";
    const delta = session.pttStartMs ? Date.now() - session.pttStartMs : null;
    log.debug(
      {
        sid,
        bufBytes: audioBuffer.length,
        isLast,
        pttActive,
        audioSent: audioSentSinceCommit,
        deltaMs: delta,
      },
      "onAudio",
    );

    // Accept: is_fallback (Vosk recovery) or SystemAgent (always cloud)
    // Reject: Radio, ICS (Vosk-first — only reach cloud via fallback)
    if (
      !xaiClient ||
      (!channel?.is_fallback && channel?.recipient_type !== "SystemAgent")
    ) {
      log.info(
        {
          sid,
          hasClient: !!xaiClient,
          recipientType: channel?.recipient_type,
          fallback: channel?.is_fallback,
        },
        "Audio rejected",
      );
      return;
    }

    // Guard: reject fallback if a REAL PTT session owns pttActive
    if (channel?.is_fallback === true && pttActive && !fallbackInProgress) {
      log.warn({ sid }, "Fallback rejected: PTT session active");
      return;
    }

    // Guard: reject fallback start if xAI is mid-response (prevents pendingCommit corruption)
    if (
      channel?.is_fallback === true &&
      !pttActive &&
      xaiClient.getIsResponding()
    ) {
      log.warn({ sid }, "Fallback rejected: xAI mid-response");
      return;
    }

    if (xaiClient.getStatus().state !== "connected") {
      if (isLast) {
        pttActive = false;
        fallbackInProgress = false;
        audioSentSinceCommit = false;
        setAgentState("idle");
      }
      log.warn(
        { sid, state: xaiClient.getStatus().state },
        "xAI not connected, dropping audio",
      );
      return;
    }

    if (channel?.is_fallback === true) {
      log.info(
        { sid, recipient: channel.recipient },
        "Fallback audio from Vosk miss",
      );
    }

    const base64Audio = audioBuffer.toString("base64");

    if (!pttActive && !isLast) {
      const dcsContext =
        buildStateContextPrompt(stateClient.getState()) || undefined;
      xaiClient.updateChannelContext(channel, dcsContext);
      log.info(
        { sid, recipientType: channel?.recipient_type },
        "Channel context updated",
      );
      // NOTE: Do NOT call input_audio_buffer.clear here.
      // xAI Grok's server rejects this event (despite their docs listing it),
      // which kills the WebSocket connection and drops all audio.
      // The buffer is already clean: fresh connections start empty,
      // and prior PTT cycles flush via commit.
      audioChunkCount = 0;
      audioTotalBytes = 0;
      pttActive = true;
      if (channel?.is_fallback === true) fallbackInProgress = true;
      // NEW: milestone log
      const firstDelta = session.pttStartMs
        ? Date.now() - session.pttStartMs
        : null;
      log.info({ sid, deltaMs: firstDelta }, "First audio");
      setAgentState("listening");
    }

    if (base64Audio) {
      xaiClient.sendAudio(base64Audio);
      audioSentSinceCommit = true;
      audioChunkCount++;
      audioTotalBytes += audioBuffer.length;
    }

    if (isLast) {
      log.info(
        {
          sid,
          chunks: audioChunkCount,
          totalBytes: audioTotalBytes,
          audioSent: audioSentSinceCommit,
          deltaMs: delta,
        },
        "PTT end",
      );
      pttActive = false;
      fallbackInProgress = false;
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
