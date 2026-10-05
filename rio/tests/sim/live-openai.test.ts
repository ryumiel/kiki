import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { EventEmitter } from "node:events";
import { realpathSync } from "node:fs";
import { chmod, mkdtemp, rm, writeFile } from "node:fs/promises";
import type { ClientRequest, IncomingMessage } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { PassThrough } from "node:stream";
import { afterEach, test } from "node:test";
import WebSocket from "ws";
import { OpenAIProvider } from "../../src/conversation/openai";
import type {
  ConversationProvider,
  NativeConversationProvider,
} from "../../src/conversation/provider";
import { runCli, runProbe } from "./live-openai";
import {
  PRERECORDED_PCM_BYTES,
  PRERECORDED_PCM_SAMPLES,
  PRERECORDED_PCM_SHA256,
  prerecordedPcm,
} from "./live-openai.fixture";

const dirs: string[] = [];
afterEach(async () => {
  for (const dir of dirs.splice(0))
    await rm(dir, { recursive: true, force: true });
});

async function input() {
  const dir = await mkdtemp(join(tmpdir(), "kiki-live-probe-test-"));
  dirs.push(dir);
  return { optIn: true, authPath: join(dir, "auth.json") };
}

function fake(
  mode:
    | "success"
    | "error"
    | "hang"
    | "duplicate"
    | "unexpected"
    | "no-cancel-evidence"
    | "wrong-intent"
    | "response-mismatch"
    | "early-audio"
    | "initial-audio-tool"
    | "initial-truncate-failure"
    | "initial-truncate-pending"
    | "generation-no-tool"
    | "output-mismatch"
    | "invalid-audio" = "success",
) {
  let acknowledgeInitial!: (acknowledged: boolean) => void;
  const initialAcknowledgement = new Promise<boolean>((resolve) => {
    acknowledgeInitial = resolve;
  });
  let observe:
    | ((
        kind: "request" | "ack" | "response-create" | "tool-output",
        id?: string,
      ) => void)
    | undefined;
  const calls = {
    connect: 0,
    disconnect: 0,
    append: 0,
    commit: 0,
    cancel: 0,
    reconcile: 0,
    initialReconcile: 0,
    results: 0,
    retired: 0,
    proposals: 0,
    continuationCreates: 0,
    audioEvents: 0,
  };
  let tool!: Parameters<NativeConversationProvider["onNativeToolProposal"]>[0];
  let response!: Parameters<NativeConversationProvider["onNativeResponse"]>[0];
  let generation!: Parameters<
    NativeConversationProvider["onNativeGenerationDone"]
  >[0];
  let audio!: Parameters<NativeConversationProvider["onNativeAudio"]>[0];
  let nativeOutputDone!: Parameters<
    NativeConversationProvider["onNativeOutputDone"]
  >[0];
  let health: (connected: boolean) => void = () => {};
  const native = {
    bindNativeOperation: () => {},
    appendNativeInput: () => {
      calls.append++;
    },
    commitNativeInput: () => {
      calls.commit++;
      observe?.("response-create");
      queueMicrotask(() => {
        void flow();
      });
    },
    discardNativeInput: () => {},
    cancelNativeResponse: async () => {
      calls.cancel++;
      if (mode !== "no-cancel-evidence") observe?.("request", "response-2");
      observe?.("ack", "response-2");
    },
    reconcileNativeHistory: async (
      item: string,
      _index: number,
      played: number,
    ) => {
      assert.equal(played, 0);
      calls.reconcile++;
      if (item === "initial-audio") {
        calls.initialReconcile++;
        if (mode === "initial-truncate-pending") return initialAcknowledgement;
        return mode !== "initial-truncate-failure";
      }
      return true;
    },
    notifyNativeResponseRetired: () => {
      calls.retired++;
    },
    onNativeToolProposal: (callback: typeof tool) => {
      tool = callback;
    },
    onNativeResponse: (callback: typeof response) => {
      response = callback;
    },
    onNativeGenerationDone: (callback: typeof generation) => {
      generation = callback;
    },
    onNativeAudio: (callback: typeof audio) => {
      audio = callback;
    },
    onNativeOutputDone: (callback: typeof nativeOutputDone) => {
      nativeOutputDone = callback;
    },
    onNativeTranscript: () => {},
  } as NativeConversationProvider;
  async function flow() {
    if (
      !response(
        mode === "response-mismatch" ? "Bearer secret operation" : "live-probe",
        "response-1",
      )
    )
      return;
    if (
      mode === "early-audio" ||
      mode === "initial-audio-tool" ||
      mode === "initial-truncate-failure" ||
      mode === "initial-truncate-pending"
    ) {
      calls.audioEvents++;
      assert.equal(
        audio({
          operationId: "live-probe",
          responseId: "response-1",
          itemId: "initial-audio",
          contentIndex: 0,
          startSample: 0,
          pcm: Buffer.alloc(960),
        }),
        true,
      );
      if (mode === "early-audio") {
        generation("live-probe", "response-1", {
          itemId: "initial-audio",
          contentIndex: 0,
          finalSamples: 480,
        });
        return;
      }
    }
    if (mode === "generation-no-tool") {
      generation("live-probe", "response-1");
      return;
    }
    calls.proposals++;
    const first = await tool({
      operationId: "live-probe",
      responseId: "response-1",
      callId: "call-1",
      name: mode === "unexpected" ? "execute_checklist" : "execute_comm",
      arguments: {
        intent:
          mode === "wrong-intent"
            ? "Bearer secret intent"
            : "COMMS.GROUND_POWER_ON",
      },
    });
    if (first) calls.results++;
    if (mode === "duplicate") {
      calls.proposals++;
      const second = await tool({
        operationId: "live-probe",
        responseId: "response-1",
        callId: "call-2",
        name: "execute_comm",
        arguments: { intent: "COMMS.GROUND_POWER_ON" },
      });
      if (second) calls.results++;
    }
    if (!first || mode === "duplicate") return;
    if (
      mode === "initial-audio-tool" ||
      mode === "initial-truncate-failure" ||
      mode === "initial-truncate-pending"
    ) {
      generation("live-probe", "response-1", {
        itemId: "initial-audio",
        contentIndex: 0,
        finalSamples: 480,
      });
      nativeOutputDone("live-probe", "response-1", 480);
      await new Promise<void>((resolve) => setImmediate(resolve));
    } else generation("live-probe", "response-1");
    if (!first.continueResponse || calls.retired !== 1) return;
    observe?.("tool-output", "call-1");
    observe?.("response-create");
    calls.continuationCreates++;
    response("live-probe", "response-2");
    calls.audioEvents++;
    audio({
      operationId: "live-probe",
      responseId:
        mode === "output-mismatch" ? "Bearer secret response" : "response-2",
      itemId: "audio-1",
      contentIndex: 0,
      startSample: 0,
      pcm: Buffer.alloc(mode === "invalid-audio" ? 3 : 960),
    });
  }
  const provider = {
    native,
    configure: () => {},
    connect: async () => {
      calls.connect++;
      if (mode === "error") throw Error("Bearer secret-and-private-path");
      if (mode === "hang") await new Promise<void>(() => {});
    },
    disconnect: async () => {
      calls.disconnect++;
      health(false);
    },
    onHealth: (callback: typeof health) => {
      health = callback;
    },
  } as unknown as ConversationProvider;
  return {
    provider,
    calls,
    acknowledgeInitial,
    setObserve: (callback: typeof observe) => {
      observe = callback;
    },
  };
}

