import { expect, it } from "vitest";
import {
  createRetirement,
  progressRetirement,
  type RetirementEffect,
  type RetirementState,
} from "./openai-retirement";

const target = { attachment: "attachment", operation: "op", response: "r1" };
const audio = { itemId: "item", contentIndex: 0 };
function effectOf(result: {
  effect: RetirementEffect | null;
}): RetirementEffect {
  if (!result.effect) throw new Error("fixture effect missing");
  return result.effect;
}
function started() {
  return progressRetirement(createRetirement("attachment"), {
    type: "start",
    target,
  }).state;
}
function reserve(state = started(), delivered = 0) {
  return progressRetirement(state, {
    type: "reserve",
    target,
    effectId: "cancel",
    now: 0,
    known: delivered ? audio : null,
    delivered,
  });
}
function terminal(state: RetirementState, output = [audio], completed = true) {
  return progressRetirement(state, {
    type: "terminal",
    target,
    audio: output,
    completed,
  }).state;
}
function complete(state: RetirementState, effect: RetirementEffect, now = 1) {
  return progressRetirement(state, { type: "complete", effect, now });
}
function zeroPending() {
  const reserved = reserve();
  return complete(terminal(reserved.state), effectOf(reserved));
}
function historyPending() {
  const reserved = reserve(started(), 480);
  return complete(terminal(reserved.state), effectOf(reserved));
}

it("seals history before zero truncation and settles only its exact acknowledgement", () => {
  const reserved = reserve();
  expect(reserved.state.phase).toBe("cancel");
  const accepted = terminal(reserved.state);
  expect(accepted.phase).toBe("cancel");
  const zero = complete(accepted, effectOf(reserved));
  expect(zero.effect).toMatchObject({
    kind: "truncate",
    audio,
    playedSamples: 0,
  });
  expect(zero.state.phase).toBe("zero-truncate");
  expect(complete(zero.state, effectOf(zero)).state.phase).toBe("settled");
  expect(reserved.state.terminal).toBeNull();
});

it("hands delivered history to the caller without treating cancel completion as settlement", () => {
  const pending = historyPending();
  expect(pending.state.phase).toBe("pending-history");
  expect(pending.effect).toBeNull();
  const measured = progressRetirement(pending.state, {
    type: "reconcile",
    target,
    audio,
    playedSamples: 240,
    effectId: "measured",
    now: 2,
  });
  expect(measured.state.phase).toBe("measured-truncate");
  expect(measured.effect).toMatchObject({ playedSamples: 240, audio });
  expect(complete(measured.state, effectOf(measured), 3).state.phase).toBe(
    "settled",
  );
});

it.each([
  "repeated",
  "different item",
  "different content",
])("rejects %s terminals after sealing across both truncation boundaries", (kind) => {
  const output = [
    {
      itemId: kind === "different item" ? "other" : "item",
      contentIndex: kind === "different content" ? 1 : 0,
    },
  ];
  const zero = zeroPending();
  const history = historyPending();
  const measured = progressRetirement(history.state, {
    type: "reconcile",
    target,
    audio,
    playedSamples: 240,
    effectId: "measured",
    now: 2,
  });
  for (const state of [zero.state, history.state, measured.state]) {
    expect(() => terminal(state, output)).toThrow("OPENAI_SETUP_FAILED");
    expect(state.terminal).toEqual([audio]);
  }
});

it.each([
  "item",
  "content",
])("rejects late %s mismatch with a matching positive control", (dimension) => {
  for (const state of [zeroPending().state, historyPending().state]) {
    const matching = progressRetirement(state, {
      type: "evidence",
      target,
      audio,
    }).state;
    expect(matching.phase).toBe(state.phase);
    expect(matching.terminal).toEqual(state.terminal);
    expect(matching.deadline).toBe(state.deadline);
    expect(() =>
      progressRetirement(state, {
        type: "evidence",
        target,
        audio:
          dimension === "item"
            ? { ...audio, itemId: "other" }
            : { ...audio, contentIndex: 1 },
      }),
    ).toThrow("OPENAI_SETUP_FAILED");
  }
});

