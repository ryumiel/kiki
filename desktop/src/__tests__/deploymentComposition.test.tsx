import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import type { NativeStateIdentity } from "../contracts/NativeStateIdentity";
import type { ClientSnapshot } from "../core/deploymentApi";

vi.mock("@ionic/react", () => import("./ionicMock"));
vi.stubGlobal(
  "ResizeObserver",
  class {
    observe() {}
    disconnect() {}
  },
);

const invoke = vi.hoisted(() => vi.fn());
let listener:
  | ((event: { payload: { identity: NativeStateIdentity } }) => void)
  | undefined;
let identity: NativeStateIdentity | undefined;
let generation = 0;
let revision = 0;

function invalidate() {
  if (identity) listener?.({ payload: { identity } });
}

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (event: string, handler: typeof listener) => {
    if (event !== "native-state-dirty") throw new Error("unexpected event");
    listener = handler;
    return async () => {
      listener = undefined;
    };
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string, args?: Record<string, unknown>) => {
    if (command === "subscribe_native_state") {
      const id = String(++generation);
      identity = {
        target_id: "target",
        worker_instance_id: "worker",
        rio_attachment_id: "attachment",
        connection_id: id,
        subscription_id: id,
      };
      return { identity };
    }
    if (command === "unsubscribe_native_state") {
      identity = undefined;
      return;
    }
    if (command === "read_native_state") {
      const source = identity;
      const snapshot = await invoke(command, args);
      return { identity: source, revision: ++revision, snapshot };
    }
    const result = await invoke(command, args);
    if (command.startsWith("client_")) invalidate();
    return result;
  },
}));

beforeEach(() => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  invoke.mockReset();
  vi.restoreAllMocks();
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
  device_names: {},
  transcript: [],
  observed_actions: [],
  recovery:
    "Rio unavailable; start the separately configured native Rio service",
  restart_required: false,
};

