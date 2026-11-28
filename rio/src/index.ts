import { CONTRACT_VERSION } from "./contracts/index";
import { configuredProvider } from "./conversation/config";
import { qualifyMissionResult } from "./conversation/mission-query";
import { PcmOutput, pcmPrebufferMs } from "./conversation/pcm-output";
import { ConversationSession } from "./conversation/session";
import { RioCoordinator } from "./coordinator/coordinator";
import { ContextQueryClient } from "./core/context-query";
import { RadioContext } from "./core/radio-context";
import { buildStateContextPrompt, CoreStateClient } from "./core/state-client";
import { createLogger } from "./logging";
import { managedStatus } from "./managed-output";
import { resolveAppPaths } from "./paths";
import { startAudioServer } from "./transport/audio-ws";
import {
  type ManagedVoiceState,
  managedVoiceStatus,
} from "./transport/managed-voice-status";
import { nativeEndpointPath } from "./transport/native-endpoint";
import { NativeGateway } from "./transport/native-gateway";
import { selectServiceComposition } from "./transport/native-source";
import { selectClientEndpoint } from "./transport/remote-endpoint";
import { loadIpcToken } from "./transport/token";

const log = createLogger("rio:index");
const composition = selectServiceComposition();
const voiceRoute = composition.voiceRoute;
log.info(composition, "Rio voice route selected");
const reportVoiceStatus =
  composition.mode === "dcs" && voiceRoute === "kiki_integration"
    ? managedVoiceStatus(
        process.env.KIKI_RIO_VOICE_LAUNCH,
        composition.provider,
        managedStatus,
      )
    : null;
reportVoiceStatus?.("starting");
const clientEndpoint = selectClientEndpoint(voiceRoute);
const nativePaths = voiceRoute === "kiki_frontend" ? resolveAppPaths() : null;
if (nativePaths && clientEndpoint.transport === "unix")
  nativeEndpointPath(nativePaths.root);
const ipcToken = composition.mode === "dcs" ? loadIpcToken() : null;
const coordinator =
  composition.mode === "dcs"
    ? new RioCoordinator(process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200", {
        audioUrl: process.env.CORE_AUDIO_WS_URL ?? null,
        controlOnly: voiceRoute === "kiki_frontend",
      })
    : null;
const stateClient =
  composition.mode === "dcs"
    ? new CoreStateClient(process.env.CORE_HTTP_URL ?? "http://127.0.0.1:7201")
    : null;
const contextClient = stateClient
  ? new ContextQueryClient(process.env.CORE_HTTP_URL ?? "http://127.0.0.1:7201")
  : null;
const radioContext = contextClient ? new RadioContext(contextClient) : null;
let provider =
  voiceRoute === "kiki_integration" ? configuredProvider(composition) : null;
let gateway: NativeGateway | null = null;
let audioServer: ReturnType<typeof startAudioServer> | null = null;
let voiceReady = false;
let voiceFailure: ManagedVoiceState | null = null;

function providerFailure(message?: string | null): ManagedVoiceState {
  return composition.provider === "openai" &&
    message?.startsWith("OpenAI credential unavailable")
    ? "openai_auth_required"
    : "provider_unavailable";
}

function refreshVoiceStatus() {
  if (!reportVoiceStatus) return;
  if (voiceFailure) reportVoiceStatus(voiceFailure);
  else if (!voiceReady) reportVoiceStatus("starting");
  else if (audioServer?.address() && coordinator?.audioConnectionId)
    reportVoiceStatus("ready");
  else reportVoiceStatus("waiting_for_audio");
}
const pcmOutput =
  voiceRoute === "kiki_integration"
    ? new PcmOutput(
        {
          begin: (token) => {
            if (!coordinator?.beginAudio(token)) return false;
            const connectionId = integrationRetirement
              ? coordinator.audioConnectionId
              : null;
            if (connectionId)
              conversation.integrationOutputStarted(connectionId, token);
            return true;
          },
          data: (token, bytes) => {
            coordinator?.appendAudio(token, bytes);
            if (integrationRetirement)
              conversation.integrationOutputSubmitted(token, bytes.length / 2);
          },
          final: (token) => coordinator?.finishAudio(token),
          abort: (token, reason) => coordinator?.abortAudio(token, reason),
        },
        pcmPrebufferMs(process.env.RIO_AUDIO_PREBUFFER_MS),
      )
    : null;
