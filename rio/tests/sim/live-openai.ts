/** Explicit, bounded operator probe. Importing this module has no live effects. */
import { constants } from "node:fs";
import { open } from "node:fs/promises";
import https from "node:https";
import { isAbsolute, resolve } from "node:path";
import WebSocket from "ws";
import { OpenAIProvider } from "../../src/conversation/openai";
import {
  CONVERSATION_INSTRUCTIONS,
  INITIAL_AIRBRIDGE_PROFILE,
} from "../../src/conversation/policy";
import type { ConversationProvider } from "../../src/conversation/provider";
import { CONVERSATION_TOOLS } from "../../src/conversation/tools";

// Keep encoded appends far below the adapter's 2 MiB WebSocket buffer bound.
const LIMIT_BYTES = 128 * 1024;
const DEADLINE_MS = 45_000;
const OPERATION = "live-probe";
type Stage =
  | "admission"
  | "mint"
  | "upgrade"
  | "configuration"
  | "connect"
  | "input"
  | "tool"
  | "continuation"
  | "audio"
  | "cancel"
  | "reconcile"
  | "disconnect";
export type ProbeResult = {
  route: "openai-personal";
  profile: "gpt-realtime-2.1/marin/en/ptt";
  outcome: "pass" | "fail";
  stage: Stage;
  elapsedMs: number;
  toolCount: number;
  audioSamples: number;
  continued: boolean;
  cancelled: boolean;
  reconciled: boolean;
  disconnected: boolean;
};
export type ProbeOptions = {
  optIn: boolean;
  authPath: string;
  pcmPath: string;
};
export type ProbeDependencies = {
  platform?: string;
  createProvider?: (
    authPath: string,
    observeWire: (
      kind: "request" | "ack" | "response-create" | "tool-output",
      id?: string,
    ) => void,
  ) => ConversationProvider;
  readPcm?: (path: string) => Promise<Buffer>;
  signal?: AbortSignal;
  deadlineMs?: number;
};

const canonical = (path: string) => isAbsolute(path) && resolve(path) === path;
async function readPcm(path: string): Promise<Buffer> {
  const file = await open(
    path,
    constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK,
  );
  try {
    const stat = await file.stat();
    if (
      !stat.isFile() ||
      stat.size < 2 ||
      stat.size > LIMIT_BYTES ||
      stat.size % 2
    )
      throw Error();
    const pcm = Buffer.alloc(stat.size);
    let used = 0;
    while (used < pcm.length) {
      const { bytesRead } = await file.read(pcm, used, pcm.length - used, used);
      if (!bytesRead) throw Error();
      used += bytesRead;
    }
    const after = await file.stat();
    if (
      after.dev !== stat.dev ||
      after.ino !== stat.ino ||
      after.size !== stat.size ||
      after.mtimeMs !== stat.mtimeMs
    )
      throw Error();
    // This operator input is raw PCM; reject the common container signature.
    if (
      pcm.length >= 12 &&
      pcm.toString("ascii", 0, 4) === "RIFF" &&
      pcm.toString("ascii", 8, 12) === "WAVE"
    )
      throw Error();
    return pcm;
  } finally {
    await file.close();
  }
}

