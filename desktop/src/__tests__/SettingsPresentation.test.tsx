import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { defaults as runtimeDefaults } from "../../preview/defaults";
import App from "../App";
import { SettingsView } from "../components/views/SettingsView";
import type { SettingsAction } from "../contracts/SettingsAction";
import type { SettingsPresentationVisibility } from "../contracts/SettingsPresentationVisibility";
import { useConnectionStore } from "../stores/connectionStore";
import { useSessionStore } from "../stores/sessionStore";
import { useUiStore } from "../stores/uiStore";

type VisibilityHandler = (event: {
  payload: SettingsPresentationVisibility;
}) => void;
const native = vi.hoisted(() => ({
  invoke: vi.fn(),
  listening: undefined as VisibilityHandler | undefined,
  visible: vi.fn(),
  disconnect: undefined as (() => void) | undefined,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: native.invoke,
  Channel: class {
    onmessage = () => {};
  },
}));
vi.mock("@tauri-apps/api/path", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/path")>()),
  isAbsolute: (path: string) =>
    native.invoke("plugin:path|is_absolute", { path }),
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    listen: async (_event: string, listener: VisibilityHandler) => {
      native.listening = listener;
      return () => {
        if (native.listening === listener) native.listening = undefined;
      };
    },
  }),
}));
vi.mock("../core/nativeStateObservation", () => {
  const state = { envelope: null, paused: false, unavailable: null };
  return {
    currentNativeDocumentId: () => "document-test",
    nativeClientProjection: {
      subscribe: () => () => {},
      getState: () => state,
    },
    nativeStateObservation: { setEligible: vi.fn(), retry: vi.fn() },
  };
});
vi.mock("../components/AudioStatusPanel", () => ({
  AudioStatusPanel: () => null,
}));
vi.mock("@ionic/react", () => {
  const Element = ({ children }: { children?: ReactNode }) => (
    <div>{children}</div>
  );
  return {
    setupIonicReact: () => {},
    IonApp: Element,
    IonBadge: Element,
    IonButtons: Element,
    IonContent: Element,
    IonFooter: Element,
    IonHeader: Element,
    IonItem: Element,
    IonList: Element,
    IonPage: Element,
    IonSelect: Element,
    IonSelectOption: Element,
    IonTitle: Element,
    IonToolbar: Element,
    IonButton: ({
      children,
      onClick,
      disabled,
    }: {
      children?: ReactNode;
      onClick?: () => void;
      disabled?: boolean;
    }) => (
      <button type="button" onClick={onClick} disabled={disabled}>
        {children}
      </button>
    ),
    IonModal: ({
      children,
      isOpen,
      onWillDismiss,
      onDidDismiss,
    }: {
      children?: ReactNode;
      isOpen: boolean;
      onWillDismiss: () => void;
      onDidDismiss: () => void;
    }) =>
      isOpen ? (
        <div role="dialog" aria-label="Conversation settings">
          {children}
          <button
            type="button"
            onClick={() => {
              onWillDismiss();
              onDidDismiss();
            }}
          >
            Dismiss modal
          </button>
        </div>
      ) : (
        <button type="button" onClick={onDidDismiss}>
          Finish dismissal
        </button>
      ),
  };
});

function replies(open: (generation: number) => Promise<unknown>) {
  native.invoke.mockImplementation(
    async (command: string, args: Record<string, unknown>) => {
      switch (command) {
        case "get_bootstrap":
          return {
            current_mode: "rio_client",
            pending_restart_mode: null,
            restart_required: false,
            error: null,
            config_path: "/test/config/frontend.json",
          };
        case "get_frontend_selection":
          return { last_view: "native" };
        case "get_settings_presentation_visibility":
          return native.visible();
        case "open_frontend_settings":
          return `grant-${args.viewGeneration}`;
        case "select_local_integration_target":
          return { selected: true, changed: true };
        case "open_settings_session":
          return open(Number(args.viewGeneration));
        case "close_settings_session":
        case "retire_settings_view":
          return undefined;
        case "wait_settings_disconnect":
          return new Promise<void>((resolve) => {
            native.disconnect = resolve;
          });
        case "settings_action":
          throw new Error("Isolated editor read unavailable");
        default:
          throw new Error(`Unexpected native command ${command}`);
      }
    },
  );
}

