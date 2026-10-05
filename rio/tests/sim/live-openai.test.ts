import assert from "node:assert/strict";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, test } from "node:test";
import type {
  ConversationProvider,
  NativeConversationProvider,
} from "../../src/conversation/provider";
import { runProbe } from "./live-openai";

const dirs: string[] = [];
afterEach(async () => {
  for (const dir of dirs.splice(0))
    await rm(dir, { recursive: true, force: true });
});

async function input(bytes = 960) {
  const dir = await mkdtemp(join(tmpdir(), "kiki-live-probe-test-"));
  dirs.push(dir);
  const pcmPath = join(dir, "input.pcm");
  await writeFile(pcmPath, Buffer.alloc(bytes));
  return { optIn: true, authPath: join(dir, "auth.json"), pcmPath };
}

function fake(
  mode: "success" | "error" | "hang" | "duplicate" | "unexpected" = "success",
) {
  const calls = {
    connect: 0,
    disconnect: 0,
    append: 0,
    commit: 0,
    cancel: 0,
    reconcile: 0,
    results: 0,
    retired: 0,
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
      queueMicrotask(() => {
        void flow();
      });
    },
    discardNativeInput: () => {},
    cancelNativeResponse: async () => {
      calls.cancel++;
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
    const first = await tool({
      operationId: "live-probe",
      responseId: "response-1",
      callId: "call-1",
      name: mode === "unexpected" ? "execute_checklist" : "execute_comm",
      arguments: { intent: "COMMS.GROUND_POWER_ON" },
    });
    if (first) calls.results++;
    if (mode === "duplicate") {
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
  return { provider, calls };
}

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
  await writeFile(valid.pcmPath, Buffer.alloc(3));
  assert.equal((await runProbe(valid, dependencies)).stage, "admission");
  assert.equal(factories, 0);
});

test("one tool result continues to counted audio, then cancels and reconciles at zero playback", async () => {
  const f = fake();
  const report = await runProbe(await input(1922), {
    platform: "darwin",
    createProvider: () => f.provider,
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
  assert.equal(f.calls.append, 3); // partial final even-byte frame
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
    const report = await runProbe(await input(), {
      platform: "darwin",
      createProvider: () => f.provider,
    });
    assert.equal(report.outcome, "fail");
    assert.equal(f.calls.results <= 1, true);
    assert.equal(f.calls.disconnect, 1);
  }
});
