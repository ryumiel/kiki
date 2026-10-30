import { expect, it, vi } from "vitest";
import { ConversationSession } from "./session";
import { createDeterministicTrainingFixture } from "./training-fixture";

it("acknowledges measured current-turn playback and clears it for another turn and End", async () => {
  const fixture = createDeterministicTrainingFixture();
  const done = vi.fn();
  const session = new ConversationSession(
    { sendToolRequest: vi.fn() },
    { nativeAudio: () => true, nativeOutputDone: done },
    10000,
    "training",
  );
  try {
    const op = await session.startNative(fixture.provider, true);
    if (!op) throw new Error("fixture operation was not admitted");
    fixture.setTurn("Begin", {
      action: "brief",
      speaker: "instructor",
      context: "",
      dialogue: "",
      slow: false,
    });
    expect(session.nativePress(op, 1)).toBe(true);
    expect(session.nativeInput(op, 1, 0, Buffer.alloc(960, 1))).toBe(true);
    expect(session.nativeRelease(op, 1, 480)).toBe(true);
    await vi.waitFor(() =>
      expect(fixture.instructor.lastNativeTurn).toMatchObject({
        operationId: op,
        utteranceId: 1,
      }),
    );
    const response = "brief-response";
    expect(fixture.instructor.emitNativeResponse(op, response)).toBe(true);
    expect(
      fixture.instructor.emitNativeAudio(
        op,
        response,
        response,
        0,
        0,
        Buffer.alloc(1920, 1),
      ),
    ).toBe(true);
    expect(
      fixture.instructor.emitNativeGenerationDone(op, response, {
        itemId: response,
        contentIndex: 0,
        finalSamples: 960,
      }),
    ).toBe(true);
    expect(fixture.instructor.emitNativeOutputDone(op, response, 960)).toBe(
      true,
    );
    expect(fixture.playbackTurn).toBeNull();
    const outputId = done.mock.calls[0][1];
    expect(session.nativePlayback(op, outputId, 480, "playing")).toBe(true);
    expect(fixture.playbackTurn).toBeNull();
    expect(session.nativePlayback(op, outputId, 960, "complete")).toBe(true);
    expect(fixture.playbackTurn).toEqual(fixture.currentTurn);
    const observed = fixture.playbackTurn;
    if (!observed) throw new Error("fixture playback was not acknowledged");
    observed.utteranceId = 999;
    expect(fixture.playbackTurn?.utteranceId).toBe(1);
    expect(session.nativeOperationId()).toBe(op);
    fixture.setTurn("Review", {
      action: "instructor",
      speaker: "instructor",
      context: "",
      dialogue: "",
      slow: false,
    });
    expect(session.nativePress(op, 2)).toBe(true);
    expect(fixture.playbackTurn).toBeNull();
    await session.endNative(op);
    expect(fixture.playbackTurn).toBeNull();
    expect(session.nativeOperationId()).toBeNull();
    expect(await session.startNative(fixture.provider, true)).toBeTruthy();
    expect(fixture.playbackTurn).toBeNull();
  } finally {
    await session.close();
  }
});
