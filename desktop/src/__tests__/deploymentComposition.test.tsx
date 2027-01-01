import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import { useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "../App";
import type { NativeOwnedEffectRequest } from "../contracts/NativeOwnedEffectRequest";
import type { NativeStateIdentity } from "../contracts/NativeStateIdentity";
import type { Request as CharacterRequest } from "../core/characterReceiver";
import { retireDcsDocument } from "../core/dcsObservation";
import type { ClientSnapshot, FrontendView } from "../core/deploymentApi";

vi.mock("@ionic/react", () => import("./ionicMock"));
beforeEach(() => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

const invoke = vi.hoisted(() => vi.fn());
const frontendSelection = vi.fn<() => { last_view: FrontendView | null }>(
  () => ({ last_view: null }),
);
const openFrontendSettings = vi.fn(() => "selection-grant");
const observationCalls: Array<[string, Record<string, unknown> | undefined]> =
  [];
let identity: NativeStateIdentity | undefined;
let generation = 0;
let revision = 0;
let attachmentEpoch = 1;
let attachmentId: string | null = "attachment";
let holdUnsubscribe: Promise<void> | undefined;

function invalidate() {
  if (identity)
    window.dispatchEvent(
      new CustomEvent("native-state-dirty", { detail: { identity } }),
    );
}

async function observeWithTestClock(ms: number, trigger: () => void) {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    await act(async () => {
      trigger();
      await vi.advanceTimersByTimeAsync(ms);
    });
  } finally {
    vi.useRealTimers();
  }
}

vi.mock("@tauri-apps/api/webviewWindow", () => ({
  getCurrentWebviewWindow: () => ({ label: "main" }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ listen: async () => () => {} }),
}));
vi.mock("@tauri-apps/api/core", () => ({
  Channel: class {
    constructor(readonly onmessage: (message: null) => void) {}
  },
  invoke: async (command: string, args?: Record<string, unknown>) => {
    if (command === "get_frontend_selection") return frontendSelection();
    if (command === "get_settings_presentation_visibility")
      return { visible: true, revision: 0 };
    if (command === "open_frontend_settings") return openFrontendSettings();
    if (command === "retire_settings_view") return;
    if (
      [
        "subscribe_native_state",
        "read_native_state",
        "unsubscribe_native_state",
      ].includes(command)
    ) {
      observationCalls.push([command, args]);
    }
    if (command === "subscribe_native_state") {
      if (identity) throw new Error("already subscribed");
      const id = String(++generation);
      identity = {
        target_id: "target",
        worker_instance_id: "worker",
        rio_attachment_id: attachmentId,
        connection_id: `${id}:${attachmentEpoch}`,
        subscription_id: id,
      };
      return { identity };
    }
    if (command === "unsubscribe_native_state") {
      if (!identity || args?.subscriptionId !== identity.subscription_id)
        throw new Error("unexpected unsubscribe identity");
      await holdUnsubscribe;
      identity = undefined;
      return;
    }
    if (command === "read_native_state") {
      if (!identity || args?.subscriptionId !== identity.subscription_id)
        throw new Error("unexpected read identity");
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
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
});

afterEach(async () => {
  cleanup();
  await new Promise((resolve) => setTimeout(resolve, 0));
  invoke.mockReset();
  frontendSelection.mockReset();
  openFrontendSettings.mockClear();
  holdUnsubscribe = undefined;
  attachmentEpoch = 1;
  attachmentId = "attachment";
  observationCalls.length = 0;
  vi.restoreAllMocks();
});

const bootstrap = {
  current_mode: "rio_client",
  pending_restart_mode: null,
  restart_required: false,
  error: null,
  config_path: "/tmp/kiki/config/frontend.json",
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

const v4Client = { ...client, endpoint: "managed://local-rio" };
const v4Ready = {
  ...v4Client,
  service_ready: true,
  authorized: true,
  input_ready: true,
  output_ready: true,
  conversation_mode: "general",
  core_applicable: false,
  recovery: "Rio media ready; Start is available",
} satisfies ClientSnapshot;
const v4Active = {
  ...v4Ready,
  provider_ready: true,
  operation_active: true,
  operation_generation: 1,
  recovery: "Voice operation ready",
};

function voiceCalls() {
  return invoke.mock.calls
    .filter(([name]) => name === "client_owned_effect" || name === "client_end")
    .map(([name, args]) => (name === "client_end" ? name : args.request));
}

describe("deployment composition", () => {
  it("observes a visible iOS document at launch and after foregrounding without focus", async () => {
    vi.mocked(document.hasFocus).mockReturnValue(false);
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap")
        return { ...bootstrap, config_path: "ios-client-only" };
      if (command === "read_native_state") return client;
      throw new Error(`unexpected command: ${command}`);
    });

    render(<App />);
    await screen.findByText(client.recovery);

    fireEvent.blur(window);
    expect(screen.getByText(client.recovery)).toBeVisible();
    hidden.mockReturnValue(true);
    fireEvent(document, new Event("visibilitychange"));
    expect(screen.queryByText(client.recovery)).toBeNull();
    await waitFor(() => expect(identity).toBeUndefined());

    hidden.mockReturnValue(false);
    fireEvent(document, new Event("visibilitychange"));
    await screen.findByText(client.recovery);
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "read_native_state",
      "read_native_state",
    ]);
  });

  it("starts only when foregrounded and resumes after visibility without focus", async () => {
    vi.mocked(document.hasFocus).mockReturnValue(false);
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    let rejectRead: (cause: Error) => void = () => {};
    let reads = 0;
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command !== "read_native_state")
        throw new Error(`unexpected command: ${command}`);
      if (++reads === 2)
        return new Promise((_resolve, reject) => {
          rejectRead = reject;
        });
      return client;
    });
    const starts = () =>
      observationCalls.filter(([name]) => name === "subscribe_native_state");
    // Commit the bootstrapped view and its focus listener before delivering focus.
    await act(async () => {
      render(<App />);
    });
    expect(screen.getByRole("heading", { name: "Rio client" })).toBeVisible();
    expect(starts()).toHaveLength(0);
    await act(async () => fireEvent.focus(window));
    await screen.findByText(client.recovery);
    expect(starts()).toHaveLength(1);

    fireEvent.blur(window);
    hidden.mockReturnValue(true);
    fireEvent(document, new Event("visibilitychange"));
    expect(screen.queryByText(client.recovery)).toBeNull();
    hidden.mockReturnValue(false);
    fireEvent(document, new Event("visibilitychange"));
    await waitFor(() => expect(reads).toBe(2));
    fireEvent.focus(window);
    const { nativeStateObservation } = await import(
      "../core/nativeStateObservation"
    );
    nativeStateObservation.retry();
    expect(starts()).toHaveLength(2);
    expect(reads).toBe(2);

    await act(async () => rejectRead(new Error("Observation fixture failed")));
    await screen.findByRole("button", { name: "Retry" });
    fireEvent.focus(window);
    await screen.findByText(client.recovery);
    expect(starts()).toHaveLength(3);
    expect(reads).toBe(3);
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "get_bootstrap",
      "read_native_state",
      "read_native_state",
      "read_native_state",
    ]);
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
      endpoint: "wss://192.0.2.1:7202/voice",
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
      if (command === "client_foreground_activity") return Promise.resolve("7");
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
        foregroundActivity: "7",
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
      invoke.mock.calls.some(([name]) => name === "client_owned_effect"),
    ).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(
      screen.queryByRole("heading", { name: "Deployment mode" }),
    ).toBeNull();
  });

  it.each([
    "permission denied",
    "no results",
    "one host",
    "multiple hosts",
  ])("preserves explicit address handoff and audio enablement in the %s case", async (route) => {
    const address = "192.0.2.1:7202";
    let snapshot: ClientSnapshot = client;
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap")
        return Promise.resolve({
          ...bootstrap,
          config_path: "ios-client-only",
        });
      if (command === "read_native_state") return Promise.resolve(snapshot);
      if (command === "discover_rio_hosts") {
        if (route === "permission denied")
          return Promise.reject("Allow Local Network access.");
        if (route === "no results") return Promise.resolve([]);
        const chosen = { name: "Chosen Rio", address };
        return Promise.resolve(
          route === "one host"
            ? [chosen]
            : [{ name: "Other Rio", address: "192.0.2.2:7202" }, chosen],
        );
      }
      if (command === "client_pair_protected_rio") return Promise.resolve("7");
      if (command === "client_connect") {
        snapshot = {
          ...snapshot,
          endpoint: `wss://${address}/voice`,
          service_ready: true,
          authorized: true,
          input_ready: false,
          output_ready: false,
          conversation_mode: "general",
          core_applicable: false,
        };
        return Promise.resolve(snapshot);
      }
      if (command === "client_enable_audio") return Promise.resolve(snapshot);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText(client.recovery);
    const input = screen.getByLabelText("Rio Host");
    fireEvent.click(screen.getByRole("button", { name: "Find Rio Hosts" }));
    if (route === "one host" || route === "multiple hosts") {
      const chosen = await screen.findByRole("button", {
        name: /Chosen Rio/,
      });
      expect(input).toHaveValue(client.endpoint);
      fireEvent.click(chosen);
    } else {
      await screen.findByText(
        route === "permission denied"
          ? "Allow Local Network access."
          : /No Rio Hosts found/,
      );
      fireEvent.change(input, { target: { value: address } });
    }
    expect(input).toHaveValue(address);
    expect(invoke.mock.calls.map(([name]) => name)).not.toContain(
      "client_pair_protected_rio",
    );
    fireEvent.click(screen.getByRole("button", { name: "Pair with Rio" }));
    expect(invoke).toHaveBeenCalledWith("client_pair_protected_rio", {
      endpoint: address,
    });
    const enable = await screen.findByRole("button", {
      name: "Enable audio",
    });
    expect(invoke).toHaveBeenCalledWith("client_connect", {
      endpoint: address,
      foregroundActivity: "7",
    });
    expect(screen.getByRole("button", { name: "Start" })).toBeDisabled();
    expect(invoke.mock.calls.map(([name]) => name)).not.toContain(
      "client_enable_audio",
    );
    expect(invoke.mock.calls.map(([name]) => name)).not.toContain(
      "client_owned_effect",
    );
    fireEvent.click(enable);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_enable_audio", {
        attachmentId: "attachment",
      }),
    );
  });

  it("requires a fresh Connect after pairing crosses iOS background and foreground", async () => {
    const address = "192.0.2.1:7202";
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    let finishPairing: (activity: string) => void = () => {};
    const pairing = new Promise<string>((resolve) => {
      finishPairing = resolve;
    });
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap")
        return { ...bootstrap, config_path: "ios-client-only" };
      if (command === "read_native_state" || command === "client_connect")
        return client;
      if (command === "client_pair_protected_rio") return pairing;
      if (command === "client_foreground_activity") return "9";
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText(client.recovery);
    fireEvent.change(screen.getByLabelText("Rio Host"), {
      target: { value: address },
    });
    fireEvent.click(screen.getByRole("button", { name: "Pair with Rio" }));
    await screen.findByRole("button", { name: "Pairing…" });

    hidden.mockReturnValue(true);
    fireEvent(document, new Event("visibilitychange"));
    hidden.mockReturnValue(false);
    fireEvent(document, new Event("visibilitychange"));
    await screen.findByText(client.recovery);
    await act(async () => finishPairing("7"));
    expect(invoke.mock.calls.map(([name]) => name)).not.toContain(
      "client_connect",
    );
    fireEvent.change(screen.getByLabelText("Rio Host"), {
      target: { value: address },
    });
    fireEvent.click(screen.getByRole("button", { name: "Connect / Recover" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_connect", {
        endpoint: address,
        foregroundActivity: "9",
      }),
    );
  });

  it("shows a saved iOS TCP rejection until the user selects a paired host", async () => {
    const saved = {
      ...client,
      endpoint: "tcp://192.0.2.2:7202",
      recovery: "Saved tcp:// addresses are no longer supported.",
    };
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap")
        return { ...bootstrap, config_path: "ios-client-only" };
      if (command === "read_native_state") return saved;
      if (command === "client_foreground_activity") return "9";
      if (command === "client_connect") return saved;
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText(saved.recovery);
    const input = screen.getByLabelText("Rio Host");
    expect(input).toHaveValue(saved.endpoint);
    expect(invoke.mock.calls.map(([name]) => name)).not.toContain(
      "client_connect",
    );
    const address = "192.0.2.1:7202";
    fireEvent.change(input, { target: { value: address } });
    fireEvent.click(screen.getByRole("button", { name: "Connect / Recover" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_connect", {
        endpoint: address,
        foregroundActivity: "9",
      }),
    );
  });

  it("settles held PTT when Connect fails without replacing the attachment", async () => {
    let active = v4Active;
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") return Promise.resolve(active);
        if (command === "client_owned_effect") {
          const request = args?.request;
          if (request?.action === "reserve")
            return Promise.resolve({ token: "press-1" });
          active = { ...active, ptt_pressed: request?.action === "begin" };
          return Promise.resolve(null);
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
          .filter(([name]) => name === "client_owned_effect")
          .map(([, args]) => args?.request),
      ).toEqual([
        { action: "reserve", effect: "press" },
        { action: "begin", token: "press-1" },
        { action: "cleanup", token: "press-1" },
      ]),
    );
    expect(active.ptt_pressed).toBe(false);
  });

  it.each([
    "detached",
    "held on failure",
    "released on failure",
    "released before reservation",
  ] as const)("settles v4 Connect with PTT %s", async (outcome) => {
    const active = {
      ...client,
      endpoint:
        outcome === "held on failure"
          ? "wss://127.0.0.1:7202/voice"
          : "ws://127.0.0.1:7202/voice",
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      conversation_mode: "general",
      core_applicable: false,
      operation_active: true,
    };
    let snapshot = active;
    let detach!: () => void;
    const detached = new Promise<void>((resolve) => {
      detach = resolve;
    });
    let resumeObservation!: () => void;
    const observationResumed = new Promise<void>((resolve) => {
      resumeObservation = resolve;
    });
    let delayObservation = false;
    let finishReservation!: (token: { token: string }) => void;
    const delayedReservation = new Promise<{ token: string }>((resolve) => {
      finishReservation = resolve;
    });
    invoke.mockImplementation(
      async (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap")
          return { ...bootstrap, config_path: "/test/config/frontend.json" };
        if (command === "get_frontend_selection") return { last_view: null };
        if (command === "read_native_state") {
          if (delayObservation) await observationResumed;
          return snapshot;
        }
        if (command === "client_owned_effect") {
          if (args?.request.action !== "reserve") return null;
          return outcome === "released before reservation"
            ? delayedReservation
            : { token: "v4-press" };
        }
        if (command === "client_connect") {
          await detached;
          if (outcome !== "detached") {
            delayObservation = outcome === "held on failure";
            throw new Error("Invalid Rio Host");
          }
          snapshot = {
            ...active,
            operation_active: false,
            ptt_pressed: false,
          };
          return snapshot;
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt).toBeEnabled());
    ptt.focus();
    fireEvent.keyDown(ptt, { key: " " });
    const begin = { request: { action: "begin", token: "v4-press" } };
    if (outcome === "released before reservation") {
      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
          request: { action: "reserve", effect: "press" },
        }),
      );
    } else {
      await waitFor(() =>
        expect(invoke).toHaveBeenCalledWith("client_owned_effect", begin),
      );
    }
    const form = screen.getByLabelText("Rio Host").closest("form");
    if (!form) throw new Error("Missing Rio Host form");
    expect(
      fireEvent.mouseDown(
        screen.getByRole("button", { name: "Connect / Recover" }),
      ),
    ).toBe(false);
    fireEvent.submit(form);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_connect", {
        endpoint: active.endpoint,
      }),
    );
    if (outcome !== "held on failure") fireEvent.keyUp(ptt, { key: " " });
    if (outcome === "released before reservation") {
      await act(async () => finishReservation({ token: "v4-press" }));
      expect(invoke).not.toHaveBeenCalledWith("client_owned_effect", begin);
    }
    const cleanups = () =>
      invoke.mock.calls.filter(
        ([name, args]) =>
          name === "client_owned_effect" && args?.request.action === "cleanup",
      );
    expect(cleanups()).toHaveLength(0);
    detach();
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Connect / Recover" }),
      ).toBeEnabled(),
    );
    if (outcome === "detached") {
      expect(cleanups()).toHaveLength(0);
    } else {
      expect(await screen.findByRole("alert")).toHaveTextContent(
        "Invalid Rio Host",
      );
      if (outcome === "held on failure") {
        expect(cleanups()).toHaveLength(0);
        expect(ptt).toBeEnabled();
        expect(ptt).toHaveFocus();
        fireEvent.keyUp(ptt, { key: " " });
        resumeObservation();
      }
      await waitFor(() =>
        expect(cleanups()).toEqual([
          [
            "client_owned_effect",
            { request: { action: "cleanup", token: "v4-press" } },
          ],
        ]),
      );
    }
    expect(invoke.mock.calls.some(([name]) => name === "client_end")).toBe(
      false,
    );
  });

  it("releases a rejected v4 Start after a failed Connect", async () => {
    const idle = {
      ...client,
      endpoint: "ws://127.0.0.1:7202/voice",
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      conversation_mode: "general",
      core_applicable: false,
      operation_active: false,
    };
    let rejectStart!: (cause: Error) => void;
    const starting = new Promise<never>((_, reject) => {
      rejectStart = reject;
    });
    let rejectConnect!: (cause: Error) => void;
    const connecting = new Promise<never>((_, reject) => {
      rejectConnect = reject;
    });
    invoke.mockImplementation(
      async (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap")
          return { ...bootstrap, config_path: "/test/config/frontend.json" };
        if (command === "get_frontend_selection") return { last_view: null };
        if (command === "read_native_state") return idle;
        if (command === "client_connect") return connecting;
        if (command === "client_owned_effect") {
          switch (args?.request.action) {
            case "reserve":
              return { token: "v4-start" };
            case "begin":
              return starting;
            case "cleanup":
              return null;
          }
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const start = await screen.findByRole("button", { name: "Start" });
    await waitFor(() => expect(start).toBeEnabled());
    fireEvent.click(start);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
        request: { action: "begin", token: "v4-start" },
      }),
    );
    const form = screen.getByLabelText("Rio Host").closest("form");
    if (!form) throw new Error("Missing Rio Host form");
    fireEvent.submit(form);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_connect", {
        endpoint: idle.endpoint,
      }),
    );
    await act(async () => rejectStart(new Error("Rio declined Start")));
    expect(invoke).not.toHaveBeenCalledWith("client_owned_effect", {
      request: { action: "cleanup", token: "v4-start" },
    });
    await act(async () => rejectConnect(new Error("Invalid Rio Host")));
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "Start" })).toBeEnabled(),
    );
    expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
      request: { action: "cleanup", token: "v4-start" },
    });
  });

  it("keeps a pending Connect and its failure across remount after a visible cleanup failure", async () => {
    let rejectConnect!: (cause: Error) => void;
    const connectOutcome = new Promise<never>((_, reject) => {
      rejectConnect = reject;
    });
    const active = v4Active;
    invoke.mockImplementation(async (command, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") return active;
      if (command === "client_connect") return connectOutcome;
      if (command === "client_owned_effect") {
        switch (args?.request.action) {
          case "reserve":
            return { token: "captured" };
          case "begin":
            return null;
          case "cleanup":
            throw new Error("Press cleanup unconfirmed");
        }
      }
      throw new Error(`unexpected command: ${command}`);
    });
    const first = render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    fireEvent.keyDown(ptt, { key: " " });
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
        request: { action: "begin", token: "captured" },
      }),
    );
    fireEvent.keyUp(ptt, { key: " " });
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Press cleanup unconfirmed",
    );
    const form = screen.getByLabelText("Rio Host").closest("form");
    if (!form) throw new Error("Missing Rio Host form");
    fireEvent.submit(form);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_connect", {
        endpoint: active.endpoint,
      }),
    );
    first.unmount();
    render(<App />);
    expect(
      await screen.findByRole("button", { name: "Connecting…" }),
    ).toBeDisabled();
    fireEvent.focus(window);
    const { nativeStateObservation } = await import(
      "../core/nativeStateObservation"
    );
    nativeStateObservation.retry();
    expect(
      observationCalls.filter(([name]) => name === "subscribe_native_state"),
    ).toHaveLength(1);
    rejectConnect(new Error("Previous client is still retiring"));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Previous client is still retiring",
    );
    await waitFor(() =>
      expect(
        observationCalls.filter(([name]) => name === "subscribe_native_state"),
      ).toHaveLength(2),
    );
    expect(
      invoke.mock.calls.filter(([name]) => name === "client_connect"),
    ).toHaveLength(1);
  });

  it("restores passive DCS and saves the switch to native on a renamed Windows Frontend", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    frontendSelection.mockReturnValueOnce({ last_view: "observation" });
    invoke.mockImplementation(async (command) => {
      switch (command) {
        case "get_bootstrap":
          return { ...bootstrap, config_path: "C:/test/desktop-client.json" };
        case "observe_frontend_dcs":
          throw "Select local Integration in Settings.";
        case "stop_frontend_dcs":
        case "save_frontend_view":
          return;
        case "read_native_state":
          return client;
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });
    render(<App />);
    expect(
      await screen.findByRole("button", { name: "Choose observation source" }),
    ).toBeVisible();
    expect(observationCalls).toHaveLength(0);
    expect(frontendSelection).toHaveBeenCalledOnce();
    fireEvent.click(
      screen.getByRole("button", { name: "Native conversation" }),
    );
    expect(await screen.findByText(/Rio unavailable/)).toBeVisible();
    expect(invoke).toHaveBeenCalledWith("save_frontend_view", {
      view: "native",
    });
  });

  it("shows the managed native conversation in the Windows Frontend", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    frontendSelection.mockReturnValueOnce({ last_view: "native" });
    const managed = {
      ...client,
      endpoint: "managed://local-rio",
      service_ready: true,
      authorized: true,
      input_ready: false,
      output_ready: false,
    };
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap") {
        return { ...bootstrap, config_path: "C:/test/config/frontend.json" };
      }
      if (command === "read_native_state") return managed;
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(
      await screen.findByDisplayValue("managed://local-rio"),
    ).toBeDefined();
    expect(screen.getByRole("button", { name: "Start" })).toBeDisabled();
    expect(
      invoke.mock.calls.some(([command]) => command === "read_native_state"),
    ).toBe(true);
    expect(
      invoke.mock.calls.some(([command]) => command === "client_connect"),
    ).toBe(false);
  });

  it.each([
    "Win32",
    "MacIntel",
  ])("uses native v4 Start for General Rio and keeps its endpoint out of manual Connect (%s)", async (platform) => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue(platform);
    frontendSelection.mockReturnValueOnce({ last_view: "native" });
    const general = {
      ...client,
      endpoint: "owned://general-rio",
      service_ready: true,
      authorized: true,
      provider_ready: false,
      input_ready: true,
      output_ready: true,
      conversation_mode: "general",
      core_applicable: false,
      operation_active: false,
    };
    invoke.mockImplementation(
      async (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap")
          return { ...bootstrap, config_path: "C:/test/config/frontend.json" };
        if (command === "read_native_state") return general;
        if (command === "client_owned_effect") {
          return args?.request.action === "reserve"
            ? { token: "general-start" }
            : null;
        }
        if (command === "client_connect") return null;
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const endpoint = await screen.findByDisplayValue(general.endpoint);
    const form = endpoint.closest("form");
    if (!form) throw new Error("Missing Rio Host form");
    fireEvent.submit(form);
    expect(
      await screen.findByText(/Recover General Rio in the application menu/),
    ).toBeVisible();
    expect(invoke.mock.calls.some(([name]) => name === "client_connect")).toBe(
      false,
    );
    expect(
      invoke.mock.calls.some(([name]) => name === "client_owned_effect"),
    ).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
        request: { action: "begin", token: "general-start" },
      }),
    );
    fireEvent.change(endpoint, {
      target: { value: "ws://127.0.0.1:7202/voice" },
    });
    fireEvent.submit(form);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_connect", {
        endpoint: "ws://127.0.0.1:7202/voice",
      }),
    );
  });

  it("routes Windows no-selection to source selection and a selected disconnect to Retry", async () => {
    vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
    frontendSelection.mockReturnValueOnce({ last_view: "observation" });
    let emit = () => {};
    let selected = false;
    let disconnected = false;
    const projection = {
      kind: "state",
      status: "current",
      runtime: "integration-runtime",
      state: {
        runtime_ready: true,
        flight: { phase: "Taxi", phase_confidence: 1 },
        status: { dcs_bios: { connected: true, stale: false } },
      },
    };
    invoke.mockImplementation(async (command, args) => {
      switch (command) {
        case "get_bootstrap":
          return { ...bootstrap, config_path: "C:/test/config/frontend.json" };
        case "observe_frontend_dcs":
          if (!selected) throw "Select local Integration in Settings.";
          emit = () => args.channel.onmessage(null);
          emit();
          return new Promise(() => {});
        case "read_frontend_dcs":
          return [
            disconnected
              ? {
                  kind: "state",
                  status: "unavailable",
                  runtime: null,
                  state: null,
                }
              : projection,
          ];
        case "select_local_integration_target":
          selected = true;
          return { selected: true, changed: true };
        case "stop_frontend_dcs":
        case "save_frontend_view":
          return undefined;
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });
    render(<App />);
    const open = await screen.findByRole("button", {
      name: "Choose observation source",
    });
    expect(
      screen.getByText("Kiki Frontend", { selector: "strong" }),
    ).toBeVisible();
    expect(screen.getByText(/Open Kiki Integration/)).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Retry observation" }),
    ).toBeNull();
    fireEvent.click(open);
    const select = await screen.findByRole("button", {
      name: "Select local Integration",
    });
    await waitFor(() => expect(select).toBeEnabled());
    const calls = (command: string) =>
      invoke.mock.calls.filter(([name]) => name === command);
    expect(calls("observe_frontend_dcs")).toHaveLength(1);
    expect(calls("select_local_integration_target")).toHaveLength(0);
    fireEvent.click(select);
    expect(await screen.findByText("Taxi")).toBeVisible();
    expect(calls("observe_frontend_dcs")).toHaveLength(2);
    expect(calls("select_local_integration_target")).toEqual([
      ["select_local_integration_target", { session: "selection-grant" }],
    ]);

    fireEvent.click(screen.getByRole("button", { name: "Diagnostics" }));
    fireEvent.click(screen.getByRole("button", { name: "Status" }));
    expect(calls("observe_frontend_dcs")).toHaveLength(2);
    expect(observationCalls).toHaveLength(0);
    expect(calls("client_owned_effect")).toHaveLength(0);

    disconnected = true;
    await act(async () => emit());
    expect(screen.queryByText("Taxi")).toBeNull();
    expect(
      screen.getByRole("button", { name: "Retry observation" }),
    ).toBeVisible();
    expect(
      screen.queryByRole("button", { name: "Choose observation source" }),
    ).toBeNull();
    expect(calls("open_settings_session")).toHaveLength(0);
    expect(calls("settings_action")).toHaveLength(0);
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
      target: { value: "ws://127.0.0.1:7202/voice" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Connect / Recover" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "Cannot save endpoint configuration",
    );
    expect(
      screen.getByRole("button", { name: "Start" }).hasAttribute("disabled"),
    ).toBe(true);
    expect(
      invoke.mock.calls.some(([name]) => name === "client_owned_effect"),
    ).toBe(false);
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

  it("explains how to discover local audio devices on first Mac Frontend launch", async () => {
    attachmentId = null;
    const initial = {
      ...client,
      recovery: "Select Connect / Recover to prepare native conversation",
    };
    invoke.mockImplementation(async (command: string) => {
      switch (command) {
        case "get_bootstrap":
          return { ...bootstrap, config_path: "/test/config/frontend.json" };
        case "read_native_state":
          return initial;
        default:
          throw new Error(`unexpected command: ${command}`);
      }
    });
    render(<App />);
    expect(
      await screen.findByRole("button", { name: "Native conversation" }),
    ).toHaveAttribute("aria-current", "page");
    await screen.findByText(initial.recovery);
    fireEvent.click(screen.getByRole("button", { name: "Settings" }));
    expect(
      screen.getByRole("combobox", { name: "Input device" }),
    ).toBeDisabled();
    expect(
      screen.getByRole("combobox", { name: "Output device" }),
    ).toBeDisabled();
    expect(
      screen.getByText(
        /Use Connect \/ Recover on the conversation screen to refresh/,
      ),
    ).toHaveTextContent(
      "If a device is still missing, check that it is connected and enabled on this client.",
    );
    expect(invoke).not.toHaveBeenCalledWith(
      "client_connect",
      expect.anything(),
    );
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
    if (mode === "training") {
      expect(
        screen.getByText(/hold PTT to begin radio practice/),
      ).toBeVisible();
      expect(screen.queryByText(/Fallon departure/)).toBeNull();
    }
    expect(screen.getByLabelText("Rio Host")).toHaveAccessibleDescription(
      "Enter the address of the host running Rio.",
    );
    expect(
      screen.getByText(
        mode === "training"
          ? "After Start, hold PTT and say “Begin the drill”."
          : mode === "general"
            ? "General conversation works without DCS or Core."
            : `Core actions are ${label}.`,
      ),
    ).toBeVisible();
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
    let current: ClientSnapshot = v4Ready;
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state")
          return Promise.resolve({ ...current });
        if (command === "client_owned_effect") {
          const request = args?.request;
          if (request?.action === "reserve")
            return Promise.resolve({ token: request.effect });
          if (request?.action === "begin" && request.token === "start") {
            current = {
              ...current,
              operation_active: true,
              operation_generation: current.operation_generation + 1,
              provider_ready: true,
              recovery: "Voice operation ready",
            };
          } else if (request?.token === "press") {
            current = { ...current, ptt_pressed: request.action === "begin" };
          }
          return Promise.resolve(null);
        } else if (command === "client_end")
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
        invoke.mock.calls.filter(
          ([name, args]) =>
            name === "client_owned_effect" &&
            (args?.request?.effect === "press" ||
              args?.request?.token === "press"),
        ),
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
      invoke.mock.calls.filter(
        ([name, args]) =>
          name === "client_owned_effect" &&
          args?.request?.action === "begin" &&
          args?.request?.token === "start",
      ),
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
          "client_owned_effect",
          "client_end",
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

  it("keeps DCS voice available with Core offline on the native Mac client", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state")
        return {
          ...client,
          service_ready: true,
          authorized: true,
          provider_ready: true,
          input_ready: true,
          output_ready: true,
          core_ready: false,
          conversation_mode: "dcs",
          core_applicable: true,
          operation_active: true,
        };
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    expect(
      await screen.findByText("Core actions are unavailable."),
    ).toBeVisible();
    expect(screen.getByText("Session active")).toBeVisible();
    expect(screen.getByRole("button", { name: "PTT" })).toBeEnabled();
  });

  it("shows system-owned audio routes on the fixed-role iOS client", async () => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap")
        return { ...bootstrap, config_path: "ios-client-only" };
      if (command === "read_native_state") return client;
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    expect(
      screen.getByText(/iOS manages the microphone and playback route/),
    ).toBeVisible();
    expect(screen.queryByLabelText("Mode after restart")).toBeNull();
    expect(frontendSelection).not.toHaveBeenCalled();
  });

  it("shows invalid bootstrap without Core hydration", async () => {
    invoke.mockResolvedValueOnce({
      ...bootstrap,
      current_mode: null,
      error: "Invalid deployment_mode",
    });
    render(<App />);
    expect(await screen.findByText(/Invalid deployment_mode/)).toBeDefined();
    expect(
      screen.getByText(`Configuration: ${bootstrap.config_path}`),
    ).toBeVisible();
    expect(
      screen.getByText(/Correct the configuration file.*restart Kiki/),
    ).toBeVisible();
    expect(screen.queryByLabelText("Mode after restart")).toBeNull();
    expect(invoke.mock.calls.map(([name]) => name)).toEqual(["get_bootstrap"]);
    expect(frontendSelection).not.toHaveBeenCalled();
  });

  it.each([
    "frontend.json",
    "desktop-client.json",
  ])("keeps Frontend settings fixed with %s", async (basename) => {
    invoke.mockImplementation(async (command: string) => {
      if (command === "get_bootstrap")
        return {
          ...bootstrap,
          config_path: `/test/${basename}`,
          pending_restart_mode: "local_runtime",
          restart_required: true,
        };
      if (command === "read_native_state") return client;
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Select local Integration" }),
      ).toBeEnabled(),
    );
    expect(openFrontendSettings).toHaveBeenCalledOnce();
    expect(screen.queryByLabelText("Mode after restart")).toBeNull();
    expect(screen.queryByText(/Restart Kiki to apply the saved/)).toBeNull();
    expect(invoke.mock.calls.map(([name]) => name)).not.toContain(
      "save_deployment_mode",
    );
  });

  it("permits initial Start before provider readiness and keeps a delayed rejection visible", async () => {
    let rejectStart: (reason: Error) => void = () => {};
    const ready = {
      ...v4Client,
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
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") return Promise.resolve(ready);
        if (command === "client_owned_effect") {
          if (args?.request.action === "reserve")
            return Promise.resolve({ token: "start-1" });
          if (args?.request.action === "cleanup") return Promise.resolve(null);
          return new Promise((_resolve, reject) => {
            rejectStart = reject;
          });
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const start = await screen.findByRole("button", { name: "Start" });
    await waitFor(() => expect(start.hasAttribute("disabled")).toBe(false));
    await observeWithTestClock(260, () => fireEvent.click(start));
    expect(screen.getByRole("button", { name: "Starting…" })).toBeDisabled();
    rejectStart(new Error("Rio not_ready: configure_native_provider"));
    expect(await screen.findByRole("alert")).toHaveProperty(
      "textContent",
      expect.stringContaining("configure_native_provider"),
    );
  });

  it.each([
    "press",
    "start",
  ] as const)("leaves v4 %s intact on unmount and isolates a late rejection from the replacement", async (effect) => {
    let rejectBegin!: (cause: Error) => void;
    let snapshot: ClientSnapshot = effect === "press" ? v4Active : v4Ready;
    invoke.mockImplementation(async (command, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") return snapshot;
      if (command === "client_owned_effect") {
        const request: NativeOwnedEffectRequest = args.request;
        if (request.action === "reserve") return { token: attachmentId };
        if (request.action === "begin" && request.token === "attachment") {
          if (effect === "press") {
            snapshot = { ...v4Active, ptt_pressed: true };
            invalidate();
          }
          return new Promise((_resolve, reject) => {
            rejectBegin = reject;
          });
        }
        if (request.token === "replacement")
          snapshot = { ...v4Active, ptt_pressed: request.action === "begin" };
        return null;
      }
      throw new Error(`unexpected command: ${command}`);
    });
    const first = render(<App />);
    const button = await screen.findByRole("button", {
      name: effect === "press" ? "PTT" : "Start",
    });
    await waitFor(() => expect(button).toBeEnabled());
    if (effect === "press") {
      fireEvent.pointerDown(button);
      await waitFor(() =>
        expect(button).toHaveAttribute("aria-pressed", "true"),
      );
    } else {
      fireEvent.click(button);
    }
    const outgoing = [
      { action: "reserve", effect },
      { action: "begin", token: "attachment" },
    ];
    await waitFor(() => expect(voiceCalls()).toEqual(outgoing));
    first.unmount();
    await waitFor(() => expect(identity).toBeUndefined());
    expect(voiceCalls()).toEqual(outgoing);

    attachmentId = "replacement";
    attachmentEpoch++;
    snapshot = v4Active;
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt).toBeEnabled());
    fireEvent.pointerDown(ptt);
    await waitFor(() => expect(ptt).toHaveAttribute("aria-pressed", "true"));
    const replaced = [
      ...outgoing,
      { action: "reserve", effect: "press" },
      { action: "begin", token: "replacement" },
    ];
    expect(voiceCalls()).toEqual(replaced);
    await act(async () => rejectBegin(new Error("Outgoing Begin failed")));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(ptt).toHaveAttribute("aria-pressed", "true");
    expect(voiceCalls()).toEqual([
      ...replaced,
      { action: "cleanup", token: "attachment" },
    ]);
    fireEvent.pointerUp(ptt);
    await waitFor(() => expect(ptt).toHaveAttribute("aria-pressed", "false"));
  });

  it.each([
    "reserve",
    "begin",
  ] as const)("cancels only an unsubmitted v4 Start when End arrives during %s", async (pending) => {
    let finish!: () => void;
    const reply = new Promise<void>((resolve) => {
      finish = resolve;
    });
    invoke.mockImplementation(async (command, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") return v4Ready;
      if (command === "client_end") return v4Ready;
      if (command === "client_owned_effect") {
        if (args.request.action === pending) await reply;
        return args.request.action === "reserve" ? { token: "start" } : null;
      }
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const start = await screen.findByRole("button", { name: "Start" });
    await waitFor(() => expect(start).toBeEnabled());
    await act(async () => {
      fireEvent.click(start);
    });
    const beforeEnd: NativeOwnedEffectRequest[] = [
      { action: "reserve", effect: "start" },
    ];
    if (pending === "begin")
      beforeEnd.push({ action: "begin", token: "start" });
    expect(voiceCalls()).toEqual(beforeEnd);
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "End" }));
    });
    expect(voiceCalls()).toEqual([...beforeEnd, "client_end"]);
    if (pending === "reserve") expect(start).toBeEnabled();
    else
      expect(screen.getByRole("button", { name: "Starting…" })).toBeDisabled();
    // The post-acknowledgement snapshot confirms retirement for a submitted Start.
    await act(async () => finish());
    await waitFor(() =>
      expect(voiceCalls()).toEqual([
        ...beforeEnd,
        "client_end",
        { action: "cleanup", token: "start" },
      ]),
    );
  });

  it.each([
    "pointerUp",
    "blur",
    "pointerLeave",
  ] as const)("keeps v4 PTT held until %s while End is pending", async (release) => {
    let rejectEnd!: (cause: Error) => void;
    let snapshot = v4Active;
    invoke.mockImplementation(async (command, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") return snapshot;
      if (command === "client_end")
        return new Promise((_resolve, reject) => {
          rejectEnd = reject;
        });
      if (command === "client_owned_effect") {
        const { action } = args.request;
        if (action === "reserve") return { token: "held" };
        snapshot = { ...v4Active, ptt_pressed: action === "begin" };
        return null;
      }
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt).toBeEnabled());
    fireEvent.pointerDown(ptt);
    await waitFor(() => expect(ptt).toHaveAttribute("aria-pressed", "true"));
    // Isolate the End handler from focus and pointer transitions.
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "End" }));
    });
    const held = [
      { action: "reserve", effect: "press" },
      { action: "begin", token: "held" },
      "client_end",
    ];
    expect(voiceCalls()).toEqual(held);
    fireEvent[release](ptt);
    await waitFor(() => expect(ptt).toHaveAttribute("aria-pressed", "false"));
    const released = [...held, { action: "cleanup", token: "held" }];
    expect(voiceCalls()).toEqual(released);
    rejectEnd(new Error("Rio cleanup unconfirmed"));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Rio cleanup unconfirmed",
    );
    expect(voiceCalls()).toEqual(released);
  });

  it("waits for the explicit End reply without racing a scoped Start cleanup", async () => {
    let active = false;
    let rejectEnd: (reason: Error) => void = () => {};
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") {
          return Promise.resolve({
            ...v4Ready,
            provider_ready: active,
            operation_generation: Number(active),
            operation_active: active,
          });
        }
        if (command === "client_owned_effect") {
          if (args?.request.action === "reserve") {
            return Promise.resolve({ token: "admitted-start" });
          }
          if (args?.request.action === "begin") active = true;
          return Promise.resolve(null);
        }
        if (command === "client_end") {
          return new Promise((_resolve, reject) => {
            rejectEnd = reject;
          });
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const start = await screen.findByRole("button", { name: "Start" });
    await waitFor(() => expect(start.hasAttribute("disabled")).toBe(false));
    fireEvent.click(start);
    await screen.findByText("Session active");
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "End" }));
    });
    const submitted = [
      { action: "reserve", effect: "start" },
      { action: "begin", token: "admitted-start" },
      "client_end",
    ];
    expect(voiceCalls()).toEqual(submitted);
    rejectEnd(new Error("Rio cleanup unconfirmed"));
    expect(await screen.findByRole("alert")).toHaveProperty(
      "textContent",
      "Rio cleanup unconfirmed",
    );
    expect(voiceCalls()).toEqual(submitted);
    active = false;
    invalidate();
    await waitFor(() =>
      expect(voiceCalls()).toEqual([
        ...submitted,
        { action: "cleanup", token: "admitted-start" },
      ]),
    );
  });

  it("restarts the displayed paired conversation without audio admission", async () => {
    const sharedConversation = "0123456789abcdef0123456789abcdef";
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") {
        return Promise.resolve({
          ...client,
          endpoint: "wss://127.0.0.1:7202/voice",
          service_ready: true,
          authorized: true,
          input_ready: false,
          output_ready: false,
          shared_conversation_id: sharedConversation,
        });
      }
      if (command === "client_restart_conversation")
        return Promise.resolve(client);
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Restart conversation" }),
    );
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith("client_restart_conversation", {
        epoch: identity?.connection_id.split(":")[1],
        conversationId: sharedConversation,
      });
    });
    expect(
      invoke.mock.calls.filter(
        ([command]) => command === "client_restart_conversation",
      ),
    ).toHaveLength(1);
  });

  it("selects voice explicitly and displays Rio's busy reason", async () => {
    const conversationId = "0123456789abcdef0123456789abcdef";
    invoke.mockImplementation((command: string) => {
      if (command === "get_bootstrap") return Promise.resolve(bootstrap);
      if (command === "read_native_state") {
        return Promise.resolve({
          ...client,
          endpoint: "wss://127.0.0.1:7202/voice",
          service_ready: true,
          authorized: true,
          input_ready: false,
          output_ready: false,
          shared_conversation_id: conversationId,
          shared_voice_role: "observer",
        });
      }
      if (command === "client_select_voice")
        return Promise.reject(
          new Error("Wait for Rio's reply to finish before moving voice"),
        );
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    const select = await screen.findByRole("button", {
      name: "Use voice here",
    });
    expect(invoke).not.toHaveBeenCalledWith(
      "client_select_voice",
      expect.anything(),
    );
    fireEvent.click(select);
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_select_voice", {
        epoch: identity?.connection_id.split(":")[1],
        conversationId,
      }),
    );
    expect(await screen.findByRole("alert")).toHaveProperty(
      "textContent",
      "Wait for Rio's reply to finish before moving voice",
    );
  });

  it("lets a paired observer select and end the DCS activity without taking voice", async () => {
    const conversationId = "0123456789abcdef0123456789abcdef";
    const core = {
      activity: "dcs",
      core_ref: "22222222222222222222222222222222",
      name: "Flight PC",
      availability: "available",
    } as const;
    let activity: NonNullable<ClientSnapshot["shared_activity"]> = {
      activity_revision: "7",
      state_revision: "9",
      selection: null,
      cores: [core],
    };
    invoke.mockImplementation(async (command: string, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state")
        return {
          ...client,
          endpoint: "wss://127.0.0.1:7202/voice",
          service_ready: true,
          authorized: true,
          shared_conversation_id: conversationId,
          shared_voice_role: "observer",
          shared_activity: activity,
        };
      if (command === "client_activity") {
        const start = args.operation.op === "start";
        activity = {
          ...activity,
          activity_revision: start ? "8" : "9",
          state_revision: start ? "10" : "11",
          selection: start
            ? {
                activity: "dcs",
                core_ref: core.core_ref,
                availability: core.availability,
              }
            : null,
        };
        return activity;
      }
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    fireEvent.change(await screen.findByLabelText("Module"), {
      target: { value: core.core_ref },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "Select dcs activity" }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "End Flight PC activity" }),
    );
    await screen.findByRole("button", { name: "Select dcs activity" });
    expect(
      invoke.mock.calls.filter(([name]) => name === "client_activity"),
    ).toEqual([
      [
        "client_activity",
        {
          epoch: "1",
          conversationId,
          operation: {
            op: "start",
            activity: "dcs",
            activity_revision: "7",
            target: { core_ref: core.core_ref },
          },
        },
      ],
      [
        "client_activity",
        {
          epoch: "1",
          conversationId,
          operation: {
            op: "end",
            activity: "dcs",
            activity_revision: "8",
          },
        },
      ],
    ]);
    expect(
      screen.getByRole("button", { name: "Use voice here" }),
    ).toBeVisible();
    expect(
      invoke.mock.calls.some(([name]) => name === "client_select_voice"),
    ).toBe(false);
  });

  it("uses the shared activity controls in the Integration runtime", async () => {
    const conversationId = "11111111111111111111111111111111";
    const core = {
      activity: "dcs",
      core_ref: "22222222222222222222222222222222",
      name: "Fixture Core",
      availability: "unavailable",
    } as const;
    let activity: NonNullable<ClientSnapshot["shared_activity"]> = {
      activity_revision: "4",
      state_revision: "6",
      selection: null,
      cores: [core],
    };
    invoke.mockImplementation(async (command: string, args) => {
      if (command === "get_bootstrap") {
        return { ...bootstrap, current_mode: "local_runtime" };
      }
      if (command === "get_integration_activity") {
        return ["fixture-epoch", conversationId, activity];
      }
      if (command === "client_activity") {
        const start = args.operation.op === "start";
        activity = {
          activity_revision: start ? "5" : "6",
          state_revision: start ? "7" : "8",
          selection: start
            ? {
                activity: "dcs",
                core_ref: core.core_ref,
                availability: "offline",
              }
            : null,
          cores: [],
        };
        return activity;
      }
      return null;
    });

    render(<App />);
    fireEvent.click(
      await screen.findByRole("button", { name: "Select dcs activity" }),
    );
    expect(
      await screen.findByText("dcs · Offline", {}, { timeout: 3000 }),
    ).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "End dcs activity" }));
    expect(
      await screen.findByRole(
        "button",
        { name: "Select module activity" },
        { timeout: 3000 },
      ),
    ).toBeDisabled();
    expect(
      invoke.mock.calls.filter(([command]) => command === "client_activity"),
    ).toEqual([
      [
        "client_activity",
        {
          epoch: "fixture-epoch",
          conversationId,
          operation: { op: "start", activity: "dcs", activity_revision: "4" },
        },
      ],
      [
        "client_activity",
        {
          epoch: "fixture-epoch",
          conversationId,
          operation: { op: "end", activity: "dcs", activity_revision: "5" },
        },
      ],
    ]);
    expect(
      invoke.mock.calls.some(([command]) => command === "client_select_voice"),
    ).toBe(false);
  });

  it("allows another Start when the admitted operation retires before its post-acknowledgement read", async () => {
    let generation = 0;
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") {
          return Promise.resolve({
            ...v4Ready,
            operation_generation: generation,
            operation_active: false,
          });
        }
        if (command === "client_owned_effect") {
          if (args?.request.action === "reserve") {
            return Promise.resolve({ token: `start-${generation + 1}` });
          }
          if (args?.request.action === "begin") generation++;
          return Promise.resolve(null);
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const start = await screen.findByRole("button", { name: "Start" });
    await waitFor(() => expect(start.hasAttribute("disabled")).toBe(false));
    fireEvent.click(start);
    await waitFor(() => expect(generation).toBe(1));
    await waitFor(() => expect(start.hasAttribute("disabled")).toBe(false));
    fireEvent.click(start);
    await waitFor(() => expect(generation).toBe(2));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
        request: { action: "cleanup", token: "start-2" },
      }),
    );
  });

  it("releases a pending press on pointer cancel", async () => {
    const active = {
      ...v4Client,
      service_ready: true,
      authorized: true,
      conversation_mode: "dcs",
      core_applicable: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
    };
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") return Promise.resolve(active);
        if (command === "client_owned_effect") {
          return Promise.resolve(
            args?.request.action === "reserve" ? { token: "press-1" } : null,
          );
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    fireEvent.pointerDown(ptt);
    fireEvent.pointerCancel(ptt);
    await waitFor(() =>
      expect(
        invoke.mock.calls
          .filter(([name]) => name === "client_owned_effect")
          .map(([, args]) => args?.request),
      ).toEqual([
        { action: "reserve", effect: "press" },
        { action: "cleanup", token: "press-1" },
      ]),
    );
  });

  it("releases keyboard PTT when focus leaves its button before keyup", async () => {
    const active = {
      ...v4Client,
      service_ready: true,
      authorized: true,
      conversation_mode: "dcs",
      core_applicable: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
    };
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") return Promise.resolve(active);
        if (command === "client_owned_effect") {
          return Promise.resolve(
            args?.request.action === "reserve" ? { token: "press-1" } : null,
          );
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    ptt.focus();
    fireEvent.keyDown(ptt, { key: " " });
    fireEvent.keyDown(ptt, { key: "Tab" });
    const selector = screen.getByRole("button", { name: "Settings" });
    selector.focus();
    expect(document.activeElement).toBe(selector);
    fireEvent.keyDown(ptt, { key: " ", repeat: true });
    fireEvent.keyUp(selector, { key: " " });
    await waitFor(() =>
      expect(
        invoke.mock.calls
          .filter(([name]) => name === "client_owned_effect")
          .map(([, args]) => args?.request),
      ).toEqual([
        { action: "reserve", effect: "press" },
        { action: "cleanup", token: "press-1" },
      ]),
    );
  });

  describe("visible Windows Character playback", () => {
    afterEach(() => {
      vi.unstubAllGlobals();
    });

    async function startCharacter() {
      vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
      const state = {
        ...client,
        endpoint: "wss://rio:7202/voice",
        service_ready: true,
        authorized: true,
        provider_ready: true,
        input_ready: true,
        output_ready: true,
        conversation_mode: "general",
        core_applicable: false,
        operation_active: true,
        operation_generation: 1,
        shared_conversation_id: "shared",
        shared_voice_role: "owner",
      };
      const close = vi.fn();
      let time = 0;
      vi.spyOn(HTMLMediaElement.prototype, "paused", "get").mockReturnValue(
        false,
      );
      vi.spyOn(HTMLMediaElement.prototype, "readyState", "get").mockReturnValue(
        4,
      );
      vi.spyOn(
        HTMLMediaElement.prototype,
        "currentTime",
        "get",
      ).mockImplementation(() => {
        time += 0.04;
        return time;
      });
      vi.stubGlobal(
        "MediaStream",
        class {
          getTracks() {
            return [];
          }
        },
      );
      vi.stubGlobal(
        "RTCPeerConnection",
        class {
          close = close;
          getReceivers() {
            return [
              {
                track: { kind: "audio" },
                getSynchronizationSources: () => [{ timestamp: time }],
              },
            ];
          }
        },
      );
      let pending: Promise<unknown> | undefined;
      const deferPoll = () => {
        let finish = () => {};
        pending = new Promise((resolve) => {
          finish = () => {
            pending = undefined;
            resolve({ closed: true, renew: true });
          };
        });
        return finish;
      };
      const requests: CharacterRequest[] = [];
      const effects: NativeOwnedEffectRequest[] = [];
      frontendSelection.mockReturnValueOnce({ last_view: "native" });
      invoke.mockImplementation(async (command, args) => {
        if (command === "get_bootstrap")
          return { ...bootstrap, config_path: "C:/test/frontend.json" };
        if (command === "read_native_state") return { ...state };
        if (command === "client_owned_effect") {
          effects.push(args.request);
          state.ptt_pressed = args.request.action === "begin";
          return args.request.action === "reserve" ? { token: "held" } : null;
        }
        if (command === "client_character") {
          requests.push(args.request);
          if (args.request.op === "probe") return { enabled: true };
          if (args.request.op === "poll") {
            if (
              !state.operation_active ||
              state.shared_voice_role !== "owner" ||
              !state.authorized
            )
              throw Error("Character subscription unavailable");
            if (pending) return pending;
            return { ready: true, playing: true, output: 7, count: 240000 };
          }
          return {};
        }
        throw Error(`unexpected command: ${command}`);
      });
      render(<App />);
      fireEvent.click(
        await screen.findByRole("button", { name: /Enable Character/ }),
      );
      const calls = (op: CharacterRequest["op"]) =>
        requests.filter((r) => r.op === op);
      const cursor = () => calls("poll").slice(-1)[0]?.cursor ?? 0;
      await waitFor(() => expect(cursor()).toBeGreaterThan(0));
      return { state, close, calls, cursor, effects, deferPoll };
    }

    it("advances the same output through blur and focus without restarting PTT or observation in the background", async () => {
      const { close, calls, cursor, effects } = await startCharacter();
      const video = screen.getByLabelText("Live character");
      const before = cursor();
      fireEvent.blur(window);
      await waitFor(() => expect(identity).toBeUndefined());
      const pausedAt = observationCalls.length;
      await waitFor(() => expect(cursor()).toBeGreaterThan(before));
      expect(observationCalls).toHaveLength(pausedAt);
      const during = cursor();
      fireEvent.focus(window);
      await waitFor(() => expect(cursor()).toBeGreaterThan(during));
      const ptt = screen.getByRole("button", { name: "PTT" });
      await waitFor(() => expect(ptt).toBeEnabled());
      fireEvent.keyDown(ptt, { key: " " });
      await waitFor(() =>
        expect(effects).toContainEqual({ action: "begin", token: "held" }),
      );
      await waitFor(() => expect(ptt).toHaveAttribute("aria-pressed", "true"));
      expect(video).toHaveProperty("muted", true);
      fireEvent.blur(window);
      await waitFor(() =>
        expect(effects).toContainEqual({ action: "cleanup", token: "held" }),
      );
      await waitFor(() => expect(identity).toBeUndefined());
      const releasedAt = observationCalls.length;
      await waitFor(() => expect(video).toHaveProperty("muted", false));
      expect(observationCalls).toHaveLength(releasedAt);
      fireEvent.focus(window);
      await waitFor(() => expect(ptt).toBeEnabled());
      expect(effects.map((e) => e.action)).toEqual([
        "reserve",
        "begin",
        "cleanup",
      ]);
      expect(screen.getByLabelText("Live character")).toBe(video);
      expect(calls("open")).toHaveLength(1);
      expect(
        calls("poll").every((r) => r.session === calls("open")[0].session),
      ).toBe(true);
      expect(calls("leave")).toHaveLength(0);
      expect(close).not.toHaveBeenCalled();
      fireEvent.click(screen.getByRole("button", { name: "Use Voice Only" }));
      await waitFor(() => expect(calls("leave")).toHaveLength(1));
      expect(close).toHaveBeenCalledTimes(1);
    });

    it("stops when a blurred document becomes hidden", async () => {
      const { calls, close } = await startCharacter();
      fireEvent.blur(window);
      await waitFor(() => expect(identity).toBeUndefined());
      expect(close).not.toHaveBeenCalled();
      vi.spyOn(document, "hidden", "get").mockReturnValue(true);
      fireEvent(document, new Event("visibilitychange"));
      await waitFor(() => expect(calls("leave")).toHaveLength(1));
      expect(close).toHaveBeenCalledTimes(1);
      expect(screen.queryByLabelText("Live character")).toBeNull();
    });

    it("ignores a late renewal after a new operation takes over", async () => {
      const { state, calls, close, deferPoll } = await startCharacter();
      fireEvent.blur(window);
      await waitFor(() => expect(identity).toBeUndefined());
      const finish = deferPoll();
      const polls = calls("poll").length;
      await waitFor(() => expect(calls("poll").length).toBeGreaterThan(polls));
      state.operation_generation++;
      fireEvent.focus(window);
      const enable = await screen.findByRole("button", {
        name: /Enable Character/,
      });
      expect(close).toHaveBeenCalledTimes(1);
      await act(async () => finish());
      expect(calls("open")).toHaveLength(1);
      expect(enable).toHaveAttribute("aria-pressed", "false");
      expect(close).toHaveBeenCalledTimes(1);
    });

    it.each([
      "owner replacement",
      "End",
      "disconnect",
    ])("retires the session once on %s while blurred", async (reason) => {
      const { state, close, calls } = await startCharacter();
      fireEvent.blur(window);
      await waitFor(() => expect(identity).toBeUndefined());
      expect(close).not.toHaveBeenCalled();
      if (reason === "End") state.operation_active = false;
      else if (reason === "disconnect") state.authorized = false;
      else state.shared_voice_role = "observer";
      await waitFor(() => expect(calls("leave")).toHaveLength(1));
      expect(identity).toBeUndefined();
      fireEvent.focus(window);
      await waitFor(() => expect(identity).toBeDefined());
      await waitFor(() =>
        expect(screen.queryByLabelText("Character playback")).toBeNull(),
      );
      expect(close).toHaveBeenCalledTimes(1);
      expect(calls("leave")).toHaveLength(1);
      expect(calls("open")).toHaveLength(1);
    });
  });

  it("releases the captured key on window blur and admits only a fresh gesture after focus", async () => {
    let rejectOldCleanup: (cause: Error) => void = () => {};
    let token = 0;
    const active = {
      ...v4Client,
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      conversation_mode: "general",
      core_applicable: false,
      operation_active: true,
    };
    invoke.mockImplementation(async (command, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") return active;
      if (command === "client_owned_effect") {
        const request = args?.request;
        if (request.action === "reserve") return { token: String(++token) };
        if (request.action === "cleanup" && request.token === "1") {
          return new Promise((_resolve, reject) => {
            rejectOldCleanup = reject;
          });
        }
        return null;
      }
      throw new Error(`unexpected command: ${command}`);
    });
    const effects = () =>
      invoke.mock.calls
        .filter(([name]) => name === "client_owned_effect")
        .map(([, args]) => args?.request);
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt).toBeEnabled());
    fireEvent.keyDown(ptt, { key: " " });
    await waitFor(() =>
      expect(effects()).toContainEqual({ action: "begin", token: "1" }),
    );
    fireEvent.blur(window);
    await waitFor(() =>
      expect(effects()).toContainEqual({ action: "cleanup", token: "1" }),
    );
    fireEvent.focus(window);
    await waitFor(() => expect(ptt).toBeEnabled());
    fireEvent.keyDown(ptt, { key: " ", repeat: true });
    expect(token).toBe(1);
    fireEvent.keyDown(ptt, { key: "Enter" });
    await waitFor(() =>
      expect(effects()).toContainEqual({ action: "begin", token: "2" }),
    );
    fireEvent.keyUp(ptt, { key: " " });
    await act(async () =>
      rejectOldCleanup(new Error("Obsolete cleanup failure")),
    );
    expect(screen.queryByRole("alert")).toBeNull();
    expect(effects()).not.toContainEqual({ action: "cleanup", token: "2" });
    fireEvent.keyUp(ptt, { key: "Enter" });
    await waitFor(() =>
      expect(effects()).toContainEqual({ action: "cleanup", token: "2" }),
    );
  });

  it("releases PTT on observation failure and retains Start until a replacement is confirmed", async () => {
    let active = false;
    let failRead = false;
    const effects: NativeOwnedEffectRequest[] = [];
    invoke.mockImplementation(async (command, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") {
        if (failRead) throw new Error("Temporary state read failure");
        return {
          ...v4Ready,
          provider_ready: active,
          operation_active: active,
          operation_generation: Number(active),
          recovery: `Source epoch ${attachmentEpoch}`,
        };
      }
      if (command === "client_owned_effect") {
        const request: NativeOwnedEffectRequest = args.request;
        effects.push(request);
        if (request.action === "reserve") return { token: request.effect };
        if (request.action === "begin" && request.token === "start")
          active = true;
        if (request.action === "cleanup" && request.token === "start")
          active = false;
        return null;
      }
      throw new Error(`unexpected command: ${command}`);
    });
    const startCleanup = { action: "cleanup", token: "start" };
    render(<App />);
    await screen.findByText("Source epoch 1");
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await screen.findByText("Session active");
    const ptt = screen.getByRole("button", { name: "PTT" });
    fireEvent.keyDown(ptt, { key: " " });
    await waitFor(() =>
      expect(effects).toContainEqual({ action: "begin", token: "press" }),
    );

    failRead = true;
    invalidate();
    const retry = await screen.findByRole("button", { name: "Retry" });
    await waitFor(() =>
      expect(effects).toContainEqual({ action: "cleanup", token: "press" }),
    );
    expect(effects).not.toContainEqual(startCleanup);

    failRead = false;
    fireEvent.click(retry);
    await screen.findByText("Session active");
    expect(effects).not.toContainEqual(startCleanup);
    expect(effects.filter(({ action }) => action === "reserve")).toHaveLength(
      2,
    );

    attachmentEpoch++;
    if (!identity) throw new Error("Missing active observation");
    identity = {
      ...identity,
      connection_id: `${identity.subscription_id}:${attachmentEpoch}`,
    };
    invalidate();
    await screen.findByText("Source epoch 2");
    await waitFor(() =>
      expect(
        effects.filter(
          (effect) => effect.action === "cleanup" && effect.token === "start",
        ),
      ).toEqual([startCleanup]),
    );
  });

  it("cleans the outgoing press and hides its delayed error when the attachment epoch changes", async () => {
    let rejectCleanup: (cause: Error) => void = () => {};
    const active = {
      ...v4Client,
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
      conversation_mode: "general",
      core_applicable: false,
    };
    invoke.mockImplementation(async (command, args) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state")
        return {
          ...active,
          transcript: [
            {
              id: String(attachmentEpoch),
              role: "rio",
              text: `Source ${attachmentEpoch}`,
            },
          ],
        };
      if (command === "client_owned_effect") {
        const request = args?.request;
        if (request.action === "reserve") return { token: "outgoing" };
        if (request.action === "cleanup")
          return new Promise((_resolve, reject) => {
            rejectCleanup = reject;
          });
        return null;
      }
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText("Source 1");
    const ptt = screen.getByRole("button", { name: "PTT" });
    fireEvent.keyDown(ptt, { key: " " });
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
        request: { action: "begin", token: "outgoing" },
      }),
    );
    attachmentEpoch++;
    if (!identity) throw new Error("Missing active observation");
    identity = {
      ...identity,
      connection_id: `${identity.subscription_id}:${attachmentEpoch}`,
    };
    await act(async () => invalidate());
    await screen.findByText("Source 2");
    expect(screen.queryByText("Source 1")).toBeNull();
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
        request: { action: "cleanup", token: "outgoing" },
      }),
    );
    await act(async () =>
      rejectCleanup(new Error("Old source retirement failed")),
    );
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("Source 2")).toBeDefined();
  });

  it("restores an End rejection after same-source observation recovery", async () => {
    let failRead = false;
    let rejectEnd: (cause: Error) => void = () => {};
    invoke.mockImplementation(async (command) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") {
        if (failRead) throw new Error("Temporary state read failure");
        return { ...v4Client, recovery: `Source epoch ${attachmentEpoch}` };
      }
      if (command === "client_end")
        return new Promise((_resolve, reject) => {
          rejectEnd = reject;
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText("Source epoch 1");
    fireEvent.click(screen.getByRole("button", { name: "End" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_end", undefined),
    );

    failRead = true;
    invalidate();
    const retry = await screen.findByRole("button", { name: "Retry" });
    await act(async () => rejectEnd(new Error("Rio cleanup unconfirmed")));
    expect(screen.queryByRole("alert")).toBeNull();

    failRead = false;
    fireEvent.click(retry);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Rio cleanup unconfirmed",
    );

    attachmentEpoch++;
    if (!identity) throw new Error("Missing active observation");
    identity = {
      ...identity,
      connection_id: `${identity.subscription_id}:${attachmentEpoch}`,
    };
    invalidate();
    await screen.findByText("Source epoch 2");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(
      invoke.mock.calls.filter(([command]) => command === "client_end"),
    ).toHaveLength(1);
  });

  it("keeps End feedback for a click during the clear and hides Retry while recovering", async () => {
    let failRead = false;
    let recoveryRead: Promise<void> | undefined;
    let finishRecovery = () => {};
    let rejectEnd: (cause: Error) => void = () => {};
    invoke.mockImplementation(async (command) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state") {
        if (failRead) throw new Error("Temporary state read failure");
        await recoveryRead;
        return v4Client;
      }
      if (command === "client_end")
        return new Promise((_resolve, reject) => {
          rejectEnd = reject;
        });
      throw new Error(`unexpected command: ${command}`);
    });
    render(<App />);
    await screen.findByText(v4Client.recovery);

    failRead = true;
    invalidate();
    const retry = await screen.findByRole("button", { name: "Retry" });
    fireEvent.click(screen.getByRole("button", { name: "End" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_end", undefined),
    );

    failRead = false;
    recoveryRead = new Promise<void>((resolve) => {
      finishRecovery = resolve;
    });
    fireEvent.click(retry);
    await screen.findByText("Checking client state…");
    expect(screen.queryByRole("button", { name: "Retry" })).toBeNull();
    await act(async () => finishRecovery());
    await screen.findByText(v4Client.recovery);

    await act(async () => rejectEnd(new Error("Rio cleanup unconfirmed")));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Rio cleanup unconfirmed",
    );
  });

  it("ignores an outgoing End error after a coalesced attachment change while paused", async () => {
    attachmentId = null;
    let rejectEnd: (cause: Error) => void = () => {};
    invoke.mockImplementation(async (command) => {
      if (command === "get_bootstrap") return bootstrap;
      if (command === "read_native_state")
        return {
          ...v4Client,
          recovery: `Source epoch ${attachmentEpoch}`,
        };
      if (command === "client_end")
        return new Promise((_resolve, reject) => {
          rejectEnd = reject;
        });
      throw new Error(`unexpected command: ${command}`);
    });
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    render(<App />);
    await screen.findByText("Source epoch 1");
    fireEvent.click(screen.getByRole("button", { name: "End" }));
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_end", undefined),
    );
    hidden.mockReturnValue(true);
    fireEvent(document, new Event("visibilitychange"));
    await waitFor(() => expect(identity).toBeUndefined());
    // Native attach and detach can coalesce while unsubscribed. The selected
    // worker stays the same and both observations report a null attachment.
    attachmentEpoch++;
    hidden.mockReturnValue(false);
    fireEvent(document, new Event("visibilitychange"));
    await screen.findByText("Source epoch 2");
    await act(async () => rejectEnd(new Error("Retired source End failure")));
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.getByText("Source epoch 2")).toBeDefined();
  });

  it("does not report transmission before PTT admission and clears a rejected request", async () => {
    let rejectPress: (reason: Error) => void = () => {};
    const active = {
      ...v4Client,
      service_ready: true,
      authorized: true,
      provider_ready: true,
      input_ready: true,
      output_ready: true,
      operation_active: true,
      conversation_mode: "training",
      core_applicable: false,
    };
    invoke.mockImplementation(
      (command: string, args?: { request: NativeOwnedEffectRequest }) => {
        if (command === "get_bootstrap") return Promise.resolve(bootstrap);
        if (command === "read_native_state") return Promise.resolve(active);
        if (command === "client_owned_effect") {
          if (args?.request.action === "reserve")
            return Promise.resolve({ token: "press-1" });
          if (args?.request.action === "cleanup") return Promise.resolve(null);
          return new Promise((_resolve, reject) => {
            rejectPress = reject;
          });
        }
        throw new Error(`unexpected command: ${command}`);
      },
    );
    render(<App />);
    const ptt = await screen.findByRole("button", { name: "PTT" });
    await waitFor(() => expect(ptt.hasAttribute("disabled")).toBe(false));
    expect(screen.getByText("End discards this training drill.")).toBeVisible();
    fireEvent.pointerDown(ptt);
    expect(screen.getByText("Requesting…")).toBeDefined();
    expect(ptt.getAttribute("aria-pressed")).toBe("false");
    await waitFor(() =>
      expect(invoke).toHaveBeenCalledWith("client_owned_effect", {
        request: { action: "begin", token: "press-1" },
      }),
    );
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
  expect(screen.getByRole("heading", { name: "This client" })).toBeDefined();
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

it("binds DOM cleanup and commands to the realm across remount", async () => {
  invoke.mockImplementation(async (command: string) => {
    if (command === "get_bootstrap") return bootstrap;
    if (command === "read_native_state") return client;
    throw new Error(`unexpected command: ${command}`);
  });
  const add = vi.spyOn(window, "addEventListener");
  const remove = vi.spyOn(window, "removeEventListener");
  const view = render(<App />);
  await screen.findByText(client.recovery);
  const descriptor = Object.getOwnPropertyDescriptor(
    window,
    "__KIKI_NATIVE_STATE_DOCUMENT_ID__",
  )!;
  const documentId = descriptor.get!();
  expect(documentId).toMatch(/^[0-9a-f]{32}$/);
  expect(descriptor.configurable).toBe(false);
  const oldIdentity = identity!;
  view.unmount();
  await waitFor(() =>
    expect(
      observationCalls.some(
        ([command]) => command === "unsubscribe_native_state",
      ),
    ).toBe(true),
  );
  const listener = add.mock.calls.find(
    ([name]) => name === "native-state-dirty",
  )![1];
  expect(remove).toHaveBeenCalledWith("native-state-dirty", listener);
  render(<App />);
  await screen.findByText(client.recovery);
  expect(descriptor.get!()).toBe(documentId);
  const before = observationCalls.length;
  await observeWithTestClock(300, () =>
    window.dispatchEvent(
      new CustomEvent("native-state-dirty", {
        detail: { identity: oldIdentity },
      }),
    ),
  );
  expect(observationCalls).toHaveLength(before);
  for (const [, args] of observationCalls)
    expect(args?.documentId).toBe(documentId);
});

it("joins old cleanup across module re-evaluation before admitting a successor", async () => {
  let nextRecovery = client.recovery;
  invoke.mockImplementation(async (command: string) => {
    if (command === "get_bootstrap") return bootstrap;
    if (command === "read_native_state")
      return { ...client, recovery: nextRecovery };
    throw new Error(`unexpected command: ${command}`);
  });
  let release!: () => void;
  holdUnsubscribe = new Promise<void>((resolve) => {
    release = resolve;
  });
  const add = vi.spyOn(window, "addEventListener");
  const remove = vi.spyOn(window, "removeEventListener");
  const first = render(<App />);
  await screen.findByText(client.recovery);
  const firstSubscription = identity?.subscription_id;
  const documentId = (
    window as Window & { __KIKI_NATIVE_STATE_DOCUMENT_ID__?: string }
  ).__KIKI_NATIVE_STATE_DOCUMENT_ID__;
  const oldListener = add.mock.calls.find(
    ([name]) => name === "native-state-dirty",
  )?.[1];
  first.unmount();
  await waitFor(() =>
    expect(
      observationCalls.some(([name]) => name === "unsubscribe_native_state"),
    ).toBe(true),
  );
  expect(remove).toHaveBeenCalledWith("native-state-dirty", oldListener);
  const unsubscribe = observationCalls.find(
    ([name]) => name === "unsubscribe_native_state",
  )?.[1];
  expect(unsubscribe).toEqual({
    documentId,
    subscriptionId: firstSubscription,
  });

  const original = await import("../core/nativeStateObservation");
  vi.resetModules();
  const reloaded = await import("../core/nativeStateObservation");
  expect(reloaded.nativeStateObservation).toBe(original.nativeStateObservation);
  expect(reloaded.nativeClientProjection).toBe(original.nativeClientProjection);
  function RefreshedConsumer() {
    const { envelope } = useSyncExternalStore(
      reloaded.nativeClientProjection.subscribe,
      reloaded.nativeClientProjection.getState,
    );
    return <div>{envelope?.snapshot.recovery}</div>;
  }
  render(<RefreshedConsumer />);
  nextRecovery = "Fresh successor projection";
  expect(add.mock.calls.filter(([name]) => name === "pagehide")).toEqual([
    ["pagehide", retireDcsDocument],
  ]);
  expect(remove).toHaveBeenCalledWith("pagehide", retireDcsDocument);
  await observeWithTestClock(20, () =>
    reloaded.nativeStateObservation.setEligible(true),
  );
  expect(
    observationCalls.filter(([name]) => name === "subscribe_native_state"),
  ).toHaveLength(1);
  release();
  await waitFor(() =>
    expect(
      observationCalls.filter(([name]) => name === "subscribe_native_state"),
    ).toHaveLength(2),
  );
  expect(
    observationCalls
      .filter(([name]) => name === "subscribe_native_state")
      .map(([, args]) => args),
  ).toEqual([{ documentId }, { documentId }]);
  const secondSubscription = identity?.subscription_id;
  expect(secondSubscription).not.toBe(firstSubscription);
  await waitFor(() =>
    expect(
      observationCalls.some(
        ([name, args]) =>
          name === "read_native_state" &&
          args?.subscriptionId === secondSubscription,
      ),
    ).toBe(true),
  );
  expect(await screen.findByText("Fresh successor projection")).toBeDefined();
  const reads = observationCalls
    .filter(([name]) => name === "read_native_state")
    .map(([, args]) => args);
  expect(reads).toContainEqual({
    documentId,
    subscriptionId: firstSubscription,
  });
  expect(reads).toContainEqual({
    documentId,
    subscriptionId: secondSubscription,
  });
  reloaded.nativeStateObservation.setEligible(false);
  await waitFor(() =>
    expect(
      observationCalls.filter(([name]) => name === "unsubscribe_native_state"),
    ).toHaveLength(2),
  );
  expect(
    observationCalls.filter(
      ([name]) => name === "unsubscribe_native_state",
    )[1][1],
  ).toEqual({ documentId, subscriptionId: secondSubscription });
});

it("parks a cached realm and suppresses focus and retry reentry", async () => {
  invoke.mockImplementation(async (command: string) => {
    if (command === "get_bootstrap") return bootstrap;
    if (command === "read_native_state") return client;
    throw new Error(`unexpected command: ${command}`);
  });
  render(<App />);
  await screen.findByText(client.recovery);
  window.dispatchEvent(
    new PageTransitionEvent("pagehide", { persisted: true }),
  );
  await waitFor(() =>
    expect(
      observationCalls.some(
        ([command]) => command === "unsubscribe_native_state",
      ),
    ).toBe(true),
  );
  expect(
    Object.getOwnPropertyDescriptor(
      window,
      "__KIKI_NATIVE_STATE_DOCUMENT_ID__",
    )!.get!(),
  ).toBeUndefined();
  const before = observationCalls.length;
  const { nativeStateObservation } = await import(
    "../core/nativeStateObservation"
  );
  await observeWithTestClock(300, () => {
    fireEvent.focus(window);
    fireEvent(document, new Event("visibilitychange"));
    nativeStateObservation.retry();
  });
  expect(observationCalls).toHaveLength(before);
});
