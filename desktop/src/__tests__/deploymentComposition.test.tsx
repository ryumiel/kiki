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
  conversation_mode: null,
  core_applicable: null,
  operation_active: false,
  operation_generation: 0,
  ptt_pressed: false,
  selected_input: null,
  selected_output: null,
  available_inputs: [],
  available_outputs: [],
  transcript: [],
  observed_actions: [],
  recovery:
    "Rio unavailable; start the separately configured native Rio service",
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
    expect(await screen.findByText(/Rio unavailable/)).toBeDefined();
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

  it("permits initial Start before provider readiness and keeps a delayed rejection visible", async () => {
    let rejectStart: (reason: Error) => void = () => {};
    const ready = {
      ...client,
      service_ready: true,
      authorized: true,
      input_ready: true,
      output_ready: true,
      selected_input: "mic",
      selected_output: "speaker",
      available_inputs: ["mic"],
      available_outputs: ["speaker"],
      recovery: "Rio media ready; Start is available",
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "get_client_snapshot") return Promise.resolve(ready);
      if (command === "client_start")
        return new Promise((_resolve, reject) => {
          rejectStart = reject;
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const start = await screen.findByRole("button", { name: "Start" });
    await waitFor(() => expect(start.hasAttribute("disabled")).toBe(false));
    fireEvent.click(start);
    await new Promise((resolve) => setTimeout(resolve, 260));
    rejectStart(new Error("Rio not_ready: configure_native_provider"));
    expect(await screen.findByRole("alert")).toHaveProperty(
      "textContent",
      expect.stringContaining("configure_native_provider"),
    );
  });

  it("releases a pending press on pointer cancel", async () => {
    const active = {
      ...client,
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "get_client_snapshot") return Promise.resolve(active);
      if (command === "client_ptt") return Promise.resolve(active);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    fireEvent.pointerDown(ptt);
    fireEvent.pointerCancel(ptt);
    await waitFor(() =>
      expect(
        invoke.mock.calls
          .filter(([name]) => name === "client_ptt")
          .map(([, args]) => args),
      ).toEqual([{ pressed: true }, { pressed: false }]),
    );
  });

  it("releases keyboard PTT when focus leaves its button before keyup", async () => {
    const active = {
      ...client,
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "get_client_snapshot") return Promise.resolve(active);
      if (command === "client_ptt") return Promise.resolve(active);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    ptt.focus();
    fireEvent.keyDown(ptt, { key: " " });
    fireEvent.keyDown(ptt, { key: "Tab" });
    const selector = screen.getByLabelText("Mode after restart");
    selector.focus();
    expect(document.activeElement).toBe(selector);
    fireEvent.keyUp(selector, { key: " " });
    await waitFor(() =>
      expect(
        invoke.mock.calls
          .filter(([name]) => name === "client_ptt")
          .map(([, args]) => args),
      ).toEqual([{ pressed: true }, { pressed: false }]),
    );
  });

  it("refreshes an observed attachment fault without a local runtime call", async () => {
    let healthy = true;
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "get_client_snapshot")
        return Promise.resolve(
          healthy
            ? {
                ...client,
                service_ready: true,
                authorized: true,
                input_ready: true,
                output_ready: true,
                recovery: "Rio media ready; Start is available",
              }
            : { ...client, recovery: "Rio heartbeat timed out" },
        );
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(await screen.findByText(/Rio media ready/)).toBeDefined();
    healthy = false;
    expect(await screen.findByText(/Rio heartbeat timed out/)).toBeDefined();
    expect(
      invoke.mock.calls.every(([name]) =>
        ["get_bootstrap", "get_client_snapshot"].includes(name),
      ),
    ).toBe(true);
  });
});
