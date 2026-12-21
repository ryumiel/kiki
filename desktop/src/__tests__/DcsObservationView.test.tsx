import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, it, onTestFinished, vi } from "vitest";
import { DcsObservationView } from "../components/DcsObservationView";
import { FrontendShell } from "../components/FrontendShell";
import { retireDcsDocument, startDcsObservation } from "../core/dcsObservation";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({
  invoke,
  Channel: class {
    constructor(readonly onmessage: (message: unknown) => void) {}
  },
}));

afterEach(() => {
  cleanup();
  retireDcsDocument();
  invoke.mockReset();
});

function mount(configureCalls?: () => void) {
  const channels: ((message: unknown) => void)[] = [];
  const pending = new Map<string, unknown>();
  invoke.mockImplementation(async (operation, args) => {
    if (operation === "observe_frontend_dcs") {
      channels.push((message) => {
        pending.set(args.token, message);
        args.channel.onmessage(null);
      });
      await new Promise(() => {});
    }
    if (operation === "read_frontend_dcs") {
      const message = pending.get(args.token);
      pending.delete(args.token);
      return message ? [message] : [];
    }
  });
  configureCalls?.();
  render(
    <FrontendShell
      native={{ kind: "unavailable", reason: "Native voice unavailable." }}
      conversation={() => null}
      observation={<DcsObservationView onChooseSource={vi.fn()} />}
    />,
  );
  return channels;
}

function state(runtime: string, phase: string, mission = "mission") {
  return {
    kind: "state",
    status: "current",
    runtime,
    state: {
      runtime_ready: true,
      core_instance_id: "core",
      mission_id: mission,
      flight: { phase, phase_confidence: 1 },
      recent_radio: [
        {
          record_id: "entry",
          capture_sequence: 1,
          text: "Captured radio",
        },
        { record_id: "earlier", capture_sequence: 0, text: "Earlier capture" },
      ],
    },
  };
}

it("hydrates and keeps one passive attachment through navigation and remount", async () => {
  const [emit] = mount();
  expect(screen.getByText("Loading DCS observation…")).toBeTruthy();
  await act(async () => emit(state("runtime", "Taxi")));
  expect(screen.getByText("Taxi")).toBeTruthy();

  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  expect(screen.getByText("Radio history unavailable.")).toBeTruthy();
  await act(async () =>
    emit({
      kind: "history",
      runtime: "runtime",
      core: "core",
      mission: "mission",
      actions: null,
      radio: {
        availability: "unknown",
        entries: [
          {
            source: "core",
            id: "entry",
            data: { capture_sequence: 1, text: "Captured radio" },
          },
        ],
      },
    }),
  );
  expect(screen.getByText(/Earlier capture/)).toBeTruthy();
  expect(
    screen.getAllByText(/^Captured radio/, { selector: "li" }),
  ).toHaveLength(1);

  fireEvent.click(screen.getByRole("button", { name: "Native conversation" }));
  fireEvent.click(screen.getByRole("button", { name: "DCS observation" }));
  expect(screen.getByText("Taxi")).toBeTruthy();
  expect(
    invoke.mock.calls
      .map(([operation]) => operation)
      .filter((operation) => operation !== "read_frontend_dcs"),
  ).toEqual(["observe_frontend_dcs"]);
});

it("clears disconnected data and disregards retired callbacks and history", async () => {
  const channels = mount();
  const [first] = channels;
  await act(async () => first(state("old", "Taxi")));
  await act(async () =>
    first({ kind: "state", status: "stale", runtime: null, state: null }),
  );
  expect(screen.queryByText("Taxi")).toBeNull();
  expect(screen.getByText("DCS observation is stale.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Retry observation" }));
  const [, second] = channels;
  await act(async () => second(state("next", "Parked", "new-mission")));
  await act(async () => first(state("old", "Taxi")));
  expect(screen.queryByText("Taxi")).toBeNull();
  expect(screen.getByText("Parked")).toBeTruthy();

  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  await act(async () =>
    second({
      kind: "history",
      runtime: "next",
      core: "core",
      mission: "mission",
      actions: null,
      radio: { availability: "complete_for_request", entries: [] },
    }),
  );
  expect(screen.getByText("Radio history unavailable.")).toBeTruthy();
  expect(screen.queryByText("Radio history loaded.")).toBeNull();
  act(startDcsObservation);
  expect(
    invoke.mock.calls
      .map(([operation]) => operation)
      .filter((operation) => operation !== "read_frontend_dcs"),
  ).toEqual([
    "observe_frontend_dcs",
    "stop_frontend_dcs",
    "observe_frontend_dcs",
    "stop_frontend_dcs",
    "observe_frontend_dcs",
  ]);
});

it("ignores an exact no-selection rejection from a retired document", async () => {
  let reject = (_reason: string) => {};
  mount(() =>
    invoke.mockImplementationOnce(
      () =>
        new Promise((_resolve, fail) => {
          reject = fail;
        }),
    ),
  );
  act(retireDcsDocument);
  act(startDcsObservation);
  await act(async () => reject("Select local Integration in Settings."));
  expect(screen.getByText("Loading DCS observation…")).toBeTruthy();
  expect(
    screen.queryByRole("button", { name: "Choose observation source" }),
  ).toBeNull();
});