export async function runProbe(
  options: ProbeOptions,
  dependencies: ProbeDependencies = {},
): Promise<ProbeResult> {
  const began = Date.now();
  const result: ProbeResult = {
    route: "openai-personal",
    profile: "gpt-realtime-2.1/marin/en/ptt",
    outcome: "fail",
    stage: "admission",
    elapsedMs: 0,
    toolCount: 0,
    audioSamples: 0,
    continued: false,
    cancelled: false,
    reconciled: false,
    disconnected: false,
  };
  let provider: ConversationProvider | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let failed = false;
  let stopped = false;
  let finish!: () => void;
  let rejectDone!: () => void;
  const done = new Promise<void>((resolve, reject) => {
    finish = resolve;
    rejectDone = () => reject(Error());
  });
  // The deadline may fire while admission I/O is still pending.
  void done.catch(() => {});
  // A failure is deliberately reported only as the fixed current stage.
  const fail = () => {
    if (!stopped) {
      failed = true;
      rejectDone();
    }
  };
  const onAbort = () => fail();
  try {
    if (
      (dependencies.platform ?? process.platform) !== "darwin" ||
      !options.optIn ||
      !canonical(options.authPath) ||
      !canonical(options.pcmPath)
    )
      return result;
    const remaining =
      (dependencies.deadlineMs ?? DEADLINE_MS) - (Date.now() - began);
    if (remaining <= 0 || dependencies.signal?.aborted) return result;
    timer = setTimeout(fail, remaining);
    dependencies.signal?.addEventListener("abort", onAbort, { once: true });
    const pcm = await Promise.race([
      (dependencies.readPcm ?? readPcm)(options.pcmPath),
      done as Promise<never>,
    ]);
    if (failed || dependencies.signal?.aborted) return result;
    let secondResponse: string | undefined;
    let expectedCallId: string | undefined;
    let responseCreates = 0;
    let toolOutputSeen = false;
    let continuationCreateSeen = false;
    let cancellationRequest = false;
    let cancellationAck = false;
    const observeWire = (
      kind: "request" | "ack" | "response-create" | "tool-output",
      id?: string,
    ) => {
      if (stopped || failed) return;
      if (kind === "response-create") {
        responseCreates++;
        if (responseCreates === 2 && toolOutputSeen)
          continuationCreateSeen = true;
        else if (responseCreates !== 1) fail();
      } else if (kind === "tool-output") {
        if (
          !expectedCallId ||
          id !== expectedCallId ||
          toolOutputSeen ||
          secondResponse
        )
          fail();
        else toolOutputSeen = true;
      } else if (id === secondResponse) {
        if (kind === "request") cancellationRequest = true;
        if (kind === "ack" && cancellationRequest) cancellationAck = true;
      }
    };
    const nativeProvider = (
      dependencies.createProvider ??
      ((path, observe) =>
        new OpenAIProvider(path, {
          request: (url, requestOptions, callback) => {
            result.stage = "mint";
            return https.request(url, requestOptions, callback);
          },
          websocket: (url, protocols, socketOptions) => {
            result.stage = "upgrade";
            const socket = new WebSocket(url, protocols, socketOptions);
            const send = socket.send.bind(socket);
            socket.send = ((
              data: string,
              callback?: (error?: Error) => void,
            ) => {
              send(data, callback);
              try {
                const message = JSON.parse(String(data)) as {
                  type?: string;
                  response_id?: string;
                  item?: { type?: string; call_id?: string };
                };
                if (message.type === "response.create")
                  observe("response-create");
                if (
                  message.type === "conversation.item.create" &&
                  message.item?.type === "function_call_output"
                )
                  observe("tool-output", message.item.call_id);
                if (message.type === "response.cancel" && message.response_id)
                  observe("request", message.response_id);
              } catch {
                /* Adapter owns message validation. */
              }
            }) as typeof socket.send;
            socket.on("message", (raw) => {
              try {
                const message = JSON.parse(raw.toString()) as {
                  type?: string;
                  response?: { id?: string; status?: string };
                };
                if (
                  message.type === "response.done" &&
                  message.response?.status === "cancelled" &&
                  message.response.id
                )
                  observe("ack", message.response.id);
              } catch {
                /* Adapter owns message validation. */
              }
            });
            socket.on("open", () => {
              if (!stopped) result.stage = "configuration";
            });
            return socket;
          },
        }))
    )(options.authPath, observeWire);
    provider = nativeProvider;
    const native = nativeProvider.native;
    if (!native?.bindNativeOperation) return result;
    nativeProvider.onHealth((connected) => {
      if (!connected && !stopped) fail();
    });
    let firstResponse: string | undefined;
    let audioIdentity: { itemId: string; contentIndex: number } | undefined;
    native.onNativeResponse((operationId, responseId) => {
      if (
        stopped ||
        failed ||
        operationId !== OPERATION ||
        (firstResponse && secondResponse)
      ) {
        fail();
        return false;
      }
      if (!firstResponse) {
        if (responseCreates !== 1) {
          fail();
          return false;
        }
        firstResponse = responseId;
      } else {
        if (!toolOutputSeen || !continuationCreateSeen) {
          fail();
          return false;
        }
        secondResponse = responseId;
        result.continued = true;
        result.stage = "audio";
      }
      return true;
    });
    native.onNativeToolProposal(async (proposal) => {
      if (
        stopped ||
        failed ||
        proposal.operationId !== OPERATION ||
        proposal.responseId !== firstResponse ||
        proposal.name !== "execute_comm" ||
        (proposal.arguments as { intent?: unknown } | null)?.intent !==
          "COMMS.GROUND_POWER_ON" ||
        result.toolCount !== 0
      ) {
        fail();
        return null;
      }
      result.toolCount = 1;
      expectedCallId = proposal.callId;
      result.stage = "continuation";
      return {
        output: '{"success":false,"outcome":"rejected","reason":"PROBE_ONLY"}',
        continueResponse: true,
      };
    });
    native.onNativeGenerationDone((operationId, responseId) => {
      if (stopped || failed || operationId !== OPERATION) {
        fail();
        return false;
      }
      if (responseId === firstResponse && result.toolCount === 1) {
        native.notifyNativeResponseRetired?.(OPERATION, responseId);
        return true;
      }
      return responseId === secondResponse;
    });
    native.onNativeOutputDone(
      (operationId, responseId) =>
        operationId === OPERATION && responseId === secondResponse,
    );
    native.onNativeTranscript(() => true);
    native.onNativeAudio((event) => {
      if (
        stopped ||
        failed ||
        event.operationId !== OPERATION ||
        event.responseId !== secondResponse ||
        !Buffer.isBuffer(event.pcm) ||
        !event.pcm.length ||
        event.pcm.length % 2 ||
        (audioIdentity &&
          (audioIdentity.itemId !== event.itemId ||
            audioIdentity.contentIndex !== event.contentIndex))
      ) {
        fail();
        return false;
      }
      result.audioSamples += event.pcm.length / 2;
      if (audioIdentity) return true; // Already cancelling; discard any queued frames.
      audioIdentity = {
        itemId: event.itemId,
        contentIndex: event.contentIndex,
      };
      result.stage = "cancel";
      void (async () => {
        try {
          await native.cancelNativeResponse(event.responseId);
          if (failed || stopped) return;
          if (!cancellationRequest || !cancellationAck) {
            fail();
            return;
          }
          result.cancelled = true;
          result.stage = "reconcile";
          const reconciled = await native.reconcileNativeHistory(
            event.itemId,
            event.contentIndex,
            0,
          );
          if (failed || stopped) return;
          result.reconciled = reconciled;
          if (!result.reconciled) fail();
          else finish();
        } catch {
          fail();
        }
      })();
      return true;
    });
    nativeProvider.configure({
      instructions: CONVERSATION_INSTRUCTIONS,
      tools: CONVERSATION_TOOLS,
      profile: INITIAL_AIRBRIDGE_PROFILE,
    });
    result.stage = "connect";
    await Promise.race([nativeProvider.connect(), done]);
    if (failed) return result;
    native.bindNativeOperation(OPERATION);
    result.stage = "input";
    // Each append stays within the adapter's wire limit; an even partial tail is valid.
    for (let offset = 0; offset < pcm.length; offset += 960)
      native.appendNativeInput(pcm.subarray(offset, offset + 960));
    native.commitNativeInput();
    result.stage = "tool";
    await done;
    if (
      !failed &&
      result.toolCount === 1 &&
      result.continued &&
      result.audioSamples > 0 &&
      result.cancelled &&
      result.reconciled
    )
      result.outcome = "pass";
  } catch {
    result.outcome = "fail";
  } finally {
    stopped = true;
    if (timer) clearTimeout(timer);
    dependencies.signal?.removeEventListener("abort", onAbort);
    if (provider) {
      result.stage = result.outcome === "pass" ? "disconnect" : result.stage;
      try {
        await provider.disconnect();
        result.disconnected = true;
      } catch {
        result.outcome = "fail";
        result.stage = "disconnect";
      }
    }
    if (result.outcome === "pass" && !result.disconnected)
      result.outcome = "fail";
    result.elapsedMs = Math.max(0, Date.now() - began);
  }
  return result;
}