const offline = (f: ReturnType<typeof fake>) => ({
  platform: "darwin",
  createProvider: (
    _path: string,
    observe: (
      kind: "request" | "ack" | "response-create" | "tool-output",
      id?: string,
    ) => void,
  ) => {
    // Match the fake provider's acknowledgement to the probe's observation seam.
    f.setObserve(observe);
    return f.provider;
  },
});

test("invalid admission rejects before factory and credential/network effects", async () => {
  const valid = await input();
  let factories = 0;
  const dependencies = {
    platform: "darwin",
    createProvider: () => {
      factories++;
      return fake().provider;
    },
  };
  assert.equal(
    (await runProbe({ ...valid, optIn: false }, dependencies)).stage,
    "admission",
  );
  assert.equal(
    (await runProbe({ ...valid, optIn: false }, dependencies)).failureReason,
    "admission",
  );
  assert.equal(
    (await runProbe({ ...valid, authPath: "relative.json" }, dependencies))
      .stage,
    "admission",
  );
  assert.equal(factories, 0);
});

test("fixed prerecorded PCM source has approved identity and format", () => {
  const first = prerecordedPcm();
  const second = prerecordedPcm();
  assert.notStrictEqual(first, second);
  assert.equal(
    PRERECORDED_PCM_SHA256,
    "71a6e8155da84683b3bac62ddfc42a7024d3f0a4431f5e27c04bb19facf46558",
  );
  assert.equal(PRERECORDED_PCM_BYTES, 78_080);
  assert.equal(PRERECORDED_PCM_SAMPLES, 39_040);
  assert.equal(first.length, PRERECORDED_PCM_BYTES);
  assert.equal(first.length / 2, PRERECORDED_PCM_SAMPLES);
  assert.equal(first.length % 2, 0);
  assert.notEqual(first.toString("ascii", 0, 4), "RIFF");
  assert.equal(
    createHash("sha256").update(first).digest("hex"),
    PRERECORDED_PCM_SHA256,
  );
  first.fill(0);
  assert.equal(
    createHash("sha256").update(second).digest("hex"),
    PRERECORDED_PCM_SHA256,
  );
});

