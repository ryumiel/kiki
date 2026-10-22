import { realpathSync } from "node:fs";
import { chmod, mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer, request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import WebSocket, { WebSocketServer } from "ws";
import { OpenAILiveTranscription } from "./live-transcription";

const timingLog = vi.hoisted(() => vi.fn());
vi.mock("../logging", () => ({
  createLogger: () => ({ debug: timingLog }),
}));

const cleanup: Array<() => Promise<void>> = [];
afterEach(async () => {
  for (const close of cleanup.splice(0).reverse()) await close();
  vi.restoreAllMocks();
  vi.unstubAllEnvs();
  timingLog.mockReset();
});
const test = it.skipIf(process.platform !== "darwin");
const turn = (utteranceId: number) => ({
  operationId: "op",
  utteranceId,
  authorityEpoch: 1,
});
const speech = () => {
  const pcm = Buffer.alloc(9600);
  for (let i = 0; i < pcm.length; i += 2) pcm.writeInt16LE(1000, i);
  return pcm;
};
async function until(condition: () => boolean) {
  for (let i = 0; i < 200 && !condition(); i++)
    await new Promise((r) => setTimeout(r, 2));
  expect(condition()).toBe(true);
}
async function fixture(ack = true, clear = true) {
  const dir = await mkdtemp(
    join(realpathSync(tmpdir()), "kiki-live-transcribe-"),
  );
  await chmod(dir, 0o700);
  const path = join(dir, "auth.json");
  await writeFile(
    path,
    JSON.stringify({ tokens: { access_token: "fake-access" } }),
    { mode: 0o600 },
  );
  cleanup.push(() => rm(dir, { recursive: true, force: true }));
  const bodies: Array<{
    session: { audio: { input: { transcription: { delay: string } } } };
  }> = [];
  const server = createServer((req, res) => {
    let body = "";
    req.on("data", (chunk) => (body += chunk));
    req.on("end", () => {
      bodies.push(JSON.parse(body));
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          value: "fake-ephemeral",
          expires_at: Date.now() / 1000 + 60,
        }),
      );
    });
  });
  const wss = new WebSocketServer({ noServer: true });
  const sockets: WebSocket[] = [];
  const received: Array<{
    type: string;
    session?: { audio: { input: { transcription: { delay: string } } } };
  }> = [];
  server.on("upgrade", (req, socket, head) =>
    wss.handleUpgrade(req, socket, head, (ws) => wss.emit("connection", ws)),
  );
  wss.on("connection", (ws) => {
    sockets.push(ws);
    ws.on("message", (raw) => {
      const e = JSON.parse(raw.toString());
      received.push(e);
      if (e.type === "session.update" && ack) {
        const effective = structuredClone(e.session);
        delete effective.audio.input.transcription.delay;
        ws.send(
          JSON.stringify({ type: "session.updated", session: effective }),
        );
      }
      if (e.type === "input_audio_buffer.clear" && clear)
        ws.send(JSON.stringify({ type: "input_audio_buffer.cleared" }));
    });
  });
  await new Promise<void>((r) => server.listen(0, "127.0.0.1", r));
  const port = (server.address() as { port: number }).port;
  const live = new OpenAILiveTranscription(path, {
    request: (url, opts, callback) => {
      expect(url).toBe("https://api.openai.com/v1/realtime/client_secrets");
      return request(`http://127.0.0.1:${port}/mint`, opts, callback);
    },
    websocket: (url, protocols, opts) => {
      expect(url).toBe("wss://api.openai.com/v1/realtime?intent=transcription");
      expect(protocols).toEqual([
        "realtime",
        "openai-insecure-api-key.fake-ephemeral",
      ]);
      return new WebSocket(`ws://127.0.0.1:${port}/realtime`, protocols, opts);
    },
  });
  cleanup.push(async () => {
    await live.disconnect();
    for (const ws of sockets) ws.terminate();
    await new Promise<void>((r) => wss.close(() => r()));
    await new Promise<void>((r) => server.close(() => r()));
  });
  const send = (event: object) =>
    sockets[sockets.length - 1]?.send(JSON.stringify(event));
  return {
    live,
    sockets,
    send,
    received,
    bodies,
    setAck: (value: boolean) => {
      ack = value;
    },
  };
}
const delta = (item_id: string, text: string) => ({
  type: "conversation.item.input_audio_transcription.delta",
  item_id,
  delta: text,
});
const completed = (item_id: string, transcript: string) => ({
  type: "conversation.item.input_audio_transcription.completed",
  item_id,
  transcript,
});
const committed = (item_id: string) => ({
  type: "input_audio_buffer.committed",
  item_id,
});