it("displays assembled transcript text and distinguishes correlated action outcomes", async () => {
  const [emit] = mount();
  const stateMessage = state("runtime", "Parked");
  const actions = [
    {
      kind: "tool_blocked",
      intent_id: "TEST",
      trace_id: "trace",
      blocked_reason: "Unavailable",
    },
    { kind: "tool_completed", intent_id: "TEST", trace_id: "trace" },
  ];
  await act(async () =>
    emit({
      ...stateMessage,
      state: {
        ...stateMessage.state,
        transcript: [
          { speaker: "Kiki", text: "Received", timestamp: 2, is_final: true },
        ],
        voice: [
          {
            kind: "recognition_final",
            raw_transcript: "Test phrase",
            recipient_class: "ATC",
          },
        ],
        actions,
      },
    }),
  );
  await act(async () =>
    emit({
      kind: "history",
      runtime: "runtime",
      core: "core",
      mission: "mission",
      radio: null,
      actions: {
        availability: "unknown",
        entries: [{ id: "terminal", source: "core", data: actions[1] }],
      },
    }),
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  expect(screen.getByText(/Kiki · Received/)).toBeTruthy();
  expect(screen.getByText(/Recognized · Test phrase · ATC/)).toBeTruthy();
  expect(screen.getByText(/Blocked · TEST · Unavailable · trace/)).toBeTruthy();
  expect(screen.getAllByText(/Completed · TEST · trace/)).toHaveLength(1);
});

it("ignores an old read that finishes after observation is replaced", async () => {
  const channels = mount();
  const [first] = channels;
  let respond = (_messages: unknown[]) => {};
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        respond = resolve;
      }),
  );
  act(() => first(state("old", "Taxi")));
  expect(
    invoke.mock.calls.filter(([command]) => command === "read_frontend_dcs"),
  ).toHaveLength(1);
  act(() => first(state("old", "Climb")));
  expect(
    invoke.mock.calls.filter(([command]) => command === "read_frontend_dcs"),
  ).toHaveLength(1);
  act(startDcsObservation);
  act(() => channels[1](state("new", "Parked")));
  expect(
    invoke.mock.calls.filter(([command]) => command === "read_frontend_dcs"),
  ).toHaveLength(1);
  await act(async () => respond([state("old", "Taxi")]));
  expect(screen.queryByText("Taxi")).toBeNull();
  expect(screen.getByText("Parked")).toBeTruthy();
});

function click(name: string) {
  fireEvent.click(screen.getByRole("button", { name }));
}

async function mountWithClipboard() {
  const writes: { resolve: () => void; reject: () => void }[] = [];
  const writeText = vi.fn(
    (_text: string) =>
      new Promise<void>((resolve, reject) => {
        writes.push({ resolve, reject });
      }),
  );
  const descriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  onTestFinished(() => {
    if (descriptor) Object.defineProperty(navigator, "clipboard", descriptor);
    else Reflect.deleteProperty(navigator, "clipboard");
  });
  const [emit] = mount();
  const message = state("runtime", "Parked");
  await act(async () =>
    emit({
      ...message,
      state: { ...message.state, telemetry: { test: "accepted" } },
    }),
  );
  return { writes, writeText };
}

const historyTab = "Conversation and history";
const diagnosticsTab = "Diagnostics";
const feedback = /copied\.|Could not copy/;

it.each([
  [historyTab, "Copy visible history", diagnosticsTab],
  [diagnosticsTab, "Copy telemetry JSON", historyTab],
])("discards pending feedback after leaving %s", async (from, copy, to) => {
  const { writes } = await mountWithClipboard();
  click(from);
  click(copy);
  click(to);
  await act(async () => writes[0].resolve());
  expect(screen.queryByText(feedback)).toBeNull();

  click(from);
  click(copy);
  click("Status");
  click(from);
  await act(async () => writes[1].reject());
  expect(screen.queryByText(feedback)).toBeNull();
});

it("ignores a completed history copy while a newer write is pending", async () => {
  const { writes } = await mountWithClipboard();
  click(historyTab);
  click("Copy visible history");
  click("Copy visible history");
  await act(async () => writes[0].reject());
  expect(screen.queryByText(feedback)).toBeNull();
  await act(async () => writes[1].resolve());
  expect(screen.getByText("History copied.")).toBeTruthy();
});

it.each([
  ["resolve", "reject", "Telemetry copied."],
  ["reject", "resolve", "Could not copy telemetry."],
] as const)("keeps the latest copy result when writes %s then %s in reverse order", async (latest, earlier, text) => {
  const { writes, writeText } = await mountWithClipboard();
  click(diagnosticsTab);
  click("Copy telemetry JSON");
  click("Copy telemetry JSON");
  expect(writeText).toHaveBeenCalledTimes(2);
  for (const [json] of writeText.mock.calls) {
    expect(json).toBe(JSON.stringify({ test: "accepted" }, null, 2));
  }
  await act(async () => writes[1][latest]());
  expect(screen.getByText(text)).toBeTruthy();
  await act(async () => writes[0][earlier]());
  expect(screen.getByText(text)).toBeTruthy();
  click(historyTab);
  expect(screen.queryByText(feedback)).toBeNull();
});