test("obsolete and extra PCM flags reject before provider creation", async () => {
  const options = await input();
  let factories = 0;
  const dependencies = {
    platform: "darwin",
    createProvider: () => {
      factories++;
      return fake().provider;
    },
  };
  for (const flags of [
    [
      "--live-openai",
      "--auth-path",
      options.authPath,
      "--pcm-path",
      "/tmp/old.pcm",
    ],
    ["--live-openai", "--auth-path", options.authPath, "--extra", "value"],
  ]) {
    const report = await runCli(flags, dependencies);
    assert.equal(report.outcome, "fail");
    assert.equal(report.stage, "admission");
    assert.equal(report.disconnected, false);
  }
  assert.equal(factories, 0);
});

test("importing the probe entry file starts no credential or network work", () => {
  const child = spawnSync(
    process.execPath,
    [
      "-r",
      "ts-node/register",
      "-e",
      "const https=require('node:https'); https.request=()=>{throw Error('NETWORK')}; const fs=require('node:fs/promises'); fs.open=()=>{throw Error('SOURCE')}; require('./tests/sim/live-openai.ts')",
    ],
    {
      cwd: join(__dirname, "../.."),
      encoding: "utf8",
      timeout: 3_000,
      env: {
        ...process.env,
        RIO_CODEX_AUTH_PATH: "/missing/private/source.json",
      },
    },
  );
  assert.equal(child.error, undefined);
  assert.equal(child.status, 0, child.stderr);
  assert.equal(child.stdout, "");
});

test("one tool result continues to counted audio, then cancels and reconciles at zero playback", async () => {
  const f = fake();
  const report = await runProbe(await input(), {
    ...offline(f),
  });
  assert.equal(report.outcome, "pass");
  assert.equal(report.failureReason, undefined);
  assert.equal(report.stage, "disconnect");
  assert.deepEqual(
    [
      report.toolCount,
      report.audioSamples,
      report.continued,
      report.cancelled,
      report.reconciled,
      report.disconnected,
    ],
    [1, 480, true, true, true, true],
  );
  assert.deepEqual(
    [
      f.calls.connect,
      f.calls.commit,
      f.calls.cancel,
      f.calls.reconcile,
      f.calls.disconnect,
      f.calls.results,
      f.calls.retired,
    ],
    [1, 1, 1, 1, 1, 1, 1],
  );
  assert.equal(f.calls.append, 82); // 81 full frames and one even-byte tail
});

test("missing cancel-request evidence fails after audio without reconciling", async () => {
  const f = fake("no-cancel-evidence");
  const report = await runProbe(await input(), offline(f));
  assert.equal(report.outcome, "fail");
  assert.equal(report.failureReason, "operation_failure");
  assert.equal(report.stage, "cancel");
  assert.equal(report.audioSamples > 0, true);
  assert.equal(f.calls.cancel, 1);
  assert.equal(report.cancelled, false);
  assert.equal(report.reconciled, false);
  assert.equal(f.calls.reconcile, 0);
  assert.equal(f.calls.disconnect, 1);
});