function callArgs(command: string) {
  return native.invoke.mock.calls
    .filter(([name]) => name === command)
    .map(([, args]) => args);
}

function changeVisibility(visible: boolean, revision: number) {
  act(() => native.listening?.({ payload: { visible, revision } }));
}

beforeEach(() => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  native.visible.mockResolvedValue({ visible: true, revision: 0 });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  native.invoke.mockReset();
  native.visible.mockReset();
  native.disconnect = undefined;
});

it("retires an externally dismissed Frontend view before its ready session arrives", async () => {
  let late!: (value: unknown) => void;
  replies(
    () =>
      new Promise((resolve) => {
        late = resolve;
      }),
  );
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  await waitFor(() =>
    expect(callArgs("open_settings_session")).toHaveLength(1),
  );
  const [opening] = callArgs("open_settings_session");
  fireEvent.click(screen.getByRole("button", { name: "Dismiss modal" }));
  await waitFor(() =>
    expect(callArgs("retire_settings_view")).toContainEqual({
      viewGeneration: opening.viewGeneration,
    }),
  );
  expect(screen.queryByRole("dialog")).toBeNull();
  await act(async () => late({ session_id: "late", temporary: "unsupported" }));
  expect(callArgs("close_settings_session")).toContainEqual({
    session: "late",
  });
  expect(callArgs("settings_action")).toEqual([]);
});

