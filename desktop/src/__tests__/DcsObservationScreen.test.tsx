import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import {
  type DcsScenarioId,
  dcsScenario,
  dcsScenarioIds,
} from "../../preview/dcs-scenarios";
import { DcsObservationScreen } from "../components/DcsObservationScreen";

afterEach(cleanup);
function mount(id: DcsScenarioId = "current") {
  const onCopy = vi.fn();
  const onRetry = vi.fn();
  const onOpenSettings = vi.fn();
  const onClearCopy = vi.fn();
  render(
    <DcsObservationScreen
      observation={dcsScenario(id)}
      copyFeedback={null}
      onCopy={onCopy}
      onRetry={onRetry}
      onOpenSettings={onOpenSettings}
      onClearCopy={onClearCopy}
    />,
  );
  return { onCopy, onRetry, onOpenSettings, onClearCopy };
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
it("offers Settings only for the exact no-selection recovery", () => {
  const { onOpenSettings, onRetry } = mount("no-target");
  expect(
    screen.getByText("Select local Integration in Settings."),
  ).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Open Settings" }));
  expect(onOpenSettings).toHaveBeenCalledOnce();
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
  expect(screen.queryByRole("button", { name: "Open Settings" })).toBeNull();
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
it("exports only visible filtered history and deduplicates correlated outcomes", () => {
  const { onCopy, onClearCopy } = mount();
  fireEvent.click(
    screen.getByRole("button", { name: "Conversation and history" }),
  );
  expect(onClearCopy).toHaveBeenCalledOnce();
  expect(
    screen.getAllByText(
      "Blocked · ATC.REQUEST_TAKEOFF · Radio source unavailable · trace-1",
    ),
  ).toHaveLength(1);
  expect(
    screen.getByText("Completed · ATC.REQUEST_TAKEOFF · trace-1"),
  ).toBeTruthy();
  expect(screen.getByText("Kiki · Departure request received")).toBeTruthy();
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
      coverage: { radio: "complete_for_request", actions: "unknown" },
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