for (const requested of [undefined, "low", "minimal"] as const) {
  test(`snapshots requested transcription delay ${requested ?? "default"} in both session payloads`, async () => {
    vi.stubEnv("RIO_TRAINING_TRANSCRIPTION_DELAY", requested);
    const f = await fixture();
    // Changing configuration after construction cannot split mint and update.
    vi.stubEnv(
      "RIO_TRAINING_TRANSCRIPTION_DELAY",
      requested === "minimal" ? "low" : "minimal",
    );
    await f.live.connect();
    expect(f.bodies[0].session.audio.input.transcription.delay).toBe(
      requested ?? "low",
    );
    expect(
      f.received.find((event) => event.type === "session.update")?.session,
    ).toEqual(f.bodies[0].session);
    // The fixture intentionally omits delay from the server acknowledgement.
    f.live.begin(turn(1), () => {});
    f.live.append(speech());
    const done = f.live.commit(new AbortController().signal);
    f.send(completed("delay", "Navy Fallon Tower"));
    let settled = false;
    void done.then(() => {
      settled = true;
    });
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(settled).toBe(false);
    f.send(committed("delay"));
    expect(await done).toEqual({ text: "Navy Fallon Tower", unclear: false });
    expect(timingLog.mock.calls[0][0]).toMatchObject({
      requestedTranscriptionDelay: requested ?? "low",
      outcome: "success",
    });
  });
}

for (const invalid of ["", "medium", "MINIMAL", "minimal "]) {
  it(`rejects invalid explicit transcription delay ${JSON.stringify(invalid)}`, () => {
    vi.stubEnv("RIO_TRAINING_TRANSCRIPTION_DELAY", invalid);
    expect(() => new OpenAILiveTranscription("unused")).toThrow(
      "INVALID_TRAINING_TRANSCRIPTION_DELAY",
    );
  });
}

test("streams capture partials and correlates out-of-order finals across persistent turns", async () => {
  const f = await fixture();
  await f.live.connect();
  const partials: string[] = [];
  f.live.begin(turn(1), (text) => partials.push(text));
  f.live.append(speech());
  f.send(delta("first", "Navy Fallon"));
  await until(() => partials.length === 1);
  expect(partials).toEqual(["Navy Fallon"]);
  expect(f.received.some((e) => e.type === "input_audio_buffer.commit")).toBe(
    false,
  );
  const done = f.live.commit(new AbortController().signal);
  f.send(completed("first", "Navy Fallon Tower"));
  f.send(committed("first"));
  expect(await done).toEqual({ text: "Navy Fallon Tower", unclear: false });
  f.live.begin(turn(2), (text) => partials.push(text));
  f.live.append(speech());
  f.send(delta("first", "STALE"));
  f.send(completed("first", "STALE"));
  const next = f.live.commit(new AbortController().signal);
  f.send(committed("second"));
  f.send(completed("second", "Gunfighter"));
  expect(await next).toEqual({ text: "Gunfighter", unclear: false });
  expect(partials).not.toContain("STALE");
  expect(timingLog).toHaveBeenCalledTimes(2);
  expect(timingLog.mock.calls[1][0]).toMatchObject({
    ...turn(2),
    outcome: "success",
    partialCount: 0,
    firstPartialReceivedMs: null,
  });
  expect(f.sockets).toHaveLength(1);
  expect(f.received.some((e) => e.type === "response.create")).toBe(false);
  expect(f.bodies[0].session.audio.input.transcription.delay).toBe("low");
});