it("keeps first target selection available on refusal and requires explicit reopen", async () => {
  const open = vi
    .fn()
    .mockRejectedValueOnce("unavailable")
    .mockResolvedValue({ session_id: "ready", temporary: "unsupported" });
  replies(open);
  render(<App />);
  const settings = await screen.findByRole("button", {
    name: "Settings",
  });
  fireEvent.click(settings);
  await screen.findByText("Local Integration settings are unavailable.");
  fireEvent.click(
    screen.getByRole("button", { name: "Select local Integration" }),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  fireEvent.click(
    screen.getByRole("button", { name: "Finish dismissal", hidden: true }),
  );
  expect(open).toHaveBeenCalledTimes(1);
  fireEvent.click(settings);
  expect(
    await screen.findByRole("button", { name: "Start microphone test" }),
  ).toBeDisabled();
  expect(open).toHaveBeenCalledTimes(2);
});

it("reopens the mounted modal on native show and keeps selection available after disconnect", async () => {
  replies(async (generation) => ({
    session_id: `session-${generation}`,
    temporary: "unsupported",
  }));
  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  await screen.findByRole("button", { name: "Start microphone test" });
  const [first] = callArgs("open_settings_session");
  changeVisibility(false, 2);
  await waitFor(() =>
    expect(callArgs("retire_settings_view")).toContainEqual({
      viewGeneration: first.viewGeneration,
    }),
  );
  expect(screen.getByRole("dialog")).toBeVisible();
  expect(
    screen.queryByRole("button", { name: "Start microphone test" }),
  ).toBeNull();

  changeVisibility(true, 3);
  await screen.findByRole("button", { name: "Start microphone test" });
  const [, second] = callArgs("open_settings_session");
  expect(second.viewGeneration).toBeGreaterThan(first.viewGeneration);
  changeVisibility(false, 2);
  expect(
    screen.getByRole("button", { name: "Start microphone test" }),
  ).toBeDisabled();
  await act(async () => native.disconnect?.());
  expect(
    await screen.findByText(/Local Integration disconnected/),
  ).toBeVisible();
  expect(
    screen.queryByRole("button", { name: "Start microphone test" }),
  ).toBeNull();
  expect(callArgs("retire_settings_view")).toEqual([
    { viewGeneration: first.viewGeneration },
  ]);
  expect(callArgs("open_settings_session")).toHaveLength(2);

  const select = screen.getByRole("button", {
    name: "Select local Integration",
  });
  expect(select).toBeEnabled();
  fireEvent.click(select);
  await waitFor(() =>
    expect(callArgs("select_local_integration_target")).toEqual([
      { session: `grant-${second.viewGeneration}` },
    ]),
  );
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(callArgs("retire_settings_view")).toContainEqual({
    viewGeneration: second.viewGeneration,
  });
  expect(callArgs("open_settings_session")).toHaveLength(2);
});

it.each([
  ["Dashboard", "Grok save"],
  ["window hide", "Grok save"],
  ["Dashboard", "Rio Apply"],
  ["window hide", "Rio Apply"],
])("recovers after %s retires Settings during %s", async (destination, step) => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
  const priorUi = useUiStore.getState();
  const priorConnection = useConnectionStore.getState().initialize;
  const priorSession = useSessionStore.getState().initialize;
  useUiStore.setState({
    activeTab: "settings",
    loading: false,
    initialize: async () => {},
  });
  useConnectionStore.setState({ initialize: async () => () => {} });
  useSessionStore.setState({ initialize: async () => () => {} });
  let release!: () => void;
  const gate = new Promise<void>((r) => {
    release = r;
  });
  let runtime = structuredClone(runtimeDefaults);
  let revision = 1;
  let writes = 0;
  replies(async (generation) => ({
    session_id: "integration-" + generation,
    temporary: "unsupported",
  }));
  const fallback = native.invoke.getMockImplementation()!;
  native.invoke.mockImplementation(
    async (command: string, args: { action?: SettingsAction }) => {
      if (command === "get_bootstrap")
        return {
          current_mode: "local_runtime",
          config_path: "/fixture/settings.json",
          pending_restart_mode: null,
          restart_required: false,
          error: null,
        };
      if (command === "get_rio_preferences")
        return { provider: "grok", openai_auth_path: "C:/fixture/auth.json" };
      if (command === "get_process_status")
        return [{ name: "Rio", state: "Running", pid: 1, uptime_seconds: 1 }];
      if (command === "plugin:path|is_absolute") {
        expect(args).toEqual({ path: "auth.json" });
        return false;
      }
      if (command === "apply_rio_preferences") {
        await gate;
        return { provider: "grok", openai_auth_path: "C:/fixture/auth.json" };
      }
      if (command === "settings_action") {
        const action = args.action;
        if (
          action?.action === "read" &&
          action.resource.resource === "runtime_settings"
        )
          return {
            result: "read",
            value: {
              resource: action.resource,
              revision: String(revision),
              defaults: false,
              document: {
                kind: "runtime_settings",
                value: structuredClone(runtime),
              },
            },
          };
        if (action?.action === "application_state")
          return { result: "application_state", value: [] };
        if (
          action?.action === "update" &&
          action.update.document.kind === "runtime_settings"
        ) {
          runtime = structuredClone(action.update.document.value);
          writes++;
          revision++;
          if (step === "Grok save") {
            await gate;
            throw new Error("fixture lost reply");
          }
          return {
            result: "commit",
            value: {
              resource: action.update.resource,
              status: "committed",
              revision: String(revision),
              application: "restart_required",
              error: null,
              fields: [
                {
                  key: "xai.voice",
                  application: "restart_required",
                  applied_revision: null,
                },
              ],
            },
          };
        }
      }
      return fallback(command, args);
    },
  );
  try {
    render(<App />);
    const tab = await screen.findByRole("button", { name: "AI provider" });
    fireEvent.click(tab);
    const provider = await screen.findByLabelText("AI provider");
    fireEvent.change(provider, { target: { value: "openai" } });
    fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
      target: { value: "C:/fixture/inactive.json" },
    });
    fireEvent.change(provider, { target: { value: "grok" } });
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.click(
      screen.getByRole("button", {
        name: /Apply (provider settings|and restart Rio)/,
      }),
    );
    await waitFor(() => expect(writes).toBe(1));
    if (step === "Rio Apply")
      await waitFor(() =>
        expect(callArgs("apply_rio_preferences")).toHaveLength(1),
      );
    if (destination === "Dashboard") {
      fireEvent.click(screen.getByRole("button", { name: "Dashboard" }));
      fireEvent.click(
        await screen.findByRole("button", { name: "Configure AI provider" }),
      );
    } else {
      changeVisibility(false, 1);
      await waitFor(() =>
        expect(screen.queryByLabelText("Grok voice")).toBeNull(),
      );
      changeVisibility(true, 2);
    }
    expect(
      await screen.findByText("Applying provider settings…"),
    ).toBeVisible();
    if (destination === "Dashboard")
      expect(await screen.findByLabelText("AI provider")).toBeDisabled();
    await act(async () => release());
    if (step === "Grok save") {
      await screen.findByText(/Saved settings match the requested values/);
      expect(
        await screen.findByRole("button", { name: "Restart Rio" }),
      ).toBeEnabled();
    } else {
      await waitFor(() =>
        expect(screen.getByLabelText("AI provider")).toBeEnabled(),
      );
      expect(screen.queryByText(/activation was not confirmed/)).toBeNull();
      expect(screen.queryByRole("button", { name: "Restart Rio" })).toBeNull();
    }
    if (destination === "Dashboard")
      expect(screen.getByLabelText("AI provider")).toHaveFocus();
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Ara");
    if (destination === "Dashboard" && step === "Grok save") {
      fireEvent.change(screen.getByLabelText("AI provider"), {
        target: { value: "openai" },
      });
      fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
        target: { value: "auth.json" },
      });
      fireEvent.click(
        screen.getByRole("button", {
          name: /Apply (provider settings|and restart Rio)/,
        }),
      );
      expect(
        await screen.findByText(
          /Enter an absolute path to the OpenAI auth file/,
        ),
      ).toBeVisible();
      expect(screen.getByRole("button", { name: "Restart Rio" })).toBeEnabled();
      expect(callArgs("apply_rio_preferences")).toHaveLength(0);
      expect(callArgs("restart_rio")).toHaveLength(0);
      expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
        "auth.json",
      );
    }
    fireEvent.click(
      screen.getByRole("button", {
        name: step === "Grok save" ? "Open Rio service controls" : "Dashboard",
      }),
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "Configure AI provider" }),
    );
    fireEvent.change(await screen.findByLabelText("AI provider"), {
      target: { value: "openai" },
    });
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
      destination === "Dashboard" && step === "Grok save"
        ? "auth.json"
        : "C:/fixture/inactive.json",
    );
    expect(writes).toBe(1);
    expect(callArgs("apply_rio_preferences")).toHaveLength(
      step === "Rio Apply" ? 1 : 0,
    );
    expect(callArgs("retire_settings_view")).toHaveLength(2);
  } finally {
    release();
    cleanup();
    useUiStore.setState(priorUi);
    useConnectionStore.setState({ initialize: priorConnection });
    useSessionStore.setState({ initialize: priorSession });
  }
});

