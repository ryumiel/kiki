import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { GamepadBinding } from "../components/settings/GamepadBinding";
import { MicrophoneTest } from "../components/settings/MicrophoneTest";
import type { LeaseStatus } from "../contracts/LeaseStatus";
import type { SettingsAction } from "../contracts/SettingsAction";
import { invokeCommand } from "../core/invoke";
import { settingsAdapter } from "../core/settingsHost";

vi.mock("../core/invoke", async (original) => ({
  ...(await original<typeof import("../core/invoke")>()),
  invokeCommand: vi.fn(),
}));

afterEach(() => {
  cleanup();
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.mocked(invokeCommand).mockReset();
});

it.each([
  false,
  true,
])("progresses alongside scoped media polling and fences a replaced draft (%s)", async (replaceDraft) => {
  vi.useFakeTimers({
    toFake: [
      "setTimeout",
      "clearTimeout",
      "setInterval",
      "clearInterval",
      "performance",
    ],
  });
  let admitted: Extract<SettingsAction, { action: "acquire" }> | undefined;
  let microphoneRequest: string | undefined;
  let revision = 0;
  let mediaReads = 0;
  const release = vi.fn();
  vi.mocked(invokeCommand).mockImplementation(async (_command, args) => {
    const action = args?.action as SettingsAction;
    if (action.action === "choices")
      return {
        result: "choices",
        value: {
          category: action.category,
          generation: "devices",
          supported_kinds: ["binding_listen", "capture_test"],
          admission_health: "available",
          entries:
            action.category === "gamepad" || action.category === "audio_input"
              ? [
                  {
                    id:
                      action.category === "gamepad" ? "throttle" : "microphone",
                    label:
                      action.category === "gamepad" ? "Throttle" : "Microphone",
                    availability: "available",
                    is_default: false,
                  },
                ]
              : [],
        },
      };
    if (action.action === "acquire") {
      const binding = action.parameters.kind === "binding_listen";
      if (binding) admitted = action;
      else microphoneRequest = action.acquire_request_id;
      return {
        result: "lease",
        value: {
          lease_id: binding ? "current-binding" : "current-microphone",
          acquire_request_id: action.acquire_request_id,
          kind: action.parameters.kind,
          admission: "accepted",
          remaining_ms: 30_000,
          maximum_remaining_ms: 300_000,
        },
      };
    }
    if (action.action === "release") {
      release(action.lease_id);
      return { result: "released", value: null };
    }
    if (action.action !== "lease_read") throw new Error("Unexpected action");
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    const leases: LeaseStatus[] = [];
    if (microphoneRequest) {
      ++mediaReads;
      leases.push({
        lease_id: "current-microphone",
        acquire_request_id: microphoneRequest,
        kind: "capture_test",
        state: "running",
        outcome: "pending",
        reason: null,
        cleanup: "not_started",
        remaining_ms: 30_000,
        maximum_remaining_ms: 300_000,
        result: { rms: mediaReads / 100, peak: 1 },
      });
    }
    if (admitted?.parameters.kind === "binding_listen") {
      const parameters = admitted.parameters.parameters;
      const candidate: LeaseStatus = {
        lease_id: "current-binding",
        acquire_request_id: admitted.acquire_request_id,
        kind: "binding_listen",
        state: "retired",
        outcome: "succeeded",
        reason: null,
        cleanup: "confirmed",
        remaining_ms: 0,
        maximum_remaining_ms: 0,
        result: {
          draft_id: parameters.draft_id,
          aircraft_key: parameters.aircraft_key,
          slot: parameters.slot,
          expected_revision: parameters.expected_revision,
          candidate: {
            button: {
              device_uuid: "backend",
              device_name: "Throttle",
              button_code: 18,
            },
            display_name: "Button 18",
          },
        },
      };
      // An all-leases snapshot must not select an unrelated retained result.
      leases.push(
        { ...candidate, acquire_request_id: "old-acquisition" },
        { ...candidate, lease_id: "old-binding" },
      );
      if (performance.now() >= 1000) leases.push(candidate);
    }
    return { result: "lease_status", value: { revision: ++revision, leases } };
  });
  const adapter = settingsAdapter("visible-session", () => true);
  const accept = vi.fn();
  const props = {
    adapter,
    aircraft: "F-14",
    draft: {},
    revision: "aircraft-revision",
    disabled: false,
    accept,
  };
  const view = render(
    <>
      <MicrophoneTest adapter={adapter} />
      <GamepadBinding {...props} />
    </>,
  );
  await act(async () => {});
  fireEvent.change(screen.getByLabelText("Test microphone"), {
    target: { value: "microphone" },
  });
  await act(async () => {
    fireEvent.click(
      screen.getByRole("button", { name: "Start microphone test" }),
    );
  });
  // Establish null polling, then offset binding by 100ms from its first tick.
  await act(async () => {
    await vi.advanceTimersByTimeAsync(350);
  });
  fireEvent.change(screen.getByLabelText("Controller"), {
    target: { value: "throttle" },
  });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Listen for binding" }));
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(500);
  });
  expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
  if (replaceDraft)
    view.rerender(
      <>
        <MicrophoneTest adapter={adapter} />
        <GamepadBinding {...props} draft={{ replaced: true }} />
      </>,
    );
  await act(async () => {
    await vi.advanceTimersByTimeAsync(1500);
  });
  expect(mediaReads).toBeGreaterThan(5);
  expect(
    screen.getByText(/Microphone test is receiving audio levels\./),
  ).toBeVisible();
  if (replaceDraft) {
    expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
    expect(release).toHaveBeenCalledWith("current-binding");
    expect(accept).not.toHaveBeenCalled();
  } else {
    fireEvent.click(screen.getByRole("button", { name: "Accept binding" }));
    expect(accept).toHaveBeenCalledWith({
      slot: "TX1",
      binding: {
        device_uuid: "backend",
        device_name: "Throttle",
        button_code: 18,
        display_name: "Button 18",
      },
    });
  }
});