for (const delay of ["low", "minimal"] as const) {
  test(`abort clears audio and retires transport at requested ${delay} delay`, async () => {
    vi.stubEnv("RIO_TRAINING_TRANSCRIPTION_DELAY", delay);
    const f = await fixture();
    await f.live.connect();
    const controller = new AbortController();
    f.live.begin(turn(1), () => {});
    f.live.append(speech());
    const result = f.live.commit(controller.signal).catch((e) => e.message);
    controller.abort();
    expect(await result).toBe("LIVE_TRANSCRIPTION_FAILED");
    await f.live.discard();
    expect(f.received.some((e) => e.type === "input_audio_buffer.clear")).toBe(
      true,
    );
    vi.stubEnv(
      "RIO_TRAINING_TRANSCRIPTION_DELAY",
      delay === "minimal" ? "low" : "minimal",
    );
    await f.live.connect();
    expect(
      f.bodies.map((body) => body.session.audio.input.transcription.delay),
    ).toEqual([delay, delay]);
    expect(
      f.received
        .filter((event) => event.type === "session.update")
        .map((event) => event.session?.audio.input.transcription.delay),
    ).toEqual([delay, delay]);
    f.live.begin(turn(2), () => {});
    f.live.append(speech());
    const done = f.live.commit(new AbortController().signal);
    f.send(committed("fresh"));
    f.send(completed("fresh", "Fresh transcript"));
    expect(await done).toEqual({ text: "Fresh transcript", unclear: false });
    expect(f.sockets).toHaveLength(2);
  });
}

test("digital silence cannot expose hallucinated partial or final", async () => {
  const f = await fixture();
  await f.live.connect();
  const partials: string[] = [];
  f.live.begin(turn(1), (text) => partials.push(text));
  f.live.append(Buffer.alloc(9600));
  f.send(delta("silence", "Invented clearance"));
  await new Promise((r) => setTimeout(r, 10));
  expect(await f.live.commit(new AbortController().signal)).toEqual({
    text: "",
    unclear: true,
  });
  expect(partials).toEqual([]);
  expect(timingLog).toHaveBeenCalledTimes(1);
  expect(timingLog.mock.calls[0][0]).toMatchObject({
    outcome: "silence",
    commitSendEnqueueMs: null,
    finalReceivedMs: null,
  });
  expect(f.received.some((e) => e.type === "input_audio_buffer.commit")).toBe(
    false,
  );
});

for (const event of [
  delta("bad", "x".repeat(8001)),
  completed("bad", "x".repeat(8001)),
  {
    type: "conversation.item.input_audio_transcription.failed",
    item_id: "bad",
  },
  committed("other"),
]) {
  test(`fails closed on invalid or failed transcription ${event.type}`, async () => {
    const f = await fixture();
    await f.live.connect();
    f.live.begin(turn(1), () => {});
    f.live.append(speech());
    f.send(delta("expected", "Navy"));
    await new Promise((r) => setTimeout(r, 10));
    const result = f.live
      .commit(new AbortController().signal)
      .catch((e) => e.message);
    f.send(event);
    expect(await result).toBe("LIVE_TRANSCRIPTION_FAILED");
    expect(() => f.live.begin(turn(2), () => {})).toThrow(
      "LIVE_TRANSCRIPTION_FAILED",
    );
  });
}

test("bounds captured samples and disconnects pending final", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  expect(() => f.live.append(Buffer.alloc(24_000 * 2 * 60 + 2))).toThrow(
    "LIVE_TRANSCRIPTION_FAILED",
  );
  await f.live.connect();
  f.live.begin(turn(2), () => {});
  f.live.append(speech());
  const result = f.live
    .commit(new AbortController().signal)
    .catch((e) => e.message);
  await f.live.disconnect();
  expect(await result).toBe("LIVE_TRANSCRIPTION_FAILED");
});

test("disconnect aborts setup before session acknowledgment", async () => {
  const f = await fixture(false);
  const connecting = f.live.connect().catch((e) => e.message);
  await until(() => f.received.length > 0);
  await f.live.disconnect();
  expect(await connecting).toBe("LIVE_TRANSCRIPTION_FAILED");
});

test("final deadline fails closed and allows a fresh transport", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const result = f.live
      .commit(new AbortController().signal)
      .catch((e) => e.message);
    await vi.advanceTimersByTimeAsync(10001);
    expect(await result).toBe("LIVE_TRANSCRIPTION_FAILED");
  } finally {
    vi.useRealTimers();
  }
  await f.live.connect();
  expect(f.sockets).toHaveLength(2);
});