it("retains the mounted Integration tab and opens a fresh view after native show", async () => {
  replies(async (generation) => ({
    session_id: `local-${generation}`,
    temporary: "unsupported",
  }));
  render(<SettingsView active onRioRestart={async () => {}} />);
  await screen.findByRole("button", { name: "Start microphone test" });
  const [first] = callArgs("open_settings_session");
  expect(callArgs("open_frontend_settings")).toEqual([]);
  changeVisibility(false, 7);
  expect(screen.getByRole("button", { name: "Restart runtime" })).toBeVisible();
  await waitFor(() =>
    expect(callArgs("retire_settings_view")).toContainEqual({
      viewGeneration: first.viewGeneration,
    }),
  );
  expect(
    screen.queryByRole("button", { name: "Start microphone test" }),
  ).toBeNull();
  changeVisibility(true, 8);
  await screen.findByRole("button", { name: "Start microphone test" });
  const [, second] = callArgs("open_settings_session");
  expect(second.viewGeneration).toBeGreaterThan(first.viewGeneration);
  expect(callArgs("wait_settings_disconnect")).toEqual([]);
});

it.each([
  false,
  true,
])("keeps Frontend save and checks the resource and revision of delayed detail (%s)", async (includeMatching) => {
  replies(async () => ({
    session_id: "frontend-ready",
    temporary: "unsupported",
  }));
  const fallback = native.invoke.getMockImplementation();
  let publishDetail!: (value: unknown) => void;
  const resource = { resource: "runtime_environment" };
  const commit = {
    resource,
    status: "committed",
    revision: "saved",
    application: "apply_failed",
    error: null,
    fields: [],
  };
  native.invoke.mockImplementation(
    async (command: string, args: { action?: SettingsAction }) => {
      if (command !== "settings_action") return fallback?.(command, args);
      const action = args.action;
      if (
        action?.action === "read" &&
        action.resource.resource === "runtime_environment"
      ) {
        return {
          result: "read",
          value: {
            resource,
            revision: "initial",
            defaults: false,
            document: {
              kind: "runtime_environment",
              value: { KIKI_RIO_PORT: "7202" },
            },
          },
        };
      }
      if (action?.action === "application_state") {
        if (action.revision === "saved") {
          return new Promise((resolve) => {
            publishDetail = resolve;
          });
        }
        return { result: "application_state", value: [] };
      }
      if (action?.action === "update")
        return { result: "commit", value: commit };
      throw new Error("Resource unavailable in the editor fixture");
    },
  );

  render(<App />);
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const input = await screen.findByLabelText("KIKI_RIO_PORT");
  fireEvent.change(input, { target: { value: "7203" } });
  fireEvent.click(screen.getByRole("button", { name: "Save Environment" }));
  expect(await screen.findByText("Saved. apply failed")).toBeVisible();
  expect(callArgs("settings_action")).toContainEqual({
    session: "frontend-ready",
    action: { action: "application_state", resource, revision: "saved" },
  });

  const wrongField = {
    key: "unrelated-field",
    application: "restart_required",
    applied_revision: null,
  };
  const detail = [
    {
      ...commit,
      resource: { resource: "runtime_settings" },
      fields: [wrongField],
    },
    { ...commit, revision: "older", fields: [wrongField] },
  ];
  const matching = {
    ...commit,
    fields: [
      {
        key: "KIKI_RIO_PORT",
        application: "apply_failed",
        applied_revision: null,
      },
      {
        key: "KIKI_RIO_HOST",
        application: "restart_required",
        applied_revision: null,
      },
    ],
  };
  await act(async () =>
    publishDetail({
      result: "application_state",
      value: includeMatching ? [...detail, matching] : detail,
    }),
  );
  expect(screen.getByText("Saved. apply failed")).toBeVisible();
  expect(screen.queryByText(/unrelated-field/)).toBeNull();
  if (includeMatching) {
    expect(screen.getByText("KIKI_RIO_PORT: apply failed")).toBeVisible();
    expect(screen.getByText("KIKI_RIO_HOST: restart required")).toBeVisible();
  } else {
    expect(screen.queryByText("KIKI_RIO_PORT: apply failed")).toBeNull();
  }
});