let fallback = false;
const conversation = new ConversationSession(
  {
    sendToolRequest: (intent, args, hooks) => {
      if (!coordinator?.isReady() || !stateClient?.isSynchronized())
        return Promise.resolve({
          version: CONTRACT_VERSION,
          executed: false,
          blocked_reason: "CORE_UNAVAILABLE" as const,
        });
      return coordinator.sendToolRequest(intent, args, hooks);
    },
  },
  {
    nativeTranscript: (id, speaker, text, final, role) =>
      gateway?.nativeTranscript(id, speaker, text, final, role),
    nativeAudio: (id, outputId, start, pcm) =>
      gateway?.nativeAudio(id, outputId, start, pcm) ?? false,
    nativeOutputDone: (id, outputId, finalSamples) =>
      gateway?.nativeOutputDone(id, outputId, finalSamples),
    nativeInputAborted: (id, utteranceId, reason) =>
      gateway?.nativeInputAborted(id, utteranceId, reason),
    nativeOutputAborted: (id, outputId, reason) =>
      gateway?.nativeOutputAborted(id, outputId, reason),
    nativeOperationEnded: (id, reason) =>
      gateway?.nativeOperationEnded(id, reason),
    nativeOutcome: (record) => gateway?.nativeOutcome(record),
    transcript: (text, speaker, final) => {
      if (voiceRoute === "kiki_integration")
        coordinator?.sendTranscript(text, speaker, final);
    },
    health: (ready, terminalReason) => {
      const status = provider?.getStatus();
      voiceReady = ready;
      if (ready) voiceFailure = null;
      else if (terminalReason || status?.fatal)
        voiceFailure = providerFailure(status?.error);
      refreshVoiceStatus();
      log.info({ provider: provider?.id, ready }, "Provider health");
      if (voiceRoute === "kiki_frontend") {
        gateway?.refreshStatus(
          terminalReason ?? (ready ? "provider_ready" : "provider_unavailable"),
        );
      } else if (!ready) {
        fallback = false;
        coordinator?.sendRioStatus("idle");
        let message = "Voice connection lost, reconnecting.";
        if (status?.fatal) {
          message =
            "Voice AI connection failed. Check provider settings and restart Rio.";
          if (provider?.id === "openai" && status.error) message = status.error;
        }
        coordinator?.sendTranscript(terminalReason ?? message, "kiki", true);
      } else
        coordinator?.sendTranscript("Voice connection restored.", "kiki", true);
    },
    done: () => {
      if (voiceRoute === "kiki_frontend") {
        gateway?.refreshStatus("response_done");
        return;
      }
      if (!conversation.isPressed() && !conversation.isResponding())
        coordinator?.sendRioStatus("idle");
    },
    interruption: (key) => {
      coordinator?.retireAudio(key);
    },
    integrationSubmitted: () => coordinator?.sendRioStatus("processing"),
    continuityLost: () => {
      coordinator?.sendTranscript(
        "Voice conversation reset. Previous conversation context was lost.",
        "kiki",
        true,
      );
    },
    inputEnded: (submitted) => {
      if (voiceRoute === "kiki_frontend") return;
      fallback = false;
      if (!submitted) coordinator?.sendRioStatus("idle");
    },
  },
  10_000,
  composition.mode,
  () =>
    stateClient
      ? [
          buildStateContextPrompt(stateClient.getState(), {
            synchronized: stateClient.isSynchronized(),
            capabilities: coordinator?.getCapabilityHints(),
          }),
          radioContext?.prompt(),
        ]
          .filter(Boolean)
          .join("\n\n")
      : "",
  () => {
    const context = stateClient?.getState()?.context;
    if (!context) return undefined;
    return stateClient?.isSynchronized() &&
      context.lifecycle.status === "active"
      ? context.binding
      : null;
  },
  stateClient && contextClient
    ? {
        transport: contextClient,
        snapshot: () =>
          stateClient.isSynchronized()
            ? (stateClient.getState().context ?? null)
            : null,
        qualify: (_proposal, result) =>
          qualifyMissionResult(
            result,
            stateClient.isSynchronized()
              ? stateClient.getState().context
              : null,
          ),
      }
    : undefined,
);
const integrationRetirement = !!(
  coordinator && provider?.integrationRetirement
);
if (integrationRetirement) {
  conversation.enableIntegrationRetirement();
  coordinator?.onOwnedAudioEvent((event) => {
    if (event.type === "ready")
      conversation.setIntegrationConnection(coordinator.audioConnectionId);
    else conversation.onOwnedAudioEvent(event);
    refreshVoiceStatus();
  });
}
if (nativePaths)
  gateway = new NativeGateway(
    nativePaths.root,
    conversation,
    null,
    () => !!(coordinator?.isReady() && stateClient?.isSynchronized()),
    composition.mode,
    clientEndpoint,
  );

