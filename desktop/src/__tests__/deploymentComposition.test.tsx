import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import App from "../App";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

afterEach(() => {
  cleanup();
  invoke.mockReset();
});

const bootstrap = {
  current_mode: "rio_client",
  pending_restart_mode: null,
  restart_required: false,
  error: null,
  config_path: "/tmp/kiki/config/desktop-client.json",
};
const client = {
  endpoint: "/tmp/kiki/runtime/rio-client/control.sock",
  service_ready: false,
  authorized: false,
  provider_ready: false,
  input_ready: false,
  output_ready: false,
  core_ready: false,
  operation_active: false,
  operation_generation: 0,
  ptt_pressed: false,
  selected_input: null,
  selected_output: null,
  available_inputs: [],
  available_outputs: [],
  transcript: [],
  observed_actions: [],
  recovery: "Transport pending #303",
  restart_required: false,
};

describe("deployment composition", () => {
  it("routes client mode without invoking Core hydration and shows denial reasons", async () => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "get_client_snapshot") return Promise.resolve(client);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(
      await screen.findByText("Rio client", { selector: "h1" }),
    ).toBeDefined();
    expect(await screen.findByText(/Transport pending #303/)).toBeDefined();
    expect(
      screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(screen.getByText(/Core and Rio runtime controls/)).toBeDefined();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "get_client_snapshot",
    ]);
  });

  it("shows invalid bootstrap without Core hydration", async () => {
    invoke.mockResolvedValueOnce({
      ...bootstrap,
      current_mode: null,
      error: "Invalid deployment_mode",
    });
    render(<App />);
    expect(await screen.findByText(/Invalid deployment_mode/)).toBeDefined();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual(["get_bootstrap"]);
  });

  it("retains running mode and restart notice after mode save", async () => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "get_client_snapshot") return Promise.resolve(client);
      if (command === "save_deployment_mode")
        return Promise.resolve({
          ...bootstrap,
          pending_restart_mode: "local_runtime",
          restart_required: true,
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    fireEvent.change(await screen.findByLabelText("Mode after restart"), {
      target: { value: "local_runtime" },
    });
    await waitFor(() =>
      expect(screen.getByText(/Restart Kiki to apply/)).toBeDefined(),
    );
    expect(screen.getByText("Rio client", { selector: "h1" })).toBeDefined();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "get_client_snapshot",
      "save_deployment_mode",
    ]);
  });
});
