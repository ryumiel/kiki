import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { AudioStatusPanel } from "../components/AudioStatusPanel";
import type { AudioStatusSnapshot } from "../contracts/AudioStatusSnapshot";

const observe = vi.hoisted(() => vi.fn());
vi.mock("../core/audioStatusObservation", () => ({
  observeAudioStatus: observe,
}));
const value: AudioStatusSnapshot = {
  sequence: 1,
  status: "current",
  observed_at_ms: 1000,
  session: "not_requested",
  input_routes: [],
  output_routes: ["Speaker"],
  output_volume: 0.5,
  category: "AVAudioSessionCategorySoloAmbient",
  mode: "AVAudioSessionModeDefault",
  engine: "uninitialized",
  engine_running: null,
  input_voice_processing: null,
  output_voice_processing: null,
  input_muted: null,
  agc_enabled: null,
};
afterEach(() => {
  cleanup();
  observe.mockReset();
  vi.restoreAllMocks();
});
it("shows unknown native state and defensively clears malformed paused data/errors", () => {
  observe.mockReturnValue(vi.fn());
  render(<AudioStatusPanel />);
  fireEvent.click(screen.getByText("Audio status"));
  act(() => observe.mock.calls[0][0](value));
  expect(screen.getByText("Uninitialized")).toBeTruthy();
  expect(screen.getAllByText("Unknown")).toHaveLength(5);
  expect(screen.getByText("50%")).toBeTruthy();
  act(() =>
    observe.mock.calls[0][0]({
      ...value,
      sequence: 2,
      engine: "initialized",
      engine_running: false,
    }),
  );
  expect(screen.getByText("No")).toBeTruthy();
  // Deliberately malformed defensive case: the backend clears noncurrent
  // metadata. Retaining prior CURRENT fields here must not make UI render them.
  act(() =>
    observe.mock.calls[0][0]({ ...value, sequence: 3, status: "paused" }),
  );
  expect(screen.getByText("Observation paused")).toBeTruthy();
  expect(screen.queryByText("50%")).toBeNull();
  act(() => observe.mock.calls[0][1]());
  expect(screen.getByText("Observation unavailable")).toBeTruthy();
});
it("resubscribes on foreground, cleans listeners and rejects previous-generation work", () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  const stop = vi.fn();
  observe.mockReturnValue(stop);
  const { unmount } = render(<AudioStatusPanel />);
  const old = observe.mock.calls[0][0];
  act(() => old(value));
  hidden.mockReturnValue(true);
  fireEvent(document, new Event("visibilitychange"));
  expect(stop).toHaveBeenCalledOnce();
  expect(screen.getByText("Observation paused")).toBeTruthy();
  act(() => old({ ...value, sequence: 99 }));
  expect(screen.queryByText("50%")).toBeNull();
  hidden.mockReturnValue(false);
  fireEvent(document, new Event("visibilitychange"));
  expect(observe).toHaveBeenCalledTimes(2);
  act(() => observe.mock.calls[1][0]({ ...value, sequence: 2 }));
  expect(screen.getByText("50%")).toBeTruthy();
  unmount();
  expect(stop).toHaveBeenCalledTimes(2);
});
