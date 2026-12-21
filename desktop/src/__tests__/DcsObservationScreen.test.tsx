import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import {
  type DcsScenarioId,
  dcsScenario,
  dcsScenarioIds,
} from "../../preview/dcs-scenarios";
import { DcsObservationScreen } from "../components/DcsObservationScreen";

afterEach(cleanup);
function mount(id: DcsScenarioId = "current", observation = dcsScenario(id)) {
  const onCopy = vi.fn();
  const onRetry = vi.fn();
  const onChooseSource = vi.fn();
  const onClearCopy = vi.fn();
  render(
    <DcsObservationScreen
      observation={observation}
      copyFeedback={null}
      onCopy={onCopy}
      onRetry={onRetry}
      onChooseSource={onChooseSource}
      onClearCopy={onClearCopy}
    />,
  );
  return { onCopy, onRetry, onChooseSource, onClearCopy };
}
it.each(
  dcsScenarioIds,
)("renders accepted %s projections without connected setup", (id) => {
  mount(id);
  expect(screen.getByRole("navigation", { name: "DCS views" })).toBeTruthy();
  if (id === "hydrating")
    expect(screen.getByText("Loading DCS observation…")).toBeTruthy();
  if (id === "runtime-unavailable")
    expect(
      screen.getByText("Integration connected. DCS runtime unavailable."),
    ).toBeTruthy();
  if (id === "state-unavailable")
    expect(
      screen.getByText("Integration connected. DCS state unavailable."),
    ).toBeTruthy();
});
it("emits retry intent and preserves partial source distinctions", () => {
  const { onRetry } = mount("stale");
  fireEvent.click(screen.getByRole("button", { name: "Retry observation" }));
  expect(onRetry).toHaveBeenCalledOnce();
  cleanup();
  mount("partial-sources");
  expect(screen.getByRole("status").textContent).toContain("DCS data degraded");
  for (const [source, state] of [
    ["DCS-BIOS", "Stale"],
    ["VAICOM state", "Disconnected"],
    ["DCS Lua", "Connected"],
  ]) {
    expect(screen.getByText(source).nextElementSibling?.textContent).toBe(
      state,
    );
  }
  expect(screen.getByText("Rio service: Connected.")).toBeTruthy();
});
it.each([
  ["current", "Reported DCS sources healthy."],
  ["empty-sources", "DCS source health unknown."],
  ["rio-only", "DCS source health unknown."],
] as const)("summarizes DCS source health for %s", (id, summary) => {
  mount(id);
  expect(screen.getByRole("status").textContent).toContain(summary);
  if (id === "rio-only")
    expect(screen.getByText("Rio service: Connected.")).toBeTruthy();
});
it("distinguishes a silent radio path from an interrupted panel", () => {
  const projection = dcsScenario("current");
  if (!projection.state) throw new Error("missing current projection");
  const session = {
    interrupted_at_ms: null,
    last: {},
    pending_missing_sequences: 0,
    confirmed_missing_sequences: 0,
    incomplete_frames: 0,
    missing_chunks: 0,
  };
  mount("current", {
    ...projection,
    state: {
      ...projection.state,
      status: {
        vaicom_events: { connected: false, stale: true },
        vaicom_state: { connected: true, stale: false },
      },
      observations: {
        vaicom_events: session,
        vaicom_state: {
          ...session,
          interrupted_at_ms: 5000,
          incomplete_frames: 1,
          missing_chunks: 1,
          confirmed_missing_sequences: 1,
        },
      },
    },
  });
  expect(screen.getByText("Waiting for first radio call")).toBeTruthy();
  expect(screen.getByText(/Interrupted at/)).toBeTruthy();
  expect(screen.getByText(/Incomplete frames: 1/)).toBeTruthy();
  expect(screen.getByText("Confirmed missing sequences: 1")).toBeTruthy();
});