test("CLI signal aborts a stalled operation and removes handlers", async () => {
  const options = await input();
  const emitter = new EventEmitter();
  const f = fake("hang");
  const pending = runCli(
    ["--live-openai", "--auth-path", options.authPath],
    { platform: "darwin", createProvider: () => f.provider },
    emitter,
  );
  setTimeout(() => emitter.emit("SIGTERM"), 5);
  const report = await pending;
  assert.equal(report.outcome, "fail");
  assert.equal(report.failureReason, "signal");
  assert.equal(report.stage, "connect");
  assert.equal(report.disconnected, true);
  assert.equal(f.calls.disconnect, 1);
  assert.equal(emitter.listenerCount("SIGINT"), 0);
  assert.equal(emitter.listenerCount("SIGTERM"), 0);
});

test("secret-bearing connect errors are fixed and cleanup runs", async () => {
  const f = fake("error");
  const report = await runProbe(await input(), {
    platform: "darwin",
    createProvider: () => f.provider,
  });
  assert.equal(report.outcome, "fail");
  assert.equal(report.stage, "connect");
  assert.equal(JSON.stringify(report).includes("secret"), false);
  assert.equal(report.failureReason, "operation_failure");
  assert.equal(f.calls.disconnect, 1);
});

test("deadline and signal each disconnect a stalled connect", async () => {
  for (const signalCase of [false, true]) {
    const f = fake("hang");
    const controller = new AbortController();
    if (signalCase) setTimeout(() => controller.abort(), 5);
    const report = await runProbe(await input(), {
      platform: "darwin",
      createProvider: () => f.provider,
      deadlineMs: 15,
      signal: controller.signal,
    });
    assert.equal(report.outcome, "fail");
    assert.equal(report.failureReason, signalCase ? "signal" : "deadline");
    assert.equal(report.stage, "connect");
    assert.equal(f.calls.disconnect, 1);
  }
});

test("initial audio is separate from continuation and requires a tool", async () => {
  const valid = fake("initial-audio-tool");
  const report = await runProbe(await input(), offline(valid));
  assert.equal(report.outcome, "pass");
  assert.equal(report.initialAudioSamples, 480);
  assert.equal(report.initialReconciled, true);
  assert.equal(report.audioSamples, 480);
  assert.equal(valid.calls.initialReconcile, 1);
  assert.equal(valid.calls.cancel, 1);

  const missing = fake("early-audio");
  const missingReport = await runProbe(await input(), offline(missing));
  assert.equal(missingReport.outcome, "fail");
  assert.equal(missingReport.failureReason, "generation_without_tool");
  assert.equal(missingReport.initialAudioSamples, 480);
  assert.equal(missingReport.audioSamples, 0);
  assert.equal(missing.calls.cancel, 0);

  const unacknowledged = fake("initial-truncate-failure");
  const failedReport = await runProbe(await input(), offline(unacknowledged));
  assert.equal(failedReport.outcome, "fail");
  assert.equal(failedReport.initialReconciled, false);
  assert.equal(unacknowledged.calls.continuationCreates, 0);
});

test("late initial truncate acknowledgement cannot retire after deadline or signal", async () => {
  for (const signalCase of [false, true]) {
    const f = fake("initial-truncate-pending");
    const controller = new AbortController();
    const options = await input();
    if (signalCase) setTimeout(() => controller.abort(), 15);
    const report = await runProbe(options, {
      ...offline(f),
      deadlineMs: 30,
      signal: controller.signal,
    });
    assert.equal(report.failureReason, signalCase ? "signal" : "deadline");
    assert.equal(f.calls.initialReconcile, 1);
    assert.equal(report.initialReconciled, false);
    assert.equal(report.audioSamples, 0);
    assert.equal(report.disconnected, true);
    f.acknowledgeInitial(true);
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(f.calls.retired, 0);
    assert.equal(f.calls.continuationCreates, 0);
    assert.equal(report.initialReconciled, false);
  }
});