function parseArgs(args: string[]): ProbeOptions | null {
  if (
    args.length !== 5 ||
    args[0] !== "--live-openai" ||
    args[1] !== "--auth-path" ||
    args[3] !== "--pcm-path"
  )
    return null;
  return { optIn: true, authPath: args[2] ?? "", pcmPath: args[4] ?? "" };
}

type SignalSource = {
  on(event: "SIGINT" | "SIGTERM", callback: () => void): unknown;
  off(event: "SIGINT" | "SIGTERM", callback: () => void): unknown;
};

export async function runCli(
  args: string[],
  dependencies: ProbeDependencies = {},
  signals: SignalSource = process,
): Promise<ProbeResult> {
  const controller = new AbortController();
  const onSignal = () => controller.abort();
  signals.on("SIGINT", onSignal);
  signals.on("SIGTERM", onSignal);
  const options = parseArgs(args) ?? {
    optIn: false,
    authPath: "",
    pcmPath: "",
  };
  try {
    return await runProbe(options, {
      ...dependencies,
      signal: controller.signal,
    });
  } finally {
    signals.off("SIGINT", onSignal);
    signals.off("SIGTERM", onSignal);
  }
}

if (require.main === module) {
  void runCli(process.argv.slice(2)).then((result) => {
    process.stdout.write(`${JSON.stringify(result)}\n`);
    process.exitCode = result.outcome === "pass" ? 0 : 1;
  });
}