it("offers Settings only for the exact no-selection recovery", () => {
  const { onChooseSource, onRetry } = mount("no-target");
  expect(
    screen.getByText("Choose the local Integration used for DCS observation."),
  ).toBeTruthy();
  fireEvent.click(
    screen.getByRole("button", { name: "Choose observation source" }),
  );
  expect(onChooseSource).toHaveBeenCalledOnce();
  expect(onRetry).not.toHaveBeenCalled();
  expect(
    screen.queryByRole("button", { name: "Retry observation" }),
  ).toBeNull();
});
it.each([
  "failed",
  "disconnected",
] as const)("offers generic retry for %s", (id) => {
  mount(id);
  expect(
    screen.getByText("Local Integration disconnected or unavailable."),
  ).toBeTruthy();
  expect(
    screen.getByRole("button", { name: "Retry observation" }),
  ).toBeTruthy();
  expect(
    screen.queryByRole("button", { name: "Choose observation source" }),
  ).toBeNull();
});
it("preserves radio formatting and populated command class/text filters", () => {
  mount();
  expect(screen.getAllByText("251.125 MHz")).toHaveLength(2);
  expect(screen.getByText("AN/ARC-159")).toBeTruthy();
  fireEvent.click(
    screen.getByText("Command availability", { selector: "summary" }),
  );
  expect(screen.getByText("ATC.REQUEST_TAKEOFF")).toBeTruthy();
  fireEvent.change(screen.getByLabelText("Filter by recipient class"), {
    target: { value: "AWACS" },
  });
  expect(screen.queryByText("ATC.REQUEST_TAKEOFF")).toBeNull();
  expect(screen.getByText("AWACS.BOGEY_DOPE")).toBeTruthy();
  fireEvent.change(screen.getByLabelText("Search commands"), {
    target: { value: "missing" },
  });
  expect(screen.getByText("No commands match your search.")).toBeTruthy();
});
it("clears copy feedback immediately when leaving Diagnostics for Status", () => {
  const { onClearCopy } = mount();
  fireEvent.click(screen.getByRole("button", { name: "Diagnostics" }));
  onClearCopy.mockClear();
  fireEvent.click(screen.getByRole("button", { name: "Status" }));
  expect(onClearCopy).toHaveBeenCalledOnce();
});

