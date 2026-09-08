import { CONTRACT_VERSION } from "./contracts/index";
import { configuredProvider } from "./conversation/config";
import { PcmOutput } from "./conversation/pcm-output";
import { ConversationSession } from "./conversation/session";
import { RioCoordinator } from "./coordinator/coordinator";
import { buildStateContextPrompt, CoreStateClient } from "./core/state-client";
import { createLogger } from "./logging";
import { startAudioServer } from "./transport/audio-ws";
import { loadIpcToken } from "./transport/token";
import { startRioServer } from "./transport/ws";

const log = createLogger("rio:index");
const ipcToken = loadIpcToken();
const coordinator = new RioCoordinator(
  process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200",
  {
    audioUrl: process.env.CORE_AUDIO_WS_URL ?? null,
  },
);
const stateClient = new CoreStateClient(
  process.env.CORE_HTTP_URL ?? "http://127.0.0.1:7201",
);
const provider = configuredProvider();
const pcmOutput = new PcmOutput((bytes, final) =>
  coordinator.sendAudioResponseBinary(bytes, 24000, final),
);
let fallback = false;
const conversation = new ConversationSession(
  {
    sendToolRequest: (intent, args) => {
      if (!stateClient.isSynchronized())
        return Promise.resolve({
          version: CONTRACT_VERSION,
          executed: false,
          blocked_reason: "CORE_UNAVAILABLE" as const,
        });
      return coordinator.sendToolRequest(intent, args);
    },
  },
  {
    transcript: (text, speaker, final) =>
      coordinator.sendTranscript(text, speaker, final),
    health: (ready, terminalReason) => {
      log.info({ provider: provider?.id, ready }, "Provider health");
      if (!ready) {
        pcmOutput.reset();
        fallback = false;
        coordinator.sendRioStatus("idle");
        coordinator.sendTranscript(
          terminalReason ??
            (provider?.getStatus().fatal
              ? "Voice AI connection failed. Check provider settings and restart Rio."
              : "Voice connection lost, reconnecting."),
          "kiki",
          true,
        );
      } else
        coordinator.sendTranscript("Voice connection restored.", "kiki", true);
    },
    done: () => {
      pcmOutput.reset();
      if (!conversation.isPressed() && !conversation.isResponding())
        coordinator.sendRioStatus("idle");
    },
    inputEnded: (submitted) => {
      fallback = false;
      if (!submitted) coordinator.sendRioStatus("idle");
    },
  },
);

// PCM is optional media transport; a native endpoint keeps its media locally.
provider?.pcm?.onAudio((base64) => {
  coordinator.sendRioStatus("responding");
  pcmOutput.append(Buffer.from(base64, "base64"));
});
provider?.pcm?.onAudioDone(() => pcmOutput.finish());
coordinator.onConnectionChanged((ready) => {
  // A replacement control connection requires a new authoritative baseline.
  stateClient.disconnect();
  if (ready) stateClient.connect();
  else {
    conversation.cancelInput();
    fallback = false;
  }
});
coordinator.onFatalLatch((reason) => {
  log.error({ reason }, "Core requires operator recovery");
  void conversation.close();
});
stateClient.onStateChanged((state) =>
  conversation.updateState(buildStateContextPrompt(state)),
);

const rioServer = startRioServer({
  port: Number(process.env.RIO_WS_PORT ?? "7210"),
  token: ipcToken,
});
const audioServer = startAudioServer({
  port: Number(process.env.AUDIO_WS_PORT ?? "8080"),
  token: ipcToken,
  onStart: (channel) => {
    if (
      !provider?.pcm ||
      (!channel?.is_fallback && channel?.recipient_type !== "SystemAgent")
    )
      return false;
    if (channel?.is_fallback && conversation.isPressed() && !fallback)
      return false;
    if (
      channel?.is_fallback &&
      !conversation.isPressed() &&
      provider.getIsResponding()
    )
      return false;
    if (
      conversation.press({
        channel,
        state: buildStateContextPrompt(stateClient.getState()),
      })
    ) {
      fallback = channel?.is_fallback === true;
      coordinator.sendRioStatus("listening");
      return true;
    }
    return false;
  },
  onEnd: () => conversation.cancelInput(),
  onAudio: (audio, channel, final) => {
    if (!conversation.isPressed()) return;
    if (channel?.is_fallback && !fallback) return;
    conversation.appendAudio(audio);
    if (final) {
      const submitted = conversation.release();
      fallback = false;
      if (submitted) coordinator.sendRioStatus("processing");
    }
  },
});

async function shutdown() {
  await conversation.close();
  stateClient.disconnect();
  coordinator.disconnect();
  for (const server of [rioServer, audioServer]) {
    for (const client of server.clients) client.terminate();
    server.close();
  }
}
process.once("SIGINT", () => {
  void shutdown();
});
process.once("SIGTERM", () => {
  void shutdown();
});
void coordinator
  .connectToCore()
  .catch((error) =>
    log.error(
      { err: error },
      "Core startup failed; reconnect policy remains active",
    ),
  );
if (provider)
  void conversation
    .replace(provider)
    .catch((error) =>
      log.error(
        { err: error },
        "Provider connection failed; no provider fallback",
      ),
    );
else log.info("No configured conversation provider");