test("missing clear acknowledgment retires capture on deadline", async () => {
  const f = await fixture(true, false);
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const result = f.live.discard().catch((e) => e.message);
    await vi.advanceTimersByTimeAsync(2001);
    expect(await result).toBe("LIVE_TRANSCRIPTION_FAILED");
  } finally {
    vi.useRealTimers();
  }
  await f.live.connect();
  expect(f.sockets).toHaveLength(2);
});

test("malformed wire data rejects pending final without leaking server payload", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  const result = f.live
    .commit(new AbortController().signal)
    .catch((e) => e.message);
  f.sockets[0]?.send("{private malformed value");
  expect(await result).toBe("LIVE_TRANSCRIPTION_FAILED");
});

test("rejects a completed transcript before commit so later audio cannot reuse it", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  f.send(completed("premature", "Old incomplete utterance"));
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(() => f.live.append(speech())).toThrow("LIVE_TRANSCRIPTION_FAILED");
  await expect(f.live.commit(new AbortController().signal)).rejects.toThrow(
    "LIVE_TRANSCRIPTION_FAILED",
  );
});

test("discard resolves only when synchronous successor capture is ready", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  await f.live.discard();
  expect(() => f.live.begin(turn(2), () => {})).not.toThrow();
  expect(f.sockets).toHaveLength(2);
});

test("disconnect during discard reconnect rejects queued connect without resurrection", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  f.setAck(false);
  const discarded = f.live.discard().catch((e) => e.message);
  const queued = f.live.connect().catch((e) => e.message);
  await until(() => f.sockets.length === 2);
  await f.live.disconnect();
  expect(await discarded).toBe("LIVE_TRANSCRIPTION_FAILED");
  expect(await queued).toBe("LIVE_TRANSCRIPTION_FAILED");
  expect(() => f.live.begin(turn(2), () => {})).toThrow(
    "LIVE_TRANSCRIPTION_FAILED",
  );
  await new Promise((r) => setTimeout(r, 20));
  expect(f.sockets).toHaveLength(2);
});

for (const capture of [false, true]) {
  test(`unexpected connection loss reports unhealthy during ${capture ? "capture" : "idle"}`, async () => {
    const f = await fixture();
    const health: boolean[] = [];
    f.live.onHealth((ready) => health.push(ready));
    await f.live.connect();
    if (capture) {
      f.live.begin(turn(1), () => {});
      f.live.append(speech());
    }
    f.sockets[0]?.close();
    await until(() => health.includes(false));
    expect(health).toEqual([true, false]);
    expect(() => f.live.begin(turn(2), () => {})).toThrow(
      "LIVE_TRANSCRIPTION_FAILED",
    );
  });
}

test("intentional replacement and disconnect do not report unexpected health loss", async () => {
  const f = await fixture();
  const health: boolean[] = [];
  f.live.onHealth((ready) => health.push(ready));
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  await f.live.discard();
  await f.live.disconnect();
  expect(health).toEqual([true, true]);
});

test("throwing health observer cannot interrupt failure cleanup", async () => {
  const f = await fixture();
  f.live.onHealth(() => {
    throw new Error("observer failure");
  });
  await f.live.connect();
  f.live.begin(turn(1), () => {});
  f.live.append(speech());
  const result = f.live
    .commit(new AbortController().signal)
    .catch((e) => e.message);
  f.sockets[0]?.close();
  expect(await result).toBe("LIVE_TRANSCRIPTION_FAILED");
  await f.live.disconnect();
});

