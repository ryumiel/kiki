/** Explicit, bounded operator probe. Importing this module has no live effects. */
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
import { prerecordedPcm } from "./live-openai.fixture";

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
type FailureReason =
  | "admission"
  | "deadline"
  | "signal"
  | "provider_unavailable"
  | "response_correlation"
  | "tool_correlation"
  | "tool_name"
  | "tool_intent"
  | "initial_audio_correlation"
  | "invalid_audio"
  | "generation_without_tool"
  | "output_correlation"
  | "wire_order"
  | "operation_failure";
type TerminalStatus =
  | "completed"
  | "failed"
  | "incomplete"
  | "cancelled"
  | "other"
  | "absent";
type WireObservation = {
  providerErrors: number;
  responseCreated: number;
  completedToolItems: number;
  audioDeltas: number;
  responseDone: number;
  terminalStatus: TerminalStatus;
  socketError: boolean;
  socketClose: boolean;
};
type WireKind =
  | "request"
  | "ack"
  | "response-create"
  | "tool-output"
  | "provider-error"
  | "response-created"
  | "completed-tool-item"
  | "audio-delta"
  | "response-done"
  | "socket-error"
  | "socket-close";
const terminalStatus = (value: unknown): TerminalStatus =>
  value === "completed" ||
  value === "failed" ||
  value === "incomplete" ||
  value === "cancelled"
    ? value
    : "other";
export type ProbeResult = {
  route: "openai-personal";
  profile: "gpt-realtime-2.1/marin/en/ptt";
  outcome: "pass" | "fail";
  stage: Stage;
  elapsedMs: number;
  toolCount: number;
  audioSamples: number;
  initialAudioSamples: number;
  initialReconciled: boolean;
  continued: boolean;
  cancelled: boolean;
  reconciled: boolean;
  disconnected: boolean;
  failureReason?: FailureReason;
  observed: WireObservation;
};
export type ProbeOptions = {
  optIn: boolean;
  authPath: string;
};
export type ProbeDependencies = {
  platform?: string;
  createProvider?: (
    authPath: string,
    observeWire: (kind: WireKind, value?: string) => void,
  ) => ConversationProvider;
  signal?: AbortSignal;
  deadlineMs?: number;
};

const canonical = (path: string) => isAbsolute(path) && resolve(path) === path;