describe("deployment composition", () => {
  it("starts only when foregrounded and resumes after visibility without focus", async () => {
    vi.mocked(document.hasFocus).mockReturnValue(false);
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") return client;
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByRole("heading", { name: "Rio client" });
    await waitFor(() => expect(document.hasFocus).toHaveBeenCalled());
    expect(invoke.mock.calls.map(([name]) => name)).toEqual(["get_bootstrap"]);
    fireEvent.focus(window);
    await screen.findByText(client.recovery);

    hidden.mockReturnValue(true);
    fireEvent(document, new Event("visibilitychange"));
    expect(screen.queryByText(client.recovery)).toBeNull();
    hidden.mockReturnValue(false);
    await act(async () => {
      fireEvent(document, new Event("visibilitychange"));
    });
    expect(await screen.findByText(client.recovery)).toBeDefined();
    expect(
      invoke.mock.calls.filter(([name]) => name === "read_native_state"),
    ).toHaveLength(2);
  });

  it("keeps the transcript reading position while the same source is paused", async () => {
    const snapshot: ClientSnapshot = {
      ...client,
      transcript: [{ id: "retained", role: "rio", text: "Retained message" }],
    };
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") return snapshot;
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText("Retained message");
    const scroll = await screen.findByRole("region", {
      name: "Conversation transcript",
    });
    Object.defineProperties(scroll, {
      scrollHeight: { value: 1_000 },
      clientHeight: { value: 100 },
    });
    scroll.scrollTop = 100;
    fireEvent.scroll(scroll);
    expect(
      screen.getByRole("button", { name: "Jump to latest" }),
    ).toBeDefined();

    fireEvent.blur(window);
    expect(screen.getByText("Retained message")).toBeDefined();
    expect(
      screen.getByRole("button", { name: "Jump to latest" }),
    ).toBeDefined();
    fireEvent.focus(window);
    await waitFor(() =>
      expect(
        invoke.mock.calls.filter(([name]) => name === "read_native_state"),
      ).toHaveLength(2),
    );
    expect(
      screen.getByRole("button", { name: "Jump to latest" }),
    ).toBeDefined();
  });

  it("connects a configured mobile Host idle and never starts on permission or recovery", async () => {
    const idle: ClientSnapshot = {
      ...client,
      endpoint: "tcp://192.0.2.1:7202",
      service_ready: true,
      authorized: true,
      input_ready: true,
      output_ready: true,
      conversation_mode: "general",
      core_applicable: false,
    };
    let snapshot: ClientSnapshot = client;
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap")
        return Promise.resolve({
          ...bootstrap,
          config_path: "ios-client-only",
        });
      if (command === "read_native_state") return Promise.resolve(snapshot);
      if (command === "client_connect") {
        snapshot = idle;
        return Promise.resolve(snapshot);
      }
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText(client.recovery);
    const endpoint = screen.getByLabelText("Rio Host");
    fireEvent.change(endpoint, { target: { value: idle.endpoint } });
    fireEvent.click(screen.getByRole("button", { name: "Connect / Recover" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_connect", {
        endpoint: idle.endpoint,
      }),
    );
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
      ).toBe(false),
    );
    expect(
      invoke.mock.calls.filter(([name]) => name === "read_native_state"),
    ).toHaveLength(2);
    expect(
      screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
    ).toBe(false);
    expect(
      screen.getByRole("button", { name: "PTT" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(
      invoke.mock.calls.some(
        ([name]) => name === "client_start" || name === "client_ptt",
      ),
    ).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(
      screen.queryByRole("heading", { name: "Deployment mode" }),
    ).toBeNull();
  });

  it("settles held PTT when Connect fails without replacing the attachment", async () => {
    let active = {
      ...client,
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      conversation_mode: "general",
      core_applicable: false,
      operation_active: true,
    };
    invoke.mockImplementation(
      (command: string, args?: { pressed?: boolean }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") return Promise.resolve(active);
        if (command === "client_ptt") {
          active = { ...active, ptt_pressed: args?.pressed ?? false };
          return Promise.resolve(active);
        }
        if (command === "client_connect")
          return Promise.reject({ message: "Invalid Rio Host" });
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    fireEvent.pointerDown(ptt);
    await waitFor(() => expect(ptt.getAttribute("aria-pressed")).toBe("true"));
    const endpoint = screen.getByLabelText("Rio Host");
    fireEvent.change(endpoint, { target: { value: "tcp://localhost:7202" } });
    const form = endpoint.closest("form");
    if (!form) throw new Error("Missing Rio Host form");
    fireEvent.submit(form);
    expect(await screen.findByRole("alert")).toHaveProperty(
      "textContent",
      "Invalid Rio Host",
    );
    fireEvent.pointerUp(ptt);
    await waitFor(() =>
      expect(
        invoke.mock.calls
          .filter(([name]) => name === "client_ptt")
          .map(([, args]) => args?.pressed),
      ).toEqual([true, false]),
    );
    expect(active.ptt_pressed).toBe(false);
  });

  it("presents endpoint admission/storage errors and leaves Start unavailable", async () => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") return Promise.resolve(client);
      if (command === "client_connect")
        return Promise.reject({
          message: "Cannot save endpoint configuration",
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    fireEvent.change(await screen.findByLabelText("Rio Host"), {
      target: { value: "tcp://192.0.2.1:7202" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Connect / Recover" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "Cannot save endpoint configuration",
    );
    expect(
      screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(invoke.mock.calls.some(([name]) => name === "client_start")).toBe(
      false,
    );
  });

  it.each([
    [
      false,
      false,
      "Rio is unavailable. Start the separately configured native Rio service",
    ],
    [
      true,
      true,
      "Rio provider unavailable. Check credentials/authentication in Rio, then explicitly Start a new operation.",
    ],
    [
      true,
      false,
      "Client media unavailable. Check microphone permission and input/output devices, then explicitly Start a new operation.",
    ],
  ])("shows actionable recovery without resuming or launching services", async (service, media, recovery) => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state")
        return Promise.resolve({
          ...client,
          service_ready: service,
          authorized: service,
          conversation_mode: service ? "general" : null,
          core_applicable: service ? false : null,
          input_ready: media,
          output_ready: media,
          recovery,
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(await screen.findByText(recovery)).toBeDefined();
    expect(
      screen.getByRole("button", { name: "PTT" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(
      screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
    ).toBe(!(service && media));
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "read_native_state",
    ]);
  });

  it.each([
    ["general", false, false, "not applicable"],
    ["training", false, false, "not applicable"],
    ["dcs", true, false, "unavailable"],
    ["dcs", true, true, "ready"],
  ] as const)("presents %s from Rio with applicable Core feedback", async (mode, applicable, coreReady, label) => {
    const ready: ClientSnapshot = {
      ...client,
      service_ready: true,
      authorized: true,
      input_ready: true,
      output_ready: true,
      core_ready: coreReady,
      conversation_mode: mode,
      core_applicable: applicable,
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") return Promise.resolve(ready);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(
      await screen.findByLabelText(
        `Conversation mode: ${mode === "training" ? "Training" : mode === "general" ? "General" : "DCS"}`,
      ),
    ).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByText(`Core actions: ${label}`)).toBeDefined();
    expect(
      screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
    ).toBe(false);
    expect(
      screen.getByRole("button", { name: "PTT" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(!!screen.queryByRole("heading", { name: "Observed actions" })).toBe(
      mode === "dcs",
    );
    expect(screen.getByRole("heading", { name: "Transcript" })).toBeDefined();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "read_native_state",
    ]);
  });

  it.each([
    { conversation_mode: null, core_applicable: null },
    { conversation_mode: "general", core_applicable: true },
    { conversation_mode: "dcs", core_applicable: false },
    { conversation_mode: "general", core_applicable: false, authorized: false },
    {
      conversation_mode: "general",
      core_applicable: false,
      service_ready: false,
    },
  ])("never infers usable General from unknown or invalid attachment %j", async (projection) => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state")
        return Promise.resolve({
          ...client,
          service_ready: true,
          authorized: true,
          provider_ready: true,
          input_ready: true,
          output_ready: true,
          operation_active: true,
          ...projection,
          recovery:
            "Rio native client handshake is incompatible. Update both Rio and the client",
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(await screen.findByText(/Update both Rio/)).toBeDefined();
    expect(screen.getByLabelText(/Conversation mode: Unknown/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByText("Core actions: unknown")).toBeDefined();
    for (const name of ["Start", "PTT"])
      expect(
        screen.getByRole("button", { name }).hasAttribute("disabled"),
      ).toBe(true);
  });

  it("runs General voice controls and recovers only through explicit fresh Start", async () => {
    let current: ClientSnapshot = {
      ...client,
      service_ready: true,
      authorized: true,
      input_ready: true,
      output_ready: true,
      conversation_mode: "general",
      core_applicable: false,
      recovery: "Rio media ready; Start is available",
    };
    invoke.mockImplementation(
      (command: string, args?: { pressed: boolean }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state")
          return Promise.resolve({ ...current });
        if (command === "client_start")
          current = {
            ...current,
            operation_active: true,
            operation_generation: current.operation_generation + 1,
            provider_ready: true,
            recovery: "Voice operation ready",
          };
        else if (command === "client_ptt")
          current = { ...current, ptt_pressed: args?.pressed ?? false };
        else if (command === "client_end")
          current = {
            ...current,
            operation_active: false,
            ptt_pressed: false,
            provider_ready: false,
          };
        else throw new Error(`unexpected command: ${command}`);
        return Promise.resolve({ ...current });
      },
    );
    render(<App />);
    const start = await screen.findByRole("button", { name: "Start" });
    const ptt = screen.getByRole("button", { name: "PTT" });
    await waitFor(() => expect(start.hasAttribute("disabled")).toBe(false));
    fireEvent.click(start);
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    fireEvent.pointerDown(ptt);
    fireEvent.pointerUp(ptt);
    await waitFor(() =>
      expect(
        invoke.mock.calls.filter(([name]) => name === "client_ptt"),
      ).toHaveLength(2),
    );
    fireEvent.click(screen.getByRole("button", { name: "End" }));
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(true));
    current = {
      ...current,
      service_ready: false,
      authorized: false,
      conversation_mode: null,
      core_applicable: null,
      recovery:
        "Rio is unavailable; start the separately configured native Rio service",
    };
    invalidate();
    expect(await screen.findByText(/Rio is unavailable/)).toBeDefined();
    current = {
      ...current,
      service_ready: true,
      authorized: true,
      conversation_mode: "general",
      core_applicable: false,
      recovery: "Rio media ready; Start is available",
    };
    invalidate();
    expect(await screen.findByText(/Rio media ready/)).toBeDefined();
    expect(
      invoke.mock.calls.filter(([name]) => name === "client_start"),
    ).toHaveLength(1);
    expect(ptt.hasAttribute("disabled")).toBe(true);
    fireEvent.click(start);
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    expect(current.operation_generation).toBe(2);
    expect(
      invoke.mock.calls.every(([name]) =>
        [
          "get_bootstrap",
          "read_native_state",
          "client_start",
          "client_end",
          "client_ptt",
        ].includes(name),
      ),
    ).toBe(true);
  });

  it.each([
    "input_ready",
    "output_ready",
    "restart_required",
  ] as const)("gates General controls on %s", async (field) => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state")
        return Promise.resolve({
          ...client,
          service_ready: true,
          authorized: true,
          provider_ready: true,
          input_ready: true,
          output_ready: true,
          operation_active: true,
          conversation_mode: "general",
          core_applicable: false,
          [field]: field === "restart_required",
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByLabelText("Conversation mode: General");
    for (const name of ["Start", "PTT"])
      expect(
        screen.getByRole("button", { name }).hasAttribute("disabled"),
      ).toBe(true);
    expect(
      screen.getByRole("button", { name: "End" }).hasAttribute("disabled"),
    ).toBe(false);
  });

  it("routes client mode without invoking Core hydration and shows denial reasons", async () => {
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") return Promise.resolve(client);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(
      await screen.findByRole("heading", { name: "Rio client" }),
    ).toBeDefined();
    expect(await screen.findByText(/Rio unavailable/)).toBeDefined();
    expect(
      screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
    ).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(screen.getByText(/Core and Rio runtime controls/)).toBeDefined();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "read_native_state",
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
      if (command === "read_native_state") return Promise.resolve(client);
      if (command === "save_deployment_mode")
        return Promise.resolve({
          ...bootstrap,
          pending_restart_mode: "local_runtime",
          restart_required: true,
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    fireEvent.change(await screen.findByLabelText("Mode after restart"), {
      target: { value: "local_runtime" },
    });
    await waitFor(() =>
      expect(
        screen.getAllByText(/Restart Kiki to apply/).length,
      ).toBeGreaterThan(0),
    );
    expect(screen.getByRole("heading", { name: "Rio client" })).toBeDefined();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "read_native_state",
      "save_deployment_mode",
    ]);
  });

  it("permits initial Start before provider readiness and keeps a delayed rejection visible", async () => {
    let rejectStart: (reason: Error) => void = () => {};
    const ready = {
      ...client,
      service_ready: true,
      authorized: true,
      conversation_mode: "dcs",
      core_applicable: true,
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
      if (command === "read_native_state") return Promise.resolve(ready);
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
      conversation_mode: "dcs",
      core_applicable: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") return Promise.resolve(active);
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
      conversation_mode: "dcs",
      core_applicable: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") return Promise.resolve(active);
      if (command === "client_ptt") return Promise.resolve(active);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    ptt.focus();
    fireEvent.keyDown(ptt, { key: " " });
    fireEvent.keyDown(ptt, { key: "Tab" });
    const selector = screen.getByRole("button", { name: "Settings" });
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

  it("does not report transmission before PTT admission and clears a rejected request", async () => {
    let rejectPress: (reason: Error) => void = () => {};
    const active = {
      ...client,
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
      conversation_mode: "training",
      core_applicable: false,
    };
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") return Promise.resolve(active);
      if (command === "client_ptt")
        return new Promise((_resolve, reject) => {
          rejectPress = reject;
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    fireEvent.pointerDown(ptt);
    expect(screen.getByText("Requesting…")).toBeDefined();
    expect(ptt.getAttribute("aria-pressed")).toBe("false");
    rejectPress(new Error("PTT admission rejected"));
    expect(await screen.findByRole("alert")).toHaveProperty(
      "textContent",
      "PTT admission rejected",
    );
    expect(screen.getByText("Hold to talk")).toBeDefined();
  });

  it("refreshes an observed attachment fault without a local runtime call", async () => {
    let healthy = true;
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state")
        return Promise.resolve(
          healthy
            ? {
                ...client,
                service_ready: true,
                authorized: true,
                conversation_mode: "dcs",
                core_applicable: true,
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
    invalidate();
    expect(await screen.findByText(/Rio heartbeat timed out/)).toBeDefined();
    expect(
      invoke.mock.calls.every(([name]) =>
        ["get_bootstrap", "read_native_state"].includes(name),
      ),
    ).toBe(true);
  });
});

it.each([
  [
    true,
    false,
    "End the session on the conversation screen to change audio devices.",
  ],
  [false, true, "Restart Kiki to change audio devices."],
  [false, false, null],
])("names Settings and explains device availability (%s, %s)", async (active, restart, hint) => {
  invoke.mockImplementation(async (command: string) => {
    if (command === "get_bootstrap")
      return { ...bootstrap, restart_required: restart };
    if (command === "read_native_state")
      return {
        ...client,
        operation_active: active,
        selected_input: "coreaudio:BuiltInMicrophoneDevice",
        selected_output: "coreaudio:BuiltInSpeakerDevice",
        available_inputs: ["coreaudio:BuiltInMicrophoneDevice"],
        available_outputs: ["coreaudio:BuiltInSpeakerDevice"],
        device_names: {
          "coreaudio:BuiltInMicrophoneDevice": "MacBook Air Microphone",
          "coreaudio:BuiltInSpeakerDevice": "MacBook Air Speakers",
        },
      };
    throw new Error(`unexpected command: ${command}`);
  });
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  expect(
    screen.getByRole("dialog", { name: "Conversation settings" }),
  ).toBeDefined();
  await screen.findByRole("option", { name: "MacBook Air Microphone" });
  expect(
    screen
      .getByRole("button", { name: "Connect / Recover" })
      .hasAttribute("disabled"),
  ).toBe(restart);
  if (hint) expect(screen.getByText(hint)).toBeDefined();
  expect(screen.getByLabelText("Input device").hasAttribute("disabled")).toBe(
    active || restart,
  );
  for (const option of screen.getAllByRole("option", { name: "Unavailable" })) {
    expect(option.hasAttribute("disabled")).toBe(true);
  }
  fireEvent.click(screen.getByRole("button", { name: "Done" }));
  expect(screen.queryByRole("dialog")).toBeNull();
});
