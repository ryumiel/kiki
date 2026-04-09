import { ensureDirs, loadApiKeyFromEnvFile, resolveAppPaths } from "./paths";
import { loadXaiSettingsFromSettingsJson } from "./settings";

const appPaths = resolveAppPaths();
ensureDirs(appPaths);
loadApiKeyFromEnvFile(appPaths);

import type { BlockedReason, Intent } from "./contracts/index";
import { RioCoordinator } from "./coordinator/coordinator";
import { JesterHandler } from "./coordinator/jester-handler";
import { buildStateContextPrompt, CoreStateClient } from "./core/state-client";
import { LiveKitClient } from "./livekit/client";
import { loadLiveKitConfig, loadXaiConfig } from "./livekit/config";
import { XaiRealtimeClient } from "./livekit/xai-realtime";
import { createLogger } from "./logging";
import { getSessionContext, startAudioServer } from "./transport/audio-ws";
import { loadIpcToken } from "./transport/token";
import { startRioServer } from "./transport/ws";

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

    // Rio-internal reasons (from coordinator.ts)
    case "CORE_UNAVAILABLE":
      return "Core is not connected. Please check the connection.";
    case "TIMEOUT":
      return "Command timed out. Please try again.";

    default:
      return `Command blocked: ${reason}`;
  }
}

const port = Number(process.env.RIO_WS_PORT ?? "7210");
const audioPort = Number(process.env.AUDIO_WS_PORT ?? "8080");
const coreUrl = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";
const coreHttpUrl = process.env.CORE_HTTP_URL ?? "http://127.0.0.1:7201";
const coreAudioWsUrl = process.env.CORE_AUDIO_WS_URL ?? null;

const ipcToken = loadIpcToken();

const coordinator = new RioCoordinator(coreUrl, {
  token: ipcToken,
  audioUrl: coreAudioWsUrl,
});

coordinator.onFatalLatch((reason) => {
  // The Rio↔Core control socket has permanently failed. Rio's voice-output
  // path (xAI audio → `coordinator.sendAudioResponseBinary` → audio WS →
  // desktop) ALSO goes through Core, so we cannot reliably deliver a verbal
  // cue to the pilot from this handler. What we CAN do is: (1) log loudly
  // so operators monitoring logs see it, (2) attempt a transcript — a
  // no-op if the control socket is already closed, but the right signal
  // of intent, and (3) reset Rio's internal voice state so that when the
  // operator restarts the system the coordinator is not wedged mid-PTT.
  log.error(
    { reason },
    "Rio↔Core control socket permanently failed — operator action required (restart Rio/Core)",
  );
  coordinator.sendTranscript(
    "Core IPC permanently failed. Please restart Rio and Core.",
    "kiki",
    true,
  );
  if (pttActive) {
    pttActive = false;
    fallbackInProgress = false;
    audioSentSinceCommit = false;
  }
  setRioState("idle");
});

const jesterHandler = new JesterHandler(coordinator);

const stateClient = new CoreStateClient(coreHttpUrl, { token: ipcToken });
stateClient.onConnectionChanged((connected) => {
  if (!connected) {
    const status = stateClient.getStatus();
    if (status.fatal) {
      log.error(
        { reason: status.error },
        "Core SSE connection permanently failed — reconnect loop abandoned",
      );
      return;
    }
  }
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

  // Audio batching — accumulate PCM16 until we have >= one resampler chunk
  // (480 samples * 2 bytes = 960 bytes at 24 kHz), reducing WS frame count
  // and aligning with the Core resampler's input chunk size.
  //
  // Uses an array-of-buffers accumulator to avoid O(n²) Buffer.concat on
  // every callback.  Only concatenates when we have enough data to emit a
  // chunk, amortising the copy cost.
  const BATCH_THRESHOLD = 960;
  let batchParts: Buffer[] = [];
  let batchLen = 0;

  function drainBatchChunks(isFinal: boolean): void {
    if (batchLen < BATCH_THRESHOLD && !isFinal) return;

    // Single concat of accumulated parts
    let buf =
      batchLen > 0 ? Buffer.concat(batchParts, batchLen) : Buffer.alloc(0);
    batchParts = [];
    batchLen = 0;

    // Emit aligned chunks
    while (buf.length >= BATCH_THRESHOLD) {
      coordinator.sendAudioResponseBinary(
        buf.subarray(0, BATCH_THRESHOLD),
        24000,
        false,
      );
      buf = buf.subarray(BATCH_THRESHOLD);
    }

    if (isFinal) {
      // Flush remaining sub-chunk bytes (or empty final frame)
      if (buf.length > 0) {
        coordinator.sendAudioResponseBinary(buf, 24000, true);
      } else {
        coordinator.sendAudioResponseBinary(Buffer.alloc(0), 24000, true);
      }
    } else if (buf.length > 0) {
      // Carry over partial chunk for next callback.
      // Copy via Buffer.from() to release the large backing store
      // from the concat/subarray chain.
      batchParts.push(Buffer.from(buf));
      batchLen = buf.length;
    }
  }

  client.onAudio((audioBase64) => {
    setRioState("responding");
    const decoded = Buffer.from(audioBase64, "base64");
    batchParts.push(decoded);
    batchLen += decoded.length;
    drainBatchChunks(false);
  });

  client.onAudioDone(() => {
    drainBatchChunks(true);
  });

  client.onResponseText((text, isFinal) => {
    setRioState("responding");
    coordinator.sendTranscript(text || "", "kiki", isFinal);
  });

  client.onResponseDone(() => {
    const session = getSessionContext();
    const delta = session.pttStartMs ? Date.now() - session.pttStartMs : null;
    log.info({ deltaMs: delta }, "Response complete");
    // Defence-in-depth: clear batch buffer in case onAudioDone was missed
    // (e.g. connection drop mid-stream).
    batchParts = [];
    batchLen = 0;
    setRioState("idle");
  });

  client.onConnectionChanged((connected) => {
    if (!connected) {
      const status = client.getStatus();
      if (status.fatal) {
        log.error(
          { reason: status.error },
          "xAI Realtime connection permanently failed",
        );
        coordinator.sendTranscript(
          "Voice AI connection failed. Check API key and restart Rio.",
          "kiki",
          true,
        );
      } else {
        log.warn("xAI Realtime connection lost, reconnecting...");
        coordinator.sendTranscript(
          "Voice connection lost, reconnecting.",
          "kiki",
          true,
        );
      }
      if (pttActive) {
        pttActive = false;
        fallbackInProgress = false;
        audioSentSinceCommit = false;
      }
      setRioState("idle");
    } else {
      log.info("xAI Realtime connection restored");
      coordinator.sendTranscript("Voice connection restored.", "kiki", true);
    }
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
      setRioState("idle");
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

startRioServer({ port, token: ipcToken });

let pttActive = false;
let audioSentSinceCommit = false;
let fallbackInProgress = false; // true when a fallback session owns pttActive
let rioState: "idle" | "listening" | "processing" | "responding" = "idle";
let audioChunkCount = 0;
let audioTotalBytes = 0;

function setRioState(newState: typeof rioState): void {
  if (rioState !== newState) {
    rioState = newState;
    coordinator.sendRioStatus(newState);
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
        setRioState("idle");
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
      setRioState("listening");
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
        setRioState("idle");
        return;
      }

      xaiClient.commitAndRespond();
      audioSentSinceCommit = false;
      setRioState("processing");
    }
  },
});