export async function runProbe(
  options: ProbeOptions,
  dependencies: ProbeDependencies = {},
): Promise<ProbeResult> {
  const began = Date.now();
  const observed: WireObservation = {
    providerErrors: 0,
    responseCreated: 0,
    completedToolItems: 0,
    audioDeltas: 0,
    responseDone: 0,
    terminalStatus: "absent",
    socketError: false,
    socketClose: false,
  };
  const result: ProbeResult = {
    route: "openai-personal",
    profile: "gpt-realtime-2.1/marin/en/ptt",
    outcome: "fail",
    stage: "admission",
    elapsedMs: 0,
    toolCount: 0,
    audioSamples: 0,
    initialAudioSamples: 0,
    initialReconciled: false,
    continued: false,
    cancelled: false,
    reconciled: false,
    disconnected: false,
    observed: { ...observed },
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
  // The deadline can fire during any provider operation.
  void done.catch(() => {});
  // Preserve the first fixed local reason through later failures and cleanup.
  const fail = (reason: FailureReason) => {
    if (!stopped) {
      result.failureReason ??= reason;
      failed = true;
      rejectDone();
    }
  };
  const onAbort = () => fail("signal");
  try {
    if (
      (dependencies.platform ?? process.platform) !== "darwin" ||
      !options.optIn ||
      !canonical(options.authPath)
    ) {
      result.failureReason = "admission";
      return result;
    }
    const remaining =
      (dependencies.deadlineMs ?? DEADLINE_MS) - (Date.now() - began);
    if (remaining <= 0 || dependencies.signal?.aborted) {
      result.failureReason = remaining <= 0 ? "deadline" : "signal";
      return result;
    }
    timer = setTimeout(() => fail("deadline"), remaining);
    dependencies.signal?.addEventListener("abort", onAbort, { once: true });
    const pcm = prerecordedPcm();
    if (failed || dependencies.signal?.aborted) {
      if (dependencies.signal?.aborted) fail("signal");
      return result;
    }
    let secondResponse: string | undefined;
    let expectedCallId: string | undefined;
    let responseCreates = 0;
    let toolOutputSeen = false;
    let continuationCreateSeen = false;
    let cancellationRequest = false;
    let cancellationAck = false;
    const observeWire = (kind: WireKind, value?: string) => {
      if (stopped) return;
      const bump = (count: number) => Math.min(count + 1, 1_000_000);
      if (kind === "provider-error") {
        observed.providerErrors = bump(observed.providerErrors);
        fail("provider_unavailable");
      } else if (kind === "response-created")
        observed.responseCreated = bump(observed.responseCreated);
      else if (kind === "completed-tool-item")
        observed.completedToolItems = bump(observed.completedToolItems);
      else if (kind === "audio-delta")
        observed.audioDeltas = bump(observed.audioDeltas);
      else if (kind === "response-done") {
        observed.responseDone = bump(observed.responseDone);
        observed.terminalStatus = terminalStatus(value);
      } else if (kind === "socket-error") {
        observed.socketError = true;
        fail("provider_unavailable");
      } else if (kind === "socket-close") {
        observed.socketClose = true;
        fail("provider_unavailable");
      }
      if (failed) return;
      if (kind === "response-create") {
        responseCreates++;
        if (responseCreates === 2 && toolOutputSeen)
          continuationCreateSeen = true;
        else if (responseCreates !== 1) fail("wire_order");
      } else if (kind === "tool-output") {
        if (
          !expectedCallId ||
          value !== expectedCallId ||
          toolOutputSeen ||
          secondResponse
        )
          fail("tool_correlation");
        else toolOutputSeen = true;
      } else if (value === secondResponse) {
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
                  item?: { type?: string; status?: string };
                  response?: { id?: string; status?: string };
                };
                if (message.type === "error") observe("provider-error");
                if (message.type === "response.created")
                  observe("response-created");
                if (
                  message.type === "response.output_item.done" &&
                  message.item?.type === "function_call" &&
                  message.item.status === "completed"
                )
                  observe("completed-tool-item");
                if (
                  message.type === "response.output_audio.delta" ||
                  message.type === "response.audio.delta"
                )
                  observe("audio-delta");
                if (message.type === "response.done")
                  observe(
                    "response-done",
                    terminalStatus(message.response?.status),
                  );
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
            socket.on("error", () => {
              try {
                observe("socket-error");
              } catch {
                /* Observation cannot intercept adapter handling. */
              }
            });
            socket.on("close", () => {
              try {
                observe("socket-close");
              } catch {
                /* Observation cannot intercept adapter handling. */
              }
            });
            socket.on("open", () => {
              if (!stopped && !failed) result.stage = "configuration";
            });
            return socket;
          },
        }))
    )(options.authPath, observeWire);
    provider = nativeProvider;
    const native = nativeProvider.native;
    if (!native?.bindNativeOperation) {
      fail("operation_failure");
      return result;
    }
    nativeProvider.onHealth((connected) => {
      if (!connected && !stopped) fail("provider_unavailable");
    });
    let firstResponse: string | undefined;
    let audioIdentity: { itemId: string; contentIndex: number } | undefined;
    let initialIdentity: { itemId: string; contentIndex: number } | undefined;
    let initialGeneration:
      | { itemId: string; contentIndex: number; finalSamples: number }
      | undefined;
    let initialFinalSamples: number | undefined;
    let initialRetiring = false;
    const retireInitial = () => {
      if (
        failed ||
        stopped ||
        initialRetiring ||
        !initialGeneration ||
        initialFinalSamples === undefined ||
        !initialIdentity ||
        !firstResponse ||
        result.toolCount !== 1
      )
        return;
      if (
        initialFinalSamples !== initialGeneration.finalSamples ||
        result.initialAudioSamples !== initialFinalSamples
      ) {
        fail("initial_audio_correlation");
        return;
      }
      const responseToRetire = firstResponse;
      const identity = initialIdentity;
      initialRetiring = true;
      result.stage = "reconcile";
      void (async () => {
        try {
          const acknowledged = await native.reconcileNativeHistory(
            identity.itemId,
            identity.contentIndex,
            0,
          );
          if (failed || stopped) return;
          if (!acknowledged) {
            fail("operation_failure");
            return;
          }
          result.initialReconciled = true;
          native.notifyNativeResponseRetired?.(OPERATION, responseToRetire);
        } catch {
          fail("operation_failure");
        }
      })();
    };
    native.onNativeResponse((operationId, responseId) => {
      if (stopped || failed) return false;
      if (operationId !== OPERATION || (firstResponse && secondResponse)) {
        fail("response_correlation");
        return false;
      }
      if (!firstResponse) {
        if (responseCreates !== 1) {
          fail("wire_order");
          return false;
        }
        firstResponse = responseId;
      } else {
        if (!toolOutputSeen || !continuationCreateSeen) {
          fail("wire_order");
          return false;
        }
        secondResponse = responseId;
        result.continued = true;
        result.stage = "audio";
      }
      return true;
    });
    native.onNativeToolProposal(async (proposal) => {
      if (stopped || failed) return null;
      if (
        proposal.operationId !== OPERATION ||
        proposal.responseId !== firstResponse ||
        result.toolCount !== 0
      ) {
        fail("tool_correlation");
        return null;
      }
      if (proposal.name !== "execute_comm") {
        fail("tool_name");
        return null;
      }
      if (
        (proposal.arguments as { intent?: unknown } | null)?.intent !==
        "COMMS.GROUND_POWER_ON"
      ) {
        fail("tool_intent");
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
    native.onNativeGenerationDone((operationId, responseId, output) => {
      if (stopped || failed) return false;
      if (operationId !== OPERATION) {
        fail("response_correlation");
        return false;
      }
      if (responseId === firstResponse) {
        if (result.toolCount !== 1) {
          fail("generation_without_tool");
          return false;
        }
        if (output) {
          if (
            (initialIdentity &&
              (output.itemId !== initialIdentity.itemId ||
                output.contentIndex !== initialIdentity.contentIndex)) ||
            output.finalSamples < 1 ||
            (initialFinalSamples !== undefined &&
              initialFinalSamples !== output.finalSamples)
          ) {
            fail("initial_audio_correlation");
            return false;
          }
          initialGeneration = {
            itemId: output.itemId,
            contentIndex: output.contentIndex,
            finalSamples: output.finalSamples,
          };
          retireInitial();
        } else if (initialIdentity) {
          fail("initial_audio_correlation");
          return false;
        } else native.notifyNativeResponseRetired?.(OPERATION, responseId);
        return true;
      }
      if (responseId === secondResponse) return true;
      fail("output_correlation");
      return false;
    });
    native.onNativeOutputDone((operationId, responseId, finalSamples) => {
      if (stopped || failed) return false;
      if (responseId === firstResponse) {
        if (
          operationId !== OPERATION ||
          !initialIdentity ||
          finalSamples !== result.initialAudioSamples ||
          (initialGeneration && finalSamples !== initialGeneration.finalSamples)
        ) {
          fail("initial_audio_correlation");
          return false;
        }
        initialFinalSamples = finalSamples;
        retireInitial();
        return true;
      }
      if (operationId !== OPERATION || responseId !== secondResponse) {
        fail("output_correlation");
        return false;
      }
      return true;
    });
    native.onNativeTranscript(() => true);
    native.onNativeAudio((event) => {
      if (stopped || failed) return false;
      if (
        event.operationId !== OPERATION ||
        (event.responseId !== firstResponse &&
          event.responseId !== secondResponse)
      ) {
        fail("output_correlation");
        return false;
      }
      if (
        !Buffer.isBuffer(event.pcm) ||
        !event.pcm.length ||
        event.pcm.length % 2
      ) {
        fail("invalid_audio");
        return false;
      }
      if (event.responseId === firstResponse) {
        if (
          secondResponse ||
          initialFinalSamples !== undefined ||
          event.startSample !== result.initialAudioSamples ||
          (initialGeneration &&
            (initialGeneration.itemId !== event.itemId ||
              initialGeneration.contentIndex !== event.contentIndex ||
              result.initialAudioSamples + event.pcm.length / 2 >
                initialGeneration.finalSamples)) ||
          (initialIdentity &&
            (initialIdentity.itemId !== event.itemId ||
              initialIdentity.contentIndex !== event.contentIndex))
        ) {
          fail("initial_audio_correlation");
          return false;
        }
        initialIdentity ??= {
          itemId: event.itemId,
          contentIndex: event.contentIndex,
        };
        result.initialAudioSamples += event.pcm.length / 2;
        return true;
      }
      if (
        audioIdentity &&
        (audioIdentity.itemId !== event.itemId ||
          audioIdentity.contentIndex !== event.contentIndex)
      ) {
        fail("output_correlation");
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
            fail("operation_failure");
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
          if (!result.reconciled) fail("operation_failure");
          else finish();
        } catch {
          fail("operation_failure");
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
    fail("operation_failure");
    result.outcome = "fail";
  } finally {
    stopped = true;
    result.observed = { ...observed };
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
        result.failureReason ??= "operation_failure";
      }
    }
    if (result.outcome === "pass" && !result.disconnected)
      result.outcome = "fail";
    result.elapsedMs = Math.max(0, Date.now() - began);
    if (result.outcome === "pass") delete result.failureReason;
  }
  return result;
}

function parseArgs(args: string[]): ProbeOptions | null {
  if (
    args.length !== 3 ||
    args[0] !== "--live-openai" ||
    args[1] !== "--auth-path"
  )
    return null;
  return { optIn: true, authPath: args[2] ?? "" };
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
