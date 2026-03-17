import { beforeEach, describe, expect, it } from "vitest";
import {
  type LogMessage,
  resetMsgIdCounter,
  type TranscriptPayload,
  updateTranscriptMessages,
} from "../lib/transcript-dedup";

function makeEvent(
  overrides: Partial<TranscriptPayload> = {},
): TranscriptPayload {
  return {
    text: "hello",
    speaker: "Pilot",
    is_final: false,
    timestamp: 1000,
    ...overrides,
  };
}

describe("updateTranscriptMessages", () => {
  beforeEach(() => {
    resetMsgIdCounter();
  });

  it("delta arrives — creates new entry", () => {
    const result = updateTranscriptMessages([], makeEvent({ is_final: false }));

    expect(result).toHaveLength(1);
    expect(result[0].speaker).toBe("Pilot");
    expect(result[0].text).toBe("hello");
    expect(result[0].isFinal).toBe(false);
  });

  it("second delta same speaker — concatenates with previous delta text", () => {
    const after1 = updateTranscriptMessages([], makeEvent({ text: "hel" }));
    const after2 = updateTranscriptMessages(
      after1,
      makeEvent({ text: "lo world" }),
    );

    expect(after2).toHaveLength(1);
    expect(after2[0].text).toBe("hello world");
    expect(after2[0].isFinal).toBe(false);
  });

  it("final after delta — replaces delta and marks final", () => {
    const after1 = updateTranscriptMessages([], makeEvent({ text: "hel" }));
    const after2 = updateTranscriptMessages(
      after1,
      makeEvent({ text: "hello final", is_final: true }),
    );

    expect(after2).toHaveLength(1);
    expect(after2[0].text).toBe("hello final");
    expect(after2[0].isFinal).toBe(true);
  });

  it("final without prior delta — creates new final entry", () => {
    const result = updateTranscriptMessages(
      [],
      makeEvent({ text: "standalone final", is_final: true }),
    );

    expect(result).toHaveLength(1);
    expect(result[0].text).toBe("standalone final");
    expect(result[0].isFinal).toBe(true);
  });

  it("empty delta text — skipped", () => {
    const result = updateTranscriptMessages(
      [],
      makeEvent({ text: "", is_final: false }),
    );

    expect(result).toHaveLength(0);
  });

  it("empty final text with no pending — skipped (no entry to close)", () => {
    const result = updateTranscriptMessages(
      [],
      makeEvent({ text: "", is_final: true }),
    );

    expect(result).toHaveLength(0);
  });

  it("empty final text with pending — closes pending entry keeping accumulated text", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "Hello there" }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "", is_final: true }),
    );

    expect(msgs).toHaveLength(1);
    expect(msgs[0].text).toBe("Hello there");
    expect(msgs[0].isFinal).toBe(true);
  });

  it("pilot delta + kiki delta interleaved — separate entries", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: "pilot partial" }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "kiki partial" }),
    );

    expect(msgs).toHaveLength(2);
    expect(msgs[0].speaker).toBe("Pilot");
    expect(msgs[0].text).toBe("pilot partial");
    expect(msgs[1].speaker).toBe("Kiki");
    expect(msgs[1].text).toBe("kiki partial");
  });

  it("interleaved pilot+kiki with finals — correct dedup per speaker", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: "p delta" }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "j delta" }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: "p final", is_final: true }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "j final", is_final: true }),
    );

    expect(msgs).toHaveLength(2);
    expect(msgs[0]).toMatchObject({
      speaker: "Pilot",
      text: "p final",
      isFinal: true,
    });
    expect(msgs[1]).toMatchObject({
      speaker: "Kiki",
      text: "j final",
      isFinal: true,
    });
  });

  it("100+ messages — oldest trimmed", () => {
    let msgs: LogMessage[] = [];
    for (let i = 0; i < 1001; i++) {
      msgs = updateTranscriptMessages(
        msgs,
        makeEvent({ text: `msg-${i}`, is_final: true, speaker: "Pilot" }),
      );
    }

    expect(msgs).toHaveLength(1000);
    expect(msgs[0].text).toBe("msg-1");
    expect(msgs[999].text).toBe("msg-1000");
  });

  it("null speaker defaults to Unknown", () => {
    const result = updateTranscriptMessages(
      [],
      makeEvent({ speaker: null, text: "mystery" }),
    );

    expect(result[0].speaker).toBe("Unknown");
  });

  it("null is_final treated as false", () => {
    const result = updateTranscriptMessages([], makeEvent({ is_final: null }));

    expect(result[0].isFinal).toBe(false);
  });

  it("does not mutate the input array", () => {
    const original: LogMessage[] = [];
    const result = updateTranscriptMessages(original, makeEvent());

    expect(original).toHaveLength(0);
    expect(result).toHaveLength(1);
  });

  it("monotonic IDs are strictly increasing", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ text: "a", is_final: true }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ text: "b", is_final: true }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ text: "c", is_final: true }),
    );

    const ids = msgs.map((m) => m.id);
    expect(ids[0]).toBeLessThan(ids[1]);
    expect(ids[1]).toBeLessThan(ids[2]);
  });

  it("full 4-event xAI sequence produces exactly 2 messages", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: "req partial", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: "request final", is_final: true }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "resp partial", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "response final", is_final: true }),
    );

    expect(msgs).toHaveLength(2);
    expect(msgs[0]).toMatchObject({
      speaker: "Pilot",
      text: "request final",
      isFinal: true,
    });
    expect(msgs[1]).toMatchObject({
      speaker: "Kiki",
      text: "response final",
      isFinal: true,
    });
  });

  it("concatenates 3 incremental Kiki fragments into one line", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "Copy that.", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({
        speaker: "Kiki",
        text: " Can you hear me?",
        is_final: false,
      }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: " What's next?", is_final: false }),
    );

    expect(msgs).toHaveLength(1);
    expect(msgs[0].text).toBe("Copy that. Can you hear me? What's next?");
    expect(msgs[0].speaker).toBe("Kiki");
    expect(msgs[0].isFinal).toBe(false);
  });

  it("final transcript replaces concatenated partial", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: "Texaco,", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: " Viper 1,", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({
        speaker: "Pilot",
        text: "Texaco, Viper 1, request refuel",
        is_final: true,
      }),
    );

    expect(msgs).toHaveLength(1);
    expect(msgs[0].text).toBe("Texaco, Viper 1, request refuel");
    expect(msgs[0].speaker).toBe("Pilot");
    expect(msgs[0].isFinal).toBe(true);
  });

  it("xAI lifecycle: deltas + empty-text final keeps accumulated text (regression)", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "Good day, pilot.", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: " How can I help?", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "", is_final: true }),
    );

    expect(msgs).toHaveLength(1);
    expect(msgs[0].text).toBe("Good day, pilot. How can I help?");
    expect(msgs[0].isFinal).toBe(true);
  });

  it("xAI lifecycle: second response creates new entry after first is finalized (regression)", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "First response.", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "", is_final: true }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "Second response.", is_final: false }),
    );

    expect(msgs).toHaveLength(2);
    expect(msgs[0].text).toBe("First response.");
    expect(msgs[0].isFinal).toBe(true);
    expect(msgs[1].text).toBe("Second response.");
    expect(msgs[1].isFinal).toBe(false);
  });

  it("pilot and kiki full lifecycle produces 2 clean entries (regression)", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({
        speaker: "Pilot",
        text: " Good day service.",
        is_final: false,
      }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({
        speaker: "Pilot",
        text: " Good day service.",
        is_final: true,
      }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "Good day, pilot.", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: " Kiki here.", is_final: false }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "", is_final: true }),
    );

    expect(msgs).toHaveLength(2);
    expect(msgs[0].text).toBe(" Good day service.");
    expect(msgs[0].isFinal).toBe(true);
    expect(msgs[1].text).toBe("Good day, pilot. Kiki here.");
    expect(msgs[1].isFinal).toBe(true);
  });

  it("new speaker turn after final creates separate entry", () => {
    let msgs: LogMessage[] = [];
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Pilot", text: "Request refuel", is_final: true }),
    );
    msgs = updateTranscriptMessages(
      msgs,
      makeEvent({ speaker: "Kiki", text: "Copy that", is_final: false }),
    );

    expect(msgs).toHaveLength(2);
    expect(msgs[0]).toMatchObject({
      speaker: "Pilot",
      text: "Request refuel",
      isFinal: true,
    });
    expect(msgs[1]).toMatchObject({
      speaker: "Kiki",
      text: "Copy that",
      isFinal: false,
    });
  });
});