it.each([
  "attachment",
  "operation",
  "response",
  "id",
  "kind",
  "stage",
  "deadline",
])("ignores a completion with the wrong %s without altering the original deadline", (dimension) => {
  const zero = zeroPending();
  const effect = { ...effectOf(zero), target: { ...target } };
  if (
    dimension === "attachment" ||
    dimension === "operation" ||
    dimension === "response"
  )
    effect.target[dimension] = "other";
  else if (dimension === "id") effect.id = "other";
  else if (dimension === "kind") effect.kind = "cancel";
  else if (dimension === "stage") effect.stage = "cancel";
  else effect.deadline++;
  expect(complete(zero.state, effect).state).toEqual(zero.state);
  expect(complete(zero.state, effectOf(zero)).state.phase).toBe("settled");
});

it("ignores duplicate completed effects and stale predecessor effects after replacement", () => {
  const zero = zeroPending();
  const settled = complete(zero.state, effectOf(zero)).state;
  expect(complete(settled, effectOf(zero)).state).toEqual(settled);
  const successor = progressRetirement(settled, {
    type: "start",
    target: { ...target, response: "r2" },
  }).state;
  expect(complete(successor, effectOf(zero)).state).toEqual(successor);
});

it.each([
  "cancel",
  "zero-truncate",
  "pending-history",
  "measured-truncate",
])("bounds missing acknowledgement and closes %s without accepting late completion", (phase) => {
  const pending = historyPending();
  const measured = progressRetirement(pending.state, {
    type: "reconcile",
    target,
    audio,
    playedSamples: 240,
    effectId: "measured",
    now: 2,
  });
  const entry =
    phase === "cancel"
      ? reserve()
      : phase === "zero-truncate"
        ? zeroPending()
        : phase === "pending-history"
          ? pending
          : measured;
  expect(() =>
    progressRetirement(entry.state, {
      type: "expire",
      target,
      phase: entry.state.phase,
      deadline: entry.state.deadline,
      now: entry.state.deadline ?? -1,
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
  const closed = progressRetirement(entry.state, {
    type: "close",
    attachment: "attachment",
  }).state;
  expect(closed.phase).toBe("closed");
  if (entry.effect)
    expect(complete(closed, entry.effect).state).toEqual(closed);
  const fresh = started();
  if (entry.effect) expect(complete(fresh, entry.effect).state).toEqual(fresh);
});

it.each([
  "before",
  "after",
])("retains one correlated no-active receipt %s terminal without renewing its deadline", (order) => {
  const reserved = reserve();
  let state = reserved.state;
  if (order === "after") state = terminal(state);
  state = progressRetirement(state, {
    type: "expected-error",
    eventId: "cancel",
    now: 10,
  }).state;
  expect(state.deadline).toBe(1000);
  if (order === "before") state = terminal(state);
  const next = complete(state, effectOf(reserved), 11);
  expect(next.state.phase).toBe("zero-truncate");
  expect(() =>
    progressRetirement(state, {
      type: "expected-error",
      eventId: "cancel",
      now: 12,
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
});

it("retains late expected error receipts across successor start without changing its authority", () => {
  const reserved = reserve();
  const zero = complete(terminal(reserved.state), effectOf(reserved));
  const settled = complete(zero.state, effectOf(zero)).state;
  const successor = progressRetirement(settled, {
    type: "start",
    target: { ...target, response: "r2" },
  }).state;
  const late = progressRetirement(successor, {
    type: "expected-error",
    eventId: "cancel",
    now: 20,
  }).state;
  expect(late.target).toEqual(successor.target);
  expect(late.phase).toBe("generating");
  expect(() =>
    progressRetirement(successor, {
      type: "expected-error",
      eventId: "other",
      now: 20,
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
  expect(() =>
    progressRetirement(successor, {
      type: "expected-error",
      eventId: "cancel",
      now: 1000,
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
});

it("rejects cancelled terminal paired with no-active error in either order", () => {
  const reserved = reserve();
  const error = progressRetirement(reserved.state, {
    type: "expected-error",
    eventId: "cancel",
    now: 1,
  }).state;
  expect(() => terminal(error, [], false)).toThrow("OPENAI_SETUP_FAILED");
  const cancelled = terminal(reserved.state, [], false);
  expect(() =>
    progressRetirement(cancelled, {
      type: "expected-error",
      eventId: "cancel",
      now: 1,
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
});

it("uses already completed history without cancel and rejects successor before history settlement", () => {
  const completeResponse = terminal(started());
  const reserved = reserve(completeResponse, 480);
  expect(reserved.state.phase).toBe("pending-history");
  expect(reserved.effect).toBeNull();
  expect(() =>
    progressRetirement(reserved.state, {
      type: "start",
      target: { ...target, response: "r2" },
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
});

it.each([
  "missing terminal",
  "ambiguous terminal",
  "empty with evidence",
  "cursor exceeds delivered",
])("rejects %s history", (kind) => {
  const reserved = reserve(started(), 480);
  if (kind === "missing terminal")
    expect(() => complete(reserved.state, effectOf(reserved))).toThrow(
      "OPENAI_SETUP_FAILED",
    );
  else if (kind === "ambiguous terminal")
    expect(
      complete(
        terminal(reserved.state, [audio, { ...audio, itemId: "other" }]),
        effectOf(reserved),
      ).state.phase,
    ).toBe("failed");
  else if (kind === "empty with evidence")
    expect(
      complete(terminal(reserved.state, []), effectOf(reserved)).state.phase,
    ).toBe("failed");
  else
    expect(() =>
      progressRetirement(historyPending().state, {
        type: "reconcile",
        target,
        audio,
        playedSamples: 481,
        effectId: "measured",
        now: 2,
      }),
    ).toThrow("OPENAI_SETUP_FAILED");
});

it.each([
  "attachment",
  "operation",
  "response",
])("rejects reserving the wrong %s before any effect", (dimension) => {
  const foreign = { ...target, [dimension]: "other" };
  const state = started();
  expect(() =>
    progressRetirement(state, {
      type: "reserve",
      target: foreign,
      effectId: "cancel",
      now: 0,
      known: null,
      delivered: 0,
    }),
  ).toThrow("OPENAI_SETUP_FAILED");
  expect(reserve(state).effect).toMatchObject({ target });
});

it("keeps a supplied terminal sealed when its source array changes", () => {
  const output = [{ ...audio }];
  const sealed = terminal(reserve().state, output);
  output[0].itemId = "other";
  output.push({ ...audio });
  expect(sealed.terminal).toEqual([audio]);
});

it.each([
  "cancel",
  "zero-truncate",
  "measured-truncate",
])("ignores a duplicate %s effect without extending the current stage", (phase) => {
  const reserved = reserve();
  const withTerminal = terminal(reserved.state);
  const zero = complete(withTerminal, effectOf(reserved));
  const pending = historyPending();
  const measured = progressRetirement(pending.state, {
    type: "reconcile",
    target,
    audio,
    playedSamples: 240,
    effectId: "measured",
    now: 2,
  });
  const before =
    phase === "cancel"
      ? { state: withTerminal, effect: reserved.effect }
      : phase === "zero-truncate"
        ? zero
        : measured;
  const after = complete(before.state, effectOf(before), 3);
  expect(complete(after.state, effectOf(before), 4).state).toEqual(after.state);
});

it.each([
  "attachment",
  "operation",
  "response",
  "stage",
  "deadline",
])("ignores a stale timeout with the wrong %s", (dimension) => {
  const pending = historyPending().state;
  const timeout = {
    type: "expire" as const,
    now: 2000,
    target: { ...target },
    phase: pending.phase,
    deadline: pending.deadline,
  };
  if (
    dimension === "attachment" ||
    dimension === "operation" ||
    dimension === "response"
  )
    timeout.target[dimension] = "other";
  else if (dimension === "stage") timeout.phase = "cancel";
  else timeout.deadline = 900;
  expect(progressRetirement(pending, timeout).state).toEqual(pending);
});

it("ignores cleanup from a replaced attachment", () => {
  const fresh = createRetirement("fresh");
  const cleanup = { type: "close" as const, attachment: "attachment" };
  expect(progressRetirement(fresh, cleanup).state).toEqual(fresh);
});
