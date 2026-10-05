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
    | "no-cancel-evidence" = "success",
) {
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
    results: 0,
    retired: 0,
    proposals: 0,
    continuationCreates: 0,
  };
  let tool!: Parameters<NativeConversationProvider["onNativeToolProposal"]>[0];
  let response!: Parameters<NativeConversationProvider["onNativeResponse"]>[0];
  let generation!: Parameters<
    NativeConversationProvider["onNativeGenerationDone"]
  >[0];
  let audio!: Parameters<NativeConversationProvider["onNativeAudio"]>[0];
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
      _item: string,
      _index: number,
      played: number,
    ) => {
      assert.equal(played, 0);
      calls.reconcile++;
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
    onNativeOutputDone: () => {},
    onNativeTranscript: () => {},
  } as NativeConversationProvider;
  async function flow() {
    response("live-probe", "response-1");
    calls.proposals++;
    const first = await tool({
      operationId: "live-probe",
      responseId: "response-1",
      callId: "call-1",
      name: mode === "unexpected" ? "execute_checklist" : "execute_comm",
      arguments: { intent: "COMMS.GROUND_POWER_ON" },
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
    generation("live-probe", "response-1");
    if (!first.continueResponse || calls.retired !== 1) return;
    observe?.("tool-output", "call-1");
    observe?.("response-create");
    calls.continuationCreates++;
    response("live-probe", "response-2");
    audio({
      operationId: "live-probe",
      responseId: "response-2",
      itemId: "audio-1",
      contentIndex: 0,
      startSample: 0,
      pcm: Buffer.alloc(960),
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
    },
    onHealth: () => {},
  } as unknown as ConversationProvider;
  return {
    provider,
    calls,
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
    assert.equal(report.stage, "connect");
    assert.equal(f.calls.disconnect, 1);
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
  for (const scenario of ["completed", "valid", "unsolicited"] as const) {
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
        };
        socket.on("message", (raw: Buffer) => {
          const event = JSON.parse(raw.toString()) as {
            type?: string;
            response?: { id?: string; status?: string };
          };
          if (
            event.type === "response.done" &&
            event.response?.status === "cancelled" &&
            event.response.id
          )
            observe("ack", event.response.id);
        });
        const emit = (message: object) =>
          socket.emit("message", Buffer.from(JSON.stringify(message)));
        let responses = 0;
        socket.send = (data, callback) => {
          const message = JSON.parse(data) as {
            type: string;
            session?: object;
            item?: { type?: string; call_id?: string };
          };
          callback?.();
          if (
            message.type === "conversation.item.create" &&
            message.item?.type === "function_call_output"
          ) {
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
                emit({ type: "response.created", response: { id: "r1" } });
                const item = {
                  id: "tool-item",
                  type: "function_call",
                  status: "completed",
                  call_id: "call-1",
                  name: "execute_comm",
                  arguments: '{"intent":"COMMS.GROUND_POWER_ON"}',
                };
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
                emit({
                  type: "response.done",
                  response: { id: "r1", status: "completed", output: [item] },
                });
              });
            if (responses === 2)
              queueMicrotask(() => {
                emit({ type: "response.created", response: { id: "r2" } });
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
        return new OpenAIProvider(path, {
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
      },
    });
    assert.equal(report.outcome, scenario === "valid" ? "pass" : "fail");
    assert.equal(report.cancelled, scenario === "valid");
    assert.equal(cancelRequests, scenario === "valid" ? 1 : 0);
    assert.equal(truncates, scenario === "valid" ? 1 : 0);
    assert.equal(toolOutputs, scenario === "unsolicited" ? 0 : 1);
    assert.equal(responseCreates, scenario === "unsolicited" ? 1 : 2);
    assert.equal(report.disconnected, true);
  }
});
