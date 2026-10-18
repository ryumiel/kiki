import { afterEach, expect, it, vi } from "vitest";
import { RealtimeTrainingRenderer } from "./training-renderer";

afterEach(() => vi.useRealTimers());
function fixture() {
  const sent: Array<Record<string, unknown>> = [];
  const renderer = new RealtimeTrainingRenderer((event) => sent.push(event));
  const controller = new AbortController();
  const text =
    "Gunfighter One One, heading zero four zero, frequency three six zero point two.";
  const result = renderer.render(text, false, controller.signal);
  const token = (sent[0].response as { metadata: { training_speech: string } })
    .metadata.training_speech;
  const created = () =>
    renderer.handle({
      type: "response.created",
      response: { id: "speech", metadata: { training_speech: token } },
    });
  const pcm = Buffer.alloc(960, 1);
  const delta = () =>
    renderer.handle({
      type: "response.output_audio.delta",
      response_id: "speech",
      item_id: "item",
      content_index: 0,
      delta: pcm.toString("base64"),
    });
  const audioDone = () =>
    renderer.handle({
      type: "response.output_audio.done",
      response_id: "speech",
      item_id: "item",
      content_index: 0,
    });
  const terminal = (transcript = text) => ({
    type: "response.done",
    response: {
      id: "speech",
      status: "completed",
      metadata: { training_speech: token },
      audio: {
        output: { format: { type: "audio/pcm", rate: 24000 }, voice: "marin" },
      },
      output: [
        {
          id: "item",
          type: "message",
          role: "assistant",
          status: "completed",
          content: [{ type: "output_audio", transcript }],
        },
      ],
    },
  });
  return {
    renderer,
    sent,
    controller,
    text,
    result,
    created,
    delta,
    audioDone,
    terminal,
    pcm,
  };
}
it("quarantines audio until approved terminal transcript and complete PCM arrive", async () => {
  const f = fixture();
  let resolved = false;
  void f.result.then(() => {
    resolved = true;
  });
  expect(f.sent[0]).toMatchObject({
    type: "response.create",
    response: {
      conversation: "none",
      input: [],
      tools: [],
      tool_choice: "none",
      output_modalities: ["audio"],
    },
  });
  expect(
    f.renderer.handle({
      type: "response.created",
      response: {
        id: "hostile",
        metadata: { training_speech: "unassociated" },
      },
    }),
  ).toBe(false);
  f.created();
  f.delta();
  f.audioDone();
  await Promise.resolve();
  expect(resolved).toBe(false);
  f.renderer.handle(f.terminal("Gunfighter 11, heading 040, frequency 360.2."));
  await expect(f.result).resolves.toEqual(f.pcm);
  f.controller.abort();
  expect(f.sent).toHaveLength(1);
});
it.each([
  "changed verdict",
  "changed heading",
  "empty PCM",
  "unfinished PCM",
  "wrong rate",
  "wrong item",
  "tool output",
  "failed response",
  "oversized PCM",
  "malformed base64",
])("rejects %s without authorizing audio", async (kind) => {
  const f = fixture();
  const rejected = expect(f.result).rejects.toThrow();
  f.created();
  if (kind === "oversized PCM" || kind === "malformed base64") {
    f.renderer.handle({
      type: "response.output_audio.delta",
      response_id: "speech",
      item_id: "item",
      content_index: 0,
      delta:
        kind === "oversized PCM"
          ? Buffer.alloc(2_880_002).toString("base64")
          : "bad===",
    });
  } else {
    if (kind !== "empty PCM") f.delta();
    if (kind !== "unfinished PCM") f.audioDone();
    const event = f.terminal();
    if (kind === "changed verdict")
      event.response.output[0].content[0].transcript =
        "Readback correct. Drill complete.";
    if (kind === "changed heading")
      event.response.output[0].content[0].transcript = f.text.replace(
        "zero four zero",
        "zero five zero",
      );
    if (kind === "wrong rate") event.response.audio.output.format.rate = 48000;
    if (kind === "wrong item") event.response.output[0].id = "different";
    if (kind === "tool output") event.response.output[0].type = "function_call";
    if (kind === "failed response") event.response.status = "failed";
    f.renderer.handle(event);
  }
  await rejected;
  expect(f.sent.at(-1)).toMatchObject({
    type: "response.cancel",
    response_id: "speech",
  });
});
it("cancels only provider IDs, rejects late audio, and can render a fresh response", async () => {
  const f = fixture();
  const rejected = expect(f.result).rejects.toThrow();
  f.created();
  f.delta();
  f.controller.abort();
  await rejected;
  expect(f.sent.at(-1)).toMatchObject({
    type: "response.cancel",
    response_id: "speech",
  });
  expect(f.renderer.handle(f.terminal())).toBe(false);
  const next = f.renderer.render(
    "Say again.",
    true,
    new AbortController().signal,
  );
  const nextRejected = expect(next).rejects.toThrow();
  expect(f.sent.at(-1)).toMatchObject({
    response: { instructions: expect.stringContaining("Speak slowly") },
  });
  f.renderer.stop();
  await nextRejected;
});
it("cancels a response created after pre-audio abort and bounds synthesis time", async () => {
  vi.useFakeTimers();
  const f = fixture();
  const rejected = expect(f.result).rejects.toThrow();
  f.controller.abort();
  await rejected;
  f.created();
  expect(f.sent.at(-1)).toMatchObject({
    type: "response.cancel",
    response_id: "speech",
  });
  const result = f.renderer.render(
    "Say again.",
    false,
    new AbortController().signal,
  );
  const expired = expect(result).rejects.toThrow();
  await vi.advanceTimersByTimeAsync(20_000);
  await expired;
  f.renderer.stop();
});