test("summarizes a monotonic turn timeline without learner content", async () => {
  const f = await fixture();
  await f.live.connect();
  let now = 1000;
  vi.spyOn(performance, "now").mockImplementation(() => now);
  const partials: string[] = [];
  f.live.begin(turn(81), (text) => partials.push(text));
  now = 1010;
  f.live.append(speech());
  await until(() =>
    f.received.some((e) => e.type === "input_audio_buffer.append"),
  );
  now = 1020;
  f.send(delta("timed", "PRIVATE PILOT WORDS"));
  await until(() => partials.length === 1);
  now = 1040;
  f.live.append(speech());
  now = 1050;
  const done = f.live.commit(new AbortController().signal);
  now = 1070;
  f.send(completed("timed", "PRIVATE FINAL WORDS"));
  // Final arrival and commit acknowledgement are independent transport events.
  await new Promise((resolve) => setTimeout(resolve, 10));
  expect(timingLog).not.toHaveBeenCalled();
  now = 1080;
  f.send(committed("timed"));
  await done;
  expect(timingLog).toHaveBeenCalledTimes(1);
  expect(timingLog.mock.calls[0][0]).toMatchObject({
    ...turn(81),
    outcome: "success",
    beganMonotonicMs: 1000,
    settledMonotonicMs: 1080,
    durationMs: 80,
    audioDurationMs: 400,
    appendCount: 2,
    sendCount: 2,
    partialCount: 1,
    firstAppendMs: 10,
    lastAppendMs: 40,
    firstSendEnqueueMs: 10,
    lastSendEnqueueMs: 40,
    firstPartialReceivedMs: 20,
    lastPartialReceivedMs: 20,
    commitSendEnqueueMs: 50,
    finalReceivedMs: 70,
    commitAckReceivedMs: 80,
    settledMs: 80,
  });
  expect(JSON.stringify(timingLog.mock.calls)).not.toMatch(
    /PRIVATE|PILOT|fake-access|fake-ephemeral/,
  );
});

test("cancellation logs once and isolates the successor timeline", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(82), () => {});
  f.live.append(speech());
  const abort = new AbortController();
  const failed = f.live.commit(abort.signal).catch(() => {});
  abort.abort();
  await failed;
  await f.live.discard();
  expect(timingLog.mock.calls[0][0]).toMatchObject({
    ...turn(82),
    outcome: "cancelled",
    finalReceivedMs: null,
  });
  f.live.begin(turn(83), () => {});
  f.live.append(speech());
  const done = f.live.commit(new AbortController().signal);
  f.send(committed("successor"));
  f.send(completed("successor", "fresh"));
  await done;
  expect(timingLog).toHaveBeenCalledTimes(2);
  expect(timingLog.mock.calls[1][0]).toMatchObject({
    ...turn(83),
    outcome: "success",
    partialCount: 0,
    firstPartialReceivedMs: null,
    lastPartialReceivedMs: null,
  });
});

test("logger exceptions cannot interrupt success or cancellation settlement", async () => {
  const f = await fixture();
  await f.live.connect();
  timingLog.mockImplementation(() => {
    throw new Error("observer failed");
  });
  f.live.begin(turn(84), () => {});
  f.live.append(speech());
  const done = f.live.commit(new AbortController().signal);
  f.send(committed("logger"));
  f.send(completed("logger", "still succeeds"));
  expect(await done).toEqual({ text: "still succeeds", unclear: false });
  f.live.begin(turn(85), () => {});
  f.live.append(speech());
  const abort = new AbortController();
  const failed = f.live.commit(abort.signal).catch((e) => e.message);
  abort.abort();
  expect(await failed).toBe("LIVE_TRANSCRIPTION_FAILED");
  await f.live.discard();
  expect(timingLog).toHaveBeenCalledTimes(2);
});

test("transport failure emits one terminal summary with missing stages explicit", async () => {
  const f = await fixture();
  await f.live.connect();
  f.live.begin(turn(86), () => {});
  f.live.append(speech());
  const done = f.live
    .commit(new AbortController().signal)
    .catch((e) => e.message);
  f.send({ type: "error", error: { message: "PRIVATE TRANSPORT DETAIL" } });
  expect(await done).toBe("LIVE_TRANSCRIPTION_FAILED");
  expect(timingLog).toHaveBeenCalledTimes(1);
  expect(timingLog.mock.calls[0][0]).toMatchObject({
    ...turn(86),
    outcome: "failure",
    finalReceivedMs: null,
    firstPartialReceivedMs: null,
    commitAckReceivedMs: null,
  });
  expect(JSON.stringify(timingLog.mock.calls)).not.toContain("PRIVATE");
});