it.each([
  true,
  false,
])("requires explicit reopen when target selection settles across native hide and show (%s)", async (confirmed) => {
  replies(async (generation) => ({
    session_id: `setting-${generation}`,
    temporary: "unsupported",
  }));
  const fallback = native.invoke.getMockImplementation();
  let settle!: () => void;
  native.invoke.mockImplementation(
    async (command: string, args: Record<string, unknown>) => {
      if (command !== "select_local_integration_target")
        return fallback?.(command, args);
      return new Promise((resolve, reject) => {
        settle = () =>
          confirmed
            ? resolve({ selected: true, changed: true })
            : reject(new Error("Selection reply unavailable"));
      });
    },
  );

  render(<App />);
  const settings = await screen.findByRole("button", { name: "Settings" });
  fireEvent.click(settings);
  await screen.findByRole("button", { name: "Start microphone test" });
  fireEvent.click(
    screen.getByRole("button", { name: "Select local Integration" }),
  );
  await waitFor(() =>
    expect(callArgs("select_local_integration_target")).toHaveLength(1),
  );
  const [first] = callArgs("open_settings_session");
  changeVisibility(false, 2);
  changeVisibility(true, 3);
  expect(callArgs("retire_settings_view")).toContainEqual({
    viewGeneration: first.viewGeneration,
  });
  expect(callArgs("open_settings_session")).toHaveLength(1);

  await act(async () => settle());
  expect(screen.queryByRole("dialog")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Finish dismissal" }));
  expect(callArgs("open_settings_session")).toHaveLength(1);

  fireEvent.click(settings);
  await screen.findByRole("button", { name: "Start microphone test" });
  expect(callArgs("open_settings_session")).toHaveLength(2);
});

it("retains the session when the initial visibility sample fails after a native show", async () => {
  let rejectSample!: (error: Error) => void;
  native.visible.mockImplementation(
    () =>
      new Promise((_resolve, reject) => {
        rejectSample = reject;
      }),
  );
  replies(async () => ({
    session_id: "visible-after-show",
    temporary: "unsupported",
  }));
  render(<SettingsView active onRioRestart={async () => {}} />);
  await waitFor(() => expect(native.visible).toHaveBeenCalled());
  changeVisibility(true, 1);
  await screen.findByRole("button", { name: "Start microphone test" });
  await act(async () => rejectSample(new Error("Stale visibility sample")));
  expect(
    screen.getByRole("button", { name: "Start microphone test" }),
  ).toBeDisabled();
  expect(callArgs("retire_settings_view")).toEqual([]);
});

it.each([
  false,
  true,
])("closes a late session in isolation after native hide and show (Frontend: %s)", async (frontend) => {
  let late!: (value: unknown) => void;
  const open = vi
    .fn()
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          late = resolve;
        }),
    )
    .mockResolvedValue({ session_id: "successor", temporary: "unsupported" });
  native.visible.mockResolvedValue({ visible: true, revision: 4 });
  replies(open);
  if (frontend) {
    render(<App />);
    fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  } else {
    render(<SettingsView active onRioRestart={async () => {}} />);
  }
  await waitFor(() => expect(open).toHaveBeenCalledTimes(1));
  changeVisibility(false, 5);
  changeVisibility(true, 6);
  await screen.findByRole("button", { name: "Start microphone test" });

  const [first, successor] = callArgs("open_settings_session");
  expect(first.presentationRevision).toBe(4);
  expect(successor.presentationRevision).toBe(6);
  expect(successor.viewGeneration).toBeGreaterThan(first.viewGeneration);
  expect(callArgs("open_frontend_settings")).toEqual(
    frontend ? [first, successor] : [],
  );
  await act(async () => late({ session_id: "late", temporary: "unsupported" }));
  expect(callArgs("close_settings_session")).toEqual([{ session: "late" }]);
  expect(callArgs("retire_settings_view")).toEqual([
    { viewGeneration: first.viewGeneration },
  ]);
  expect(
    screen.getByRole("button", { name: "Start microphone test" }),
  ).toBeDisabled();
});