test("fixed local reasons reflect the first rejected callback boundary", async () => {
  for (const [mode, reason] of [
    ["unexpected", "tool_name"],
    ["wrong-intent", "tool_intent"],
    ["response-mismatch", "response_correlation"],
    ["generation-no-tool", "generation_without_tool"],
    ["output-mismatch", "output_correlation"],
    ["invalid-audio", "invalid_audio"],
  ] as const) {
    const f = fake(mode);
    const report = await runProbe(await input(), offline(f));
    assert.equal(report.outcome, "fail");
    assert.equal(report.failureReason, reason);
    assert.equal(report.disconnected, true);
    assert.equal(JSON.stringify(report).includes("Bearer secret"), false);
    if (mode === "unexpected" || mode === "wrong-intent") {
      assert.equal(f.calls.proposals, 1);
      assert.equal(report.toolCount, 0);
    }
  }
});

test("duplicate and unexpected tool proposals never earn another continuation", async () => {
  for (const mode of ["duplicate", "unexpected"] as const) {
    const f = fake(mode);
    const report = await runProbe(await input(), offline(f));
    assert.equal(report.outcome, "fail");
    assert.equal(report.stage, mode === "duplicate" ? "continuation" : "tool");
    assert.equal(report.toolCount, mode === "duplicate" ? 1 : 0);
    assert.equal(f.calls.proposals, mode === "duplicate" ? 2 : 1);
    assert.equal(f.calls.results, mode === "duplicate" ? 1 : 0);
    assert.equal(f.calls.continuationCreates, 0);
    assert.equal(f.calls.connect, 1);
    assert.equal(f.calls.commit, 1);
    assert.equal(f.calls.disconnect, 1);
  }
});