it("exports only visible filtered history and deduplicates correlated outcomes", () => {
  const { onCopy, onClearCopy } = mount();
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  expect(onClearCopy).toHaveBeenCalledOnce();
  expect(
    screen.getAllByText(
      /Blocked · ATC.REQUEST_TAKEOFF · Radio source unavailable · trace-1/,
    ),
  ).toHaveLength(1);
  expect(
    screen.getByText(/Completed · ATC.REQUEST_TAKEOFF · trace-1/),
  ).toBeTruthy();
  expect(screen.getByText(/Kiki · Departure request received/)).toBeTruthy();
  fireEvent.change(screen.getByLabelText("History category"), {
    target: { value: "conversation" },
  });
  fireEvent.change(screen.getByLabelText("Search history"), {
    target: { value: "Kiki" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Copy visible history" }));
  // History search matches transcript text, not its speaker label.
  expect(onCopy).toHaveBeenLastCalledWith(
    {
      radio: [],
      conversation: [],
      activity: [],
      coverage: { conversation: "unavailable" },
    },
    "History",
  );
  fireEvent.change(screen.getByLabelText("Search history"), {
    target: { value: "received" },
  });
  fireEvent.click(screen.getByRole("button", { name: "Copy visible history" }));
  expect(onCopy.mock.lastCall?.[0].conversation).toEqual([
    expect.objectContaining({ text: "Departure request received" }),
  ]);
});
it("distinguishes unmatched searches, clears them and preserves selected coverage", () => {
  const { onCopy } = mount("empty-history");
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  fireEvent.change(screen.getByLabelText("History category"), {
    target: { value: "radio" },
  });
  fireEvent.change(screen.getByLabelText("Search history"), {
    target: { value: "missing" },
  });
  expect(screen.queryByText("No matches in visible history")).toBeNull();
  expect(screen.getByText("Radio history loaded.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Copy visible history" }));
  expect(onCopy.mock.lastCall?.[0].coverage).toEqual({
    radio: "complete_for_request",
  });
});
it.each([
  ["truncated", "Only recent retained radio entries are shown."],
  ["unknown", "Retained radio entries shown. History coverage is unknown."],
  ["unavailable", "Radio history unavailable."],
] as const)("preserves %s coverage for empty search results", (coverage, notice) => {
  const observation = dcsScenario("empty-history");
  observation.history = coverage;
  render(
    <DcsObservationScreen
      observation={observation}
      copyFeedback={null}
      onRetry={() => {}}
      onCopy={() => {}}
      onClearCopy={() => {}}
    />,
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  fireEvent.change(screen.getByLabelText("History category"), {
    target: { value: "radio" },
  });
  fireEvent.change(screen.getByLabelText("Search history"), {
    target: { value: "missing" },
  });
  expect(screen.getByText(notice)).toBeTruthy();
  expect(screen.queryByText("No matches in visible history")).toBeNull();
});

it("shows a filtered count and restores the selected category when search clears", () => {
  mount();
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  fireEvent.change(screen.getByLabelText("History category"), {
    target: { value: "radio" },
  });
  const search = screen.getByLabelText("Search history");
  fireEvent.change(search, { target: { value: "missing" } });
  expect(screen.getByText("0 visible entries")).toBeTruthy();
  expect(screen.getByText("No matches in visible history")).toBeTruthy();
  fireEvent.change(search, { target: { value: "" } });
  expect(screen.getByText("1 visible entry")).toBeTruthy();
  expect(
    (screen.getByLabelText("History category") as HTMLSelectElement).value,
  ).toBe("radio");
});
it("labels repeated records with their own clocks and retains event order", () => {
  const observation = dcsScenario("current");
  const first = observation.radio[0];
  observation.radio = [
    {
      ...first,
      data: {
        ...first.data,
        game_time: { elapsed_s: 2, mission_start_s: 86399 },
      },
    },
    {
      ...first,
      id: "second",
      data: { ...first.data, capture_sequence: 2, game_time: { elapsed_s: 0 } },
    },
    {
      ...first,
      id: "other",
      source: "other-core",
      data: { ...first.data, captured_mono_ms: NaN },
    },
  ];
  observation.state!.transcript = [
    { speaker: "Rio", text: "Repeated", timestamp: 1000, is_final: true },
    { speaker: "Rio", text: "Repeated", timestamp: NaN, is_final: true },
  ];
  observation.state!.voice = [
    {
      kind: "recognition_final",
      text: "first tie",
      observed_at: "2026-01-01T00:00:00.100Z",
    },
    {
      kind: "recognition_final",
      text: "second tie",
      observed_at: "2026-01-01T00:00:00.900Z",
    },
    { kind: "recognition_final", text: "invalid", observed_at: "bad" },
    {
      kind: "recognition_final",
      text: "invalid date",
      observed_at: "2026-02-30T00:00:00Z",
    },
  ];
  observation.state!.actions = [];
  observation.actionHistory = {
    availability: "complete_for_request",
    entries: [
      {
        id: "log",
        source: "core",
        data: { kind: "tool_completed", timestamp_ms: 1000 },
      },
    ],
  };
  render(
    <DcsObservationScreen
      observation={observation}
      copyFeedback={null}
      onRetry={() => {}}
      onCopy={() => {}}
      onClearCopy={() => {}}
    />,
  );
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  const radio = screen.getAllByRole("listitem");
  expect(radio[0].textContent).toContain(
    "Core core · Elapsed since ledger started: 100 ms · Capture sequence: 1",
  );
  expect(radio[0].textContent).toContain(
    "Mission elapsed: 2 s · Game clock: 00:00:01",
  );
  expect(radio[1].textContent).toContain(
    "Capture sequence: 2 · Mission elapsed: 0 s",
  );
  expect(radio[1].textContent).not.toContain("Game clock");
  expect(radio[2].textContent).not.toContain("Mission elapsed");
  expect(radio[2].textContent).toContain(
    "Core other-core · Elapsed since ledger started: time unavailable",
  );
  const expected = new Date(1000).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
  });
  expect(screen.getAllByText(/Rio · Repeated/)[0].textContent).toContain(
    `Last received update: ${expected}`,
  );
  expect(screen.getAllByText(/Rio · Repeated/)[1].textContent).toContain(
    "time unavailable",
  );
  expect(screen.getByText(/Local log time:/).textContent).toContain(expected);
  expect(screen.getByText(/first tie/).textContent).toContain(
    "Observed: 2026-01-01T00:00:00Z",
  );
  expect(screen.getByText(/invalid · Observed: time unavailable/)).toBeTruthy();
  expect(
    screen.getByText(/invalid date · Observed: time unavailable/),
  ).toBeTruthy();
  expect(
    screen
      .getByText(/first tie/)
      .compareDocumentPosition(screen.getByText(/second tie/)) &
      Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
});
it.each([
  ["truncated-history", "Only recent retained radio entries are shown."],
  [
    "unknown-history",
    "Retained radio entries shown. History coverage is unknown.",
  ],
  ["empty-history", "Radio history loaded."],
] as const)("preserves %s coverage", (id, notice) => {
  mount(id);
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  expect(screen.getByText(notice)).toBeTruthy();
});
it("emits telemetry copy data and disables history copy without runtime", () => {
  const { onCopy } = mount();
  fireEvent.click(screen.getByRole("button", { name: "Diagnostics" }));
  fireEvent.click(screen.getByRole("button", { name: "Copy telemetry JSON" }));
  expect(onCopy).toHaveBeenCalledWith(
    { aircraft: "F-14B", altitude_m: 1200 },
    "Telemetry",
  );
  cleanup();
  mount("runtime-unavailable");
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  expect(
    (
      screen.getByRole("button", {
        name: "Copy visible history",
      }) as HTMLButtonElement
    ).disabled,
  ).toBe(true);
});

it.each([
  "missing",
  "default",
  "empty",
  "populated",
  "reset",
  "legacyEmpty",
  "legacyPopulated",
] as const)("renders %s radio roster in passive Frontend", (kind) => {
  const observation = dcsScenario("current");
  if (!observation.state) throw new Error("Missing scenario state");
  const comms = observation.state.comms;
  if (!comms) throw new Error("Missing scenario comms");
  const { roster_observed: _observed, ...legacy } = comms;
  const cases = {
    missing: null,
    default: { ...comms, mission: {}, roster_observed: false, recipients: {} },
    empty: { ...comms, roster_observed: true, recipients: { AWACS: [] } },
    populated: comms,
    reset: { ...comms, roster_observed: false },
    legacyEmpty: { ...legacy, recipients: {} },
    legacyPopulated: legacy,
  };
  observation.state = { ...observation.state, comms: cases[kind] };
  render(
    <DcsObservationScreen
      observation={observation}
      copyFeedback={null}
      onCopy={vi.fn()}
      onRetry={vi.fn()}
      onChooseSource={vi.fn()}
      onClearCopy={vi.fn()}
    />,
  );
  if (kind === "legacyEmpty" || kind === "reset")
    expect(screen.getByText("Roster not yet observed")).toBeTruthy();
  if (kind === "missing" || kind === "default")
    expect(screen.getByText("Comms or mission data unavailable")).toBeTruthy();
  if (kind === "empty")
    expect(screen.getByText("No contacts in the received roster")).toBeTruthy();
  if (kind === "populated" || kind === "legacyPopulated") {
    expect(screen.getByText("AN/ARC-159")).toBeTruthy();
    expect(screen.getByText("Fallon Tower")).toBeTruthy();
  }
});