it.each([
  false,
  true,
])("ignores a stale initial visibility reply (visible: %s)", async (visible) => {
  let sample!: (value: SettingsPresentationVisibility) => void;
  native.visible.mockImplementation(
    () =>
      new Promise((resolve) => {
        sample = resolve;
      }),
  );
  replies(async () => ({ session_id: "current", temporary: "unsupported" }));
  render(<SettingsView active onRioRestart={async () => {}} />);
  await waitFor(() => expect(native.visible).toHaveBeenCalled());
  changeVisibility(false, 8);
  changeVisibility(true, 9);
  await screen.findByRole("button", { name: "Start microphone test" });
  await act(async () => sample({ visible, revision: 7 }));
  expect(callArgs("open_settings_session")).toEqual([
    expect.objectContaining({ presentationRevision: 9 }),
  ]);
  expect(callArgs("retire_settings_view")).toEqual([]);
});

it("Windows keeps a newer Settings presentation when an older selection settles", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
  let finish!: (value: unknown) => void;
  replies(async (generation) => ({
    session_id: `session-${generation}`,
    temporary: "unsupported",
  }));
  const base = native.invoke.getMockImplementation()!;
  native.invoke.mockImplementation(
    (command: string, args: Record<string, unknown>) => {
      if (command === "select_local_integration_target")
        return new Promise((resolve) => {
          finish = resolve;
        });
      if (command === "save_frontend_view") return Promise.resolve();
      return base(command, args);
    },
  );
  render(<App />);
  fireEvent.click(
    await screen.findByRole("button", { name: "DCS observation" }),
  );
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const select = await screen.findByRole("button", {
    name: "Select local Integration",
  });
  await waitFor(() => expect(select).toBeEnabled());
  fireEvent.click(select);
  fireEvent.click(screen.getByRole("button", { name: "Close Settings" }));
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  expect(callArgs("open_frontend_settings")).toHaveLength(1);
  await act(async () => finish({ selected: true, changed: true }));
  await waitFor(() =>
    expect(callArgs("open_frontend_settings")).toHaveLength(2),
  );
  expect(screen.getByRole("button", { name: "Close Settings" })).toBeVisible();
});