test("production adapter requires correlated tool continuation and cancellation", {
  skip: process.platform !== "darwin",
}, async () => {
  for (const scenario of [
    "completed",
    "valid",
    "unsolicited",
    "provider-error",
    "socket-error",
    "socket-close",
    "initial-gen-first",
    "initial-drain-first",
    "initial-audio-first",
    "initial-only",
    "initial-no-second-audio",
    "initial-truncate-failure",
  ] as const) {
    const completeBeforeAudio = scenario === "completed";
    const options = await input();
    const privateDir = await mkdtemp(
      join(realpathSync(tmpdir()), "kiki-probe-auth-"),
    );
    dirs.push(privateDir);
    await chmod(privateDir, 0o700);
    options.authPath = join(privateDir, "auth.json");
    await writeFile(
      options.authPath,
      JSON.stringify({ tokens: { access_token: "fake-access" } }),
      { mode: 0o600 },
    );
    let cancelRequests = 0;
    let truncates = 0;
    let toolOutputs = 0;
    let responseCreates = 0;
    let retiredAfterInitialAck = false;
    let initialAcked = false;
    let initialDeliveredSamples = 0;
    let initialGenerationSeen = false;
    let initialDrainSeen = false;
    const report = await runProbe(options, {
      platform: "darwin",
      deadlineMs: 2_000,
      createProvider: (path, observe) => {
        const socket = new EventEmitter() as EventEmitter & {
          readyState: number;
          bufferedAmount: number;
          send: (data: string, callback?: (error?: Error) => void) => void;
          terminate: () => void;
        };
        socket.readyState = WebSocket.OPEN;
        socket.bufferedAmount = 0;
        socket.terminate = () => {
          socket.readyState = WebSocket.CLOSED;
          socket.emit("close");
        };
        socket.on("message", (raw: Buffer) => {
          const event = JSON.parse(raw.toString()) as {
            type?: string;
            item?: { type?: string; status?: string };
            response?: { id?: string; status?: string };
          };
          if (event.type === "error") observe("provider-error");
          if (event.type === "response.created") observe("response-created");
          if (
            event.type === "response.output_item.done" &&
            event.item?.type === "function_call" &&
            event.item.status === "completed"
          )
            observe("completed-tool-item");
          if (
            event.type === "response.output_audio.delta" ||
            event.type === "response.audio.delta"
          )
            observe("audio-delta");
          if (event.type === "response.done")
            observe("response-done", event.response?.status);
          if (
            event.type === "response.done" &&
            event.response?.status === "cancelled" &&
            event.response.id
          )
            observe("ack", event.response.id);
        });
        socket.on("error", () => observe("socket-error"));
        socket.on("close", () => observe("socket-close"));
        const emit = (message: object) =>
          socket.emit("message", Buffer.from(JSON.stringify(message)));
        let responses = 0;
        socket.send = (data, callback) => {
          const message = JSON.parse(data) as {
            type: string;
            response_id?: string;
            session?: object;
            item?: { type?: string; call_id?: string };
          };
          callback?.();
          if (
            message.type === "conversation.item.create" &&
            message.item?.type === "function_call_output"
          ) {
            if (scenario.startsWith("initial-"))
              assert.equal(initialAcked, true);
            toolOutputs++;
            observe("tool-output", message.item.call_id);
          }
          if (message.type === "session.update")
            queueMicrotask(() =>
              emit({ type: "session.updated", session: message.session }),
            );
          if (message.type === "response.create") {
            responseCreates++;
            observe("response-create");
            responses++;
            if (responses === 1)
              queueMicrotask(() => {
                if (scenario === "provider-error") {
                  emit({
                    type: "error",
                    error: { message: "Bearer secret provider message" },
                  });
                  return;
                }
                if (scenario === "socket-error") {
                  socket.emit("error", Error("Bearer secret socket error"));
                  return;
                }
                if (scenario === "socket-close") {
                  socket.emit("close");
                  return;
                }
                emit({ type: "response.created", response: { id: "r1" } });
                const item = {
                  id: "tool-item",
                  type: "function_call",
                  status: "completed",
                  call_id: "call-1",
                  name: "execute_comm",
                  arguments: '{"intent":"COMMS.GROUND_POWER_ON"}',
                };
                if (
                  scenario !== "initial-only" &&
                  scenario !== "initial-audio-first"
                )
                  emit({
                    type: "response.output_item.done",
                    response_id: "r1",
                    item,
                  });
                if (scenario === "unsolicited") {
                  emit({ type: "response.created", response: { id: "r2" } });
                  emit({
                    type: "response.output_audio.delta",
                    response_id: "r2",
                    item_id: "audio-item",
                    content_index: 0,
                    delta: Buffer.alloc(960).toString("base64"),
                  });
                  return;
                }
                if (scenario.startsWith("initial-")) {
                  emit({
                    type: "response.output_audio.delta",
                    response_id: "r1",
                    item_id: "initial-item",
                    content_index: 0,
                    delta: Buffer.alloc(960).toString("base64"),
                  });
                  const initialDone = () =>
                    emit({
                      type: "response.output_audio.done",
                      response_id: "r1",
                      item_id: "initial-item",
                      content_index: 0,
                    });
                  const generationDone = () =>
                    emit({
                      type: "response.done",
                      response: {
                        id: "r1",
                        status: "completed",
                        output:
                          scenario === "initial-only"
                            ? [
                                {
                                  id: "initial-item",
                                  type: "message",
                                  role: "assistant",
                                  status: "completed",
                                  content: [
                                    { type: "output_audio", transcript: "" },
                                  ],
                                },
                              ]
                            : [
                                item,
                                {
                                  id: "initial-item",
                                  type: "message",
                                  role: "assistant",
                                  status: "completed",
                                  content: [
                                    { type: "output_audio", transcript: "" },
                                  ],
                                },
                              ],
                      },
                    });
                  if (scenario === "initial-drain-first") {
                    initialDone();
                    setTimeout(generationDone, 60);
                  } else if (scenario === "initial-audio-first") {
                    setTimeout(() => {
                      emit({
                        type: "response.output_item.done",
                        response_id: "r1",
                        item,
                      });
                      generationDone();
                      initialDone();
                    }, 60);
                  } else {
                    generationDone();
                    initialDone();
                  }
                } else
                  emit({
                    type: "response.done",
                    response: { id: "r1", status: "completed", output: [item] },
                  });
              });
            if (responses === 2)
              queueMicrotask(() => {
                if (scenario.startsWith("initial-"))
                  retiredAfterInitialAck = initialAcked;
                emit({ type: "response.created", response: { id: "r2" } });
                if (scenario === "initial-no-second-audio") return;
                emit({
                  type: "response.output_audio.delta",
                  response_id: "r2",
                  item_id: "audio-item",
                  content_index: 0,
                  delta: Buffer.alloc(960).toString("base64"),
                });
                if (completeBeforeAudio) {
                  emit({
                    type: "response.output_audio.done",
                    response_id: "r2",
                    item_id: "audio-item",
                    content_index: 0,
                  });
                  emit({
                    type: "response.done",
                    response: {
                      id: "r2",
                      status: "completed",
                      output: [
                        {
                          id: "audio-item",
                          type: "message",
                          role: "assistant",
                          status: "completed",
                          content: [{ type: "output_audio", transcript: "" }],
                        },
                      ],
                    },
                  });
                }
              });
          }
          if (message.type === "response.cancel") {
            assert.equal(message.response_id, "r2");
            cancelRequests++;
            observe("request", "r2");
            queueMicrotask(() => {
              emit({
                type: "response.done",
                response: {
                  id: "r2",
                  status: "cancelled",
                  output: [
                    {
                      id: "audio-item",
                      type: "message",
                      role: "assistant",
                      content: [{ type: "output_audio", transcript: "" }],
                    },
                  ],
                },
              });
            });
          }
          if (message.type === "conversation.item.truncate") {
            truncates++;
            if ((message as { item_id?: string }).item_id === "initial-item") {
              assert.equal(initialGenerationSeen, true);
              assert.equal(initialDrainSeen, true);
              assert.equal(initialDeliveredSamples, 480);
              assert.equal(toolOutputs, 0);
              assert.equal(responseCreates, 1);
              if (scenario === "initial-truncate-failure") return;
              queueMicrotask(() => {
                initialAcked = true;
                emit({
                  type: "conversation.item.truncated",
                  item_id: "initial-item",
                  content_index: 0,
                  audio_end_ms: 0,
                });
              });
              return;
            }
            queueMicrotask(() =>
              emit({
                type: "conversation.item.truncated",
                item_id: "audio-item",
                content_index: 0,
                audio_end_ms: 0,
              }),
            );
          }
        };
        const adapter = new OpenAIProvider(path, {
          request: (_url, _options, callback) => {
            const request = new EventEmitter() as EventEmitter & {
              end: (body?: string) => void;
              destroy: () => void;
            };
            request.destroy = () => {};
            request.end = () =>
              queueMicrotask(() => {
                const response = new PassThrough() as PassThrough &
                  IncomingMessage;
                response.statusCode = 200;
                response.headers = {};
                callback(response);
                response.end(
                  JSON.stringify({
                    value: "fake-ephemeral",
                    expires_at: Date.now() / 1000 + 60,
                  }),
                );
              });
            return request as ClientRequest;
          },
          websocket: () => {
            queueMicrotask(() => socket.emit("open"));
            return socket as unknown as WebSocket;
          },
        });
        const registerAudio = adapter.onNativeAudio.bind(adapter);
        adapter.onNativeAudio = (callback) =>
          registerAudio((event) => {
            if (event.responseId === "r1")
              initialDeliveredSamples += event.pcm.length / 2;
            return callback(event);
          });
        const registerTool = adapter.onNativeToolProposal.bind(adapter);
        adapter.onNativeToolProposal = (callback) =>
          registerTool((proposal) => {
            if (scenario === "initial-audio-first")
              assert.equal(initialDeliveredSamples, 480);
            return callback(proposal);
          });
        const registerGeneration = adapter.onNativeGenerationDone.bind(adapter);
        adapter.onNativeGenerationDone = (callback) =>
          registerGeneration((operation, response, output) => {
            if (response === "r1") {
              if (scenario === "initial-gen-first")
                assert.equal(initialDrainSeen, false);
              initialGenerationSeen = true;
            }
            return callback(operation, response, output);
          });
        const registerDrain = adapter.onNativeOutputDone.bind(adapter);
        adapter.onNativeOutputDone = (callback) =>
          registerDrain((operation, response, samples) => {
            if (response === "r1") {
              if (scenario === "initial-drain-first")
                assert.equal(initialGenerationSeen, false);
              initialDrainSeen = true;
            }
            return callback(operation, response, samples);
          });
        return adapter;
      },
    });
    const initialPass =
      scenario === "initial-gen-first" ||
      scenario === "initial-drain-first" ||
      scenario === "initial-audio-first";
    assert.equal(
      report.outcome,
      scenario === "valid" || initialPass ? "pass" : "fail",
      `${scenario}: ${JSON.stringify(report)}`,
    );
    assert.equal(
      report.failureReason,
      scenario === "valid" || initialPass
        ? undefined
        : scenario === "unsolicited"
          ? "wire_order"
          : scenario === "completed"
            ? "operation_failure"
            : scenario === "initial-only"
              ? "generation_without_tool"
              : scenario === "initial-truncate-failure"
                ? "provider_unavailable"
                : scenario === "initial-no-second-audio"
                  ? "deadline"
                  : "provider_unavailable",
    );
    assert.equal(
      report.observed.providerErrors,
      scenario === "provider-error" ? 1 : 0,
    );
    if (scenario === "valid" || scenario === "completed" || initialPass) {
      assert.equal(report.observed.audioDeltas, initialPass ? 2 : 1);
      assert.equal(report.observed.responseDone, 2);
    }
    if (scenario === "provider-error") {
      assert.equal(report.observed.audioDeltas, 0);
      assert.equal(report.observed.responseDone, 0);
    }
    assert.equal(
      report.observed.responseCreated,
      scenario === "provider-error" ||
        scenario === "socket-error" ||
        scenario === "socket-close"
        ? 0
        : scenario === "initial-only" || scenario === "initial-truncate-failure"
          ? 1
          : 2,
    );
    assert.equal(
      report.observed.completedToolItems,
      scenario === "provider-error" ||
        scenario === "socket-error" ||
        scenario === "socket-close" ||
        scenario === "initial-only"
        ? 0
        : 1,
    );
    assert.equal(
      report.observed.terminalStatus,
      scenario === "valid" || initialPass
        ? "cancelled"
        : scenario === "completed" ||
            scenario === "initial-only" ||
            scenario === "initial-truncate-failure" ||
            scenario === "initial-no-second-audio"
          ? "completed"
          : scenario === "provider-error" ||
              scenario === "socket-error" ||
              scenario === "socket-close"
            ? "absent"
            : "absent",
    );
    assert.equal(report.observed.socketError, scenario === "socket-error");
    assert.equal(
      report.observed.socketClose,
      scenario !== "valid" &&
        scenario !== "completed" &&
        scenario !== "initial-no-second-audio" &&
        !initialPass,
    );
    assert.equal(JSON.stringify(report).includes("Bearer secret"), false);
    assert.equal(report.cancelled, scenario === "valid" || initialPass);
    assert.equal(cancelRequests, scenario === "valid" || initialPass ? 1 : 0);
    assert.equal(
      truncates,
      scenario === "valid"
        ? 1
        : initialPass
          ? 2
          : scenario === "initial-truncate-failure" ||
              scenario === "initial-no-second-audio"
            ? 1
            : 0,
    );
    assert.equal(
      toolOutputs,
      scenario === "valid" ||
        scenario === "completed" ||
        initialPass ||
        scenario === "initial-no-second-audio"
        ? 1
        : 0,
    );
    assert.equal(
      responseCreates,
      scenario === "valid" ||
        scenario === "completed" ||
        initialPass ||
        scenario === "initial-no-second-audio"
        ? 2
        : 1,
    );
    if (initialPass) {
      assert.equal(report.initialAudioSamples, 480);
      assert.equal(report.initialReconciled, true);
      assert.equal(report.audioSamples, 480);
      assert.equal(retiredAfterInitialAck, true);
    }
    if (scenario === "initial-no-second-audio") {
      assert.equal(report.initialAudioSamples, 480);
      assert.equal(report.initialReconciled, true);
      assert.equal(report.audioSamples, 0);
      assert.equal(cancelRequests, 0);
      assert.equal(retiredAfterInitialAck, true);
    }
    assert.equal(report.disconnected, true);
  }
});