// PCM is optional media transport; a native endpoint keeps its media locally.
if (voiceRoute === "kiki_integration") {
  provider?.pcm?.onRequest((token) => pcmOutput?.request(token));
  provider?.pcm?.onAudio((base64, token) => {
    coordinator?.sendRioStatus("responding");
    pcmOutput?.append(token, Buffer.from(base64, "base64"));
  });
  provider?.pcm?.onAudioDone((token) => pcmOutput?.finish(token));
  provider?.pcm?.onGenerationDone((token, outcome) =>
    pcmOutput?.generationDone(token, outcome),
  );
}
coordinator?.onConnectionChanged((ready) => {
  if (integrationRetirement)
    conversation.setIntegrationConnection(
      ready ? (coordinator?.audioConnectionId ?? null) : null,
    );
  refreshVoiceStatus();
  // A replacement control connection requires a new authoritative baseline.
  stateClient?.disconnect();
  if (ready) stateClient?.connect();
  else {
    if (voiceRoute === "kiki_integration") {
      conversation.cancelInput();
      fallback = false;
    }
  }
  gateway?.refreshStatus("core_changed");
});
coordinator?.onFatalLatch((reason) => {
  voiceReady = false;
  voiceFailure = "provider_unavailable";
  refreshVoiceStatus();
  log.error({ reason }, "Core requires operator recovery");
  void conversation.close();
});
stateClient?.onStateChanged(() => {
  const context = stateClient.getState().context;
  radioContext?.update(context ?? null);
  if (context) conversation.updateLifecycle(context);
  gateway?.refreshStatus("core_changed");
});
stateClient?.onConnectionChanged((connected) =>
  radioContext?.setConnected(connected),
);
stateClient?.onFrame((frame) => {
  if (frame.type === "event" && frame.payload.kind === "context_event") {
    const { kind: _kind, observed_at: _observed, ...event } = frame.payload;
    radioContext?.receive(event);
  } else if (
    frame.type === "status" &&
    frame.payload.kind === "resync_required"
  ) {
    radioContext?.resynchronize();
  }
});

function startLocalAudioServer() {
  return startAudioServer({
    port: Number(process.env.AUDIO_WS_PORT ?? "8080"),
    token: ipcToken,
    onStart: (channel, identity) => {
      if (
        !provider?.pcm ||
        (!channel?.is_fallback && channel?.recipient_type !== "SystemAgent")
      )
        return false;
      if (integrationRetirement) {
        conversation.setIntegrationConnection(
          coordinator?.audioConnectionId ?? null,
        );
        if (!coordinator?.audioConnectionId) return false;
      }
      if (channel?.is_fallback && conversation.isPressed() && !fallback)
        return false;
      if (
        channel?.is_fallback &&
        !conversation.isPressed() &&
        provider.getIsResponding()
      )
        return false;
      if (
        conversation.press(
          {
            channel,
          },
          identity === null || identity === undefined
            ? undefined
            : typeof identity.sessionId === "number"
              ? `number:${identity.sessionId}:${identity.pttStartMs}`
              : `string:${identity.sessionId}`,
        )
      ) {
        fallback = channel?.is_fallback === true;
        coordinator?.sendRioStatus("listening");
        return true;
      }
      return false;
    },
    onEnd: () => {
      if (conversation.isPressed()) conversation.cancelInput();
    },
    onAudio: (audio, channel, final) => {
      if (!conversation.isPressed()) return;
      if (channel?.is_fallback && !fallback) return;
      conversation.appendAudio(audio);
      if (final) {
        const submitted = conversation.release();
        fallback = false;
        if (submitted) coordinator?.sendRioStatus("processing");
      }
    },
  });
}

async function shutdown() {
  if (gateway) await gateway.close();
  await conversation.close();
  stateClient?.disconnect();
  coordinator?.disconnect();
  if (audioServer) {
    for (const client of audioServer.clients) client.terminate();
    audioServer.close();
  }
}
process.once("SIGINT", () => {
  void shutdown();
});
process.once("SIGTERM", () => {
  void shutdown();
});
void (async () => {
  if (gateway) {
    // Bind the validated private chain before configuredProvider can create
    // generic application directories with ordinary umask permissions.
    await gateway.listen();
    provider = configuredProvider(composition);
    gateway.setProvider(provider);
    log.info(
      { transport: clientEndpoint.transport, address: gateway.address },
      "Native client listener ready",
    );
  }
  if (voiceRoute === "kiki_integration") {
    audioServer = startLocalAudioServer();
    if (reportVoiceStatus) audioServer.once("listening", refreshVoiceStatus);
  }
  void coordinator
    ?.connectToCore()
    .catch((error) =>
      log.error(
        { err: error },
        "Core startup failed; reconnect policy remains active",
      ),
    );
  if (voiceRoute === "kiki_integration" && provider)
    void conversation.replace(provider).catch((error) => {
      voiceReady = false;
      voiceFailure = providerFailure(
        error instanceof Error ? error.message : undefined,
      );
      refreshVoiceStatus();
      log.error(
        { err: error },
        "Provider connection failed; no provider fallback",
      );
    });
  else if (!provider) {
    voiceFailure = "grok_key_required";
    refreshVoiceStatus();
    log.info("No configured conversation provider");
  }
})().catch((error) => {
  voiceReady = false;
  voiceFailure = "provider_unavailable";
  refreshVoiceStatus();
  log.error({ err: error }, "Rio startup failed");
  void shutdown().finally(() => {
    process.exitCode = 1;
  });
});