it("Windows suspends reopening while selection is pending across hide and show", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Win32");
  let finish!: (value: unknown) => void;
  replies(async (generation) => ({
    session_id: `session-${generation}`,
    temporary: "unsupported",
  }));
  const base = native.invoke.getMockImplementation()!;
  native.invoke.mockImplementation(
    (command: string, args: Record<string, unknown>) => {
      if (command === "select_local_integration_target")
        return new Promise((resolve) => {
          finish = resolve;
        });
      if (command === "save_frontend_view") return Promise.resolve();
      return base(command, args);
    },
  );
  render(<App />);
  fireEvent.click(
    await screen.findByRole("button", { name: "DCS observation" }),
  );
  fireEvent.click(await screen.findByRole("button", { name: "Settings" }));
  const select = await screen.findByRole("button", {
    name: "Select local Integration",
  });
  await waitFor(() => expect(select).toBeEnabled());
  fireEvent.click(select);
  changeVisibility(false, 2);
  changeVisibility(true, 3);
  expect(callArgs("open_frontend_settings")).toHaveLength(1);
  await act(async () => finish({ selected: true, changed: true }));
  await waitFor(() =>
    expect(screen.getByRole("button", { name: "Settings" })).toBeVisible(),
  );
  expect(callArgs("open_frontend_settings")).toHaveLength(1);
  fireEvent.click(screen.getByRole("button", { name: "Settings" }));
  await waitFor(() =>
    expect(callArgs("open_frontend_settings")).toHaveLength(2),
  );
});

it("Linux shows its fixed deployment without a mode switch or Windows Integration picker", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("Linux x86_64");
  replies(async (generation) => ({
    session_id: `session-${generation}`,
    temporary: "unsupported",
  }));
  render(<App />);
  expect(
    await screen.findByRole("heading", {
      name: "Native conversation unavailable",
    }),
  ).toBeVisible();
  expect(
    screen.getByRole("heading", { name: "Deployment mode" }),
  ).toBeVisible();
  expect(screen.getByText("Running: Rio client")).toBeVisible();
  expect(screen.queryByLabelText("Mode after restart")).toBeNull();
  expect(
    screen.queryByRole("button", { name: "Select local Integration" }),
  ).toBeNull();
});
