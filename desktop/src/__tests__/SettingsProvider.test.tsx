import { deferred } from "../../test-support/runtimeSettingsFake";
import { DashboardView } from "../components/views/DashboardView";
import { RioProviderControls } from "../components/views/RioProviderControls";
import { useUiStore } from "../stores/uiStore";
import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  fixture,
  previewFixture,
} from "../../test-support/settingsModuleFixture";
import { IntegrationSettingsHost } from "../components/settings/SettingsModule";
import {
  createProviderApplyStore,
  SettingsNavigation,
  type SettingsSection,
} from "../components/settings/SettingsNavigation";
import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import * as processApi from "../core/processApi";
import type { SettingsOperations } from "../core/settingsHost";
import { useConnectivityStore } from "../stores/connectivityStore";

afterEach(cleanup);

describe("Integration AI provider settings", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    useConnectivityStore.getState().reset();
  });
  function host(provider: processApi.RioPreferences["provider"] = "grok") {
    const f = fixture();
    const providerApply = createProviderApplyStore(() =>
      processApi.getProcessStatus(),
    );
    vi.spyOn(processApi, "isAbsoluteRioPath").mockResolvedValue(true);
    const defaultPath = "C:\\Users\\Fixture\\.codex\\auth.json";
    let prefs: processApi.RioPreferences = {
      provider,
      openai_auth_path: defaultPath,
    };
    vi.spyOn(processApi, "getRioPreferences").mockImplementation(async () => ({
      ...prefs,
    }));
    const apply = vi
      .spyOn(processApi, "applyRioPreferences")
      .mockImplementation(async (next) => {
        prefs = {
          ...next,
          openai_auth_path: next.openai_auth_path ?? defaultPath,
        };
        return prefs;
      });
    vi.spyOn(processApi, "getProcessStatus").mockImplementation(
      async () => useConnectivityStore.getState().processStatus,
    );
    function section(
      value: SettingsSection,
      adapter: SettingsOperations = f.adapter,
    ) {
      return (
        <SettingsNavigation.Provider
          value={{
            section: value,
            providerApply,
            select: vi.fn(),
            ProviderControls: RioProviderControls,
          }}
        >
          <IntegrationSettingsHost adapter={adapter} />
        </SettingsNavigation.Provider>
      );
    }
    return { ...f, apply, section, defaultPath, providerApply };
  }

  it.each([
    "held",
    "late-admitted",
  ] as const)("releases a %s microphone lease on entering AI provider in the same session", async (timing) => {
    const f = host();
    const capture = previewFixture();
    const adapter = capture.adapter;
    vi.mocked(adapter.settingsChoices).mockImplementation(
      async (_session, category) => ({
        category,
        generation: "fixture",
        admission_health: "available",
        supported_kinds: ["capture_test"],
        entries:
          category === "audio_input"
            ? [
                {
                  id: "mic",
                  label: "Fixture mic",
                  is_default: true,
                  availability: "available",
                },
              ]
            : [],
      }),
    );
    const view = render(f.section("Audio & speech", adapter));
    const mic = await screen.findByLabelText("Test microphone");
    await within(mic).findByRole("option", { name: /Fixture mic/ });
    fireEvent.change(mic, { target: { value: "mic" } });
    fireEvent.click(
      screen.getByRole("button", { name: "Start microphone test" }),
    );
    const [session, , request] = vi.mocked(adapter.acquireTemporary).mock
      .calls[0];
    const acknowledge = () =>
      act(async () =>
        capture.acknowledge({
          kind: "capture_test",
          admission: "accepted",
          lease_id: "capture-lease",
          acquire_request_id: request,
          remaining_ms: 30000,
          maximum_remaining_ms: 300000,
        }),
      );
    if (timing === "held") await acknowledge();
    expect(adapter.releaseTemporary).not.toHaveBeenCalled();
    view.rerender(f.section("AI provider", adapter));
    expect(await screen.findByLabelText("AI provider")).toBeVisible();
    if (timing === "late-admitted") await acknowledge();
    await waitFor(() =>
      expect(adapter.releaseTemporary).toHaveBeenCalledWith(
        session,
        "capture-lease",
      ),
    );
    expect(adapter.releaseTemporary).toHaveBeenCalledTimes(1);
    expect(adapter.retireSettingsView).not.toHaveBeenCalled();
    expect(adapter.closeSession).not.toHaveBeenCalled();
  });

  function renderProviderPages(f: ReturnType<typeof host>, dashboard = false) {
    function Pages() {
      const tab = useUiStore((s) => s.activeTab);
      if (tab !== "dashboard") return f.section("AI provider");
      return (
        <SettingsNavigation.Provider
          value={{
            section: "AI provider",
            select: () => {},
            providerApply: f.providerApply,
            ProviderControls: RioProviderControls,
          }}
        >
          <DashboardView />
        </SettingsNavigation.Provider>
      );
    }
    useUiStore.setState({ activeTab: dashboard ? "dashboard" : "settings" });
    render(<Pages />);
  }

  function serviceFlow(state: "Running" | "Stopped", dashboard = false) {
    const f = host();
    useConnectivityStore.setState({
      processStatus: [{ name: "Rio", state, pid: null, uptime_seconds: null }],
    });
    const pending = deferred<void>();
    const action = vi
      .spyOn(processApi, state === "Running" ? "restartRio" : "startRio")
      .mockReturnValue(pending.promise);
    const persist = f.apply.getMockImplementation()!;
    f.apply.mockImplementationOnce(async (prefs, hint) => {
      await persist(prefs, hint);
      throw new Error("fixture reply lost");
    });
    renderProviderPages(f, dashboard);
    async function loseApplyReply() {
      fireEvent.change(await screen.findByLabelText("AI provider"), {
        target: { value: "openai" },
      });
      fireEvent.click(
        screen.getByRole("button", {
          name: /Apply (and restart Rio|provider settings)/,
        }),
      );
      await screen.findByText(/Saved settings match the requested values/);
    }
    return { f, pending, action, loseApplyReply };
  }

  it.each([
    "Running",
    "Stopped",
  ] as const)("acknowledges the corresponding Dashboard action for recovered %s Rio", async (state) => {
    const { f, action, pending, loseApplyReply } = serviceFlow(state);
    await loseApplyReply();
    fireEvent.click(screen.getByText("Open Rio service controls"));
    fireEvent.click(
      await screen.findByRole("button", {
        name: state === "Running" ? "Restart Rio" : "Start",
      }),
    );
    expect(action).toHaveBeenCalledTimes(1);
    await act(async () => pending.resolve());
    fireEvent.click(screen.getByText("Configure AI provider"));
    await screen.findByText("Saved provider · OpenAI");
    expect(screen.queryByText(/activation was not confirmed/i)).toBeNull();
    expect(
      screen.queryByRole("button", { name: /^(Start|Restart) Rio$/ }),
    ).toBeNull();
    expect(f.apply).toHaveBeenCalledTimes(1);
  });

  it("retains provider recovery after a rejected Dashboard Restart", async () => {
    const { f, action, pending, loseApplyReply } = serviceFlow("Running");
    await loseApplyReply();
    fireEvent.click(screen.getByText("Open Rio service controls"));
    fireEvent.click(await screen.findByRole("button", { name: "Restart Rio" }));
    await act(async () =>
      pending.reject(new Error("fixture restart rejected")),
    );
    fireEvent.click(screen.getByText("Configure AI provider"));
    expect(
      await screen.findByRole("button", { name: "Restart Rio" }),
    ).toBeEnabled();
    expect(action).toHaveBeenCalledTimes(1);
    expect(f.apply).toHaveBeenCalledTimes(1);
  });

  it("acknowledges Dashboard Start after Stop succeeds before its status read returns", async () => {
    const { f, loseApplyReply } = serviceFlow("Running");
    await loseApplyReply();
    fireEvent.click(screen.getByText("Open Rio service controls"));
    const held = deferred<processApi.ProcessStatus[]>();
    vi.mocked(processApi.getProcessStatus).mockReturnValueOnce(held.promise);
    let running = true;
    vi.spyOn(processApi, "stopRio").mockImplementation(async () => {
      running = false;
    });
    const start = vi
      .spyOn(processApi, "startRio")
      .mockImplementation(async () => {
        if (running) throw new Error("fixture already running");
        running = true;
      });
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await screen.findByText("Rio stop request accepted.");
    expect(screen.getByText("Rio running · Readiness unknown")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    await screen.findByText("Rio start request accepted.");
    await act(async () => held.resolve([]));
    fireEvent.click(screen.getByText("Configure AI provider"));
    await screen.findByText("Saved provider · OpenAI");
    expect(screen.queryByRole("button", { name: "Restart Rio" })).toBeNull();
    expect(start).toHaveBeenCalledTimes(1);
    expect(f.apply).toHaveBeenCalledTimes(1);
  });

  it.each([
    "Running",
    "Stopped",
  ] as const)("preserves a newer recovery when a prior Dashboard action completes for %s Rio", async (state) => {
    const { f, action, pending, loseApplyReply } = serviceFlow(state, true);
    const button = await screen.findByRole("button", {
      name: state === "Running" ? "Restart Rio" : "Start",
    });
    await waitFor(() => expect(button).toBeEnabled());
    fireEvent.click(button);
    fireEvent.click(screen.getByText("Configure AI provider"));
    await loseApplyReply();
    await act(async () => pending.resolve());
    expect(
      screen.getByRole("button", {
        name: state === "Running" ? "Restart Rio" : "Start Rio",
      }),
    ).toBeEnabled();
    expect(action).toHaveBeenCalledTimes(1);
    expect(f.apply).toHaveBeenCalledTimes(1);
  });

  it.each([
    "rejected",
    "lost before write",
  ] as const)("preserves the previous Restart after a follow-up Grok edit: %s", async (outcome) => {
    const f = host();
    useConnectivityStore.setState({
      processStatus: [
        { name: "Rio", state: "Running", pid: 1, uptime_seconds: 1 },
      ],
    });
    const update = vi.mocked(f.adapter.update);
    const persist = update.getMockImplementation()!;
    update.mockImplementationOnce(async (request) => {
      await persist(request);
      throw new Error("fixture lost voice reply");
    });
    renderProviderPages(f);
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.click(screen.getByText("Apply and restart Rio"));
    await screen.findByRole("button", { name: "Restart Rio" });
    if (outcome === "rejected")
      update.mockResolvedValueOnce({
        resource: { resource: "runtime_settings" },
        status: "rejected",
        revision: null,
        application: "restart_required",
        fields: [],
        error: null,
      });
    else
      update.mockImplementationOnce(async () => {
        vi.mocked(processApi.getRioPreferences).mockRejectedValueOnce(
          new Error("fixture failed reread"),
        );
        throw new Error("fixture lost before write");
      });
    fireEvent.change(screen.getByLabelText("Grok model"), {
      target: { value: "grok-voice-3.0" },
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    if (outcome === "rejected") await screen.findByText(/Apply was rejected/);
    else {
      const retry = await screen.findByRole("button", {
        name: "Check again",
      });
      expect(screen.queryByRole("button", { name: "Restart Rio" })).toBeNull();
      fireEvent.click(retry);
      await waitFor(() =>
        expect(screen.getByLabelText("AI provider")).toBeEnabled(),
      );
      expect(screen.getByLabelText("Grok model")).toHaveValue("grok-voice-3.0");
      expect(f.current().xai.model).toBeNull();
    }
    expect(screen.getByRole("button", { name: "Restart Rio" })).toBeEnabled();
    fireEvent.click(screen.getByText("Open Rio service controls"));
    fireEvent.click(screen.getByText("Configure AI provider"));
    expect(
      await screen.findByRole("button", { name: "Restart Rio" }),
    ).toBeEnabled();
    expect(f.current().xai.voice).toBe("Ara");
    expect(f.apply).not.toHaveBeenCalled();
  });

  it("discards an older preferences retry after a newer read and successful Apply", async () => {
    const f = host();
    renderProviderPages(f, true);
    const read = vi.mocked(processApi.getRioPreferences);
    const old = deferred<processApi.RioPreferences>();
    read
      .mockRejectedValueOnce(new Error("fixture unavailable"))
      .mockReturnValueOnce(old.promise);
    fireEvent.click(screen.getByText("Configure AI provider"));
    const reload = await screen.findByRole("button", {
      name: "Reload provider preferences",
    });
    fireEvent.click(reload);
    fireEvent.click(reload);
    fireEvent.change(await screen.findByLabelText("AI provider"), {
      target: { value: "openai" },
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    await screen.findByText("Saved provider · OpenAI");
    await act(async () =>
      old.resolve({
        provider: "grok",
        openai_auth_path: "C:/fixture/old.json",
      }),
    );
    expect(screen.getByText("Saved provider · OpenAI")).toBeVisible();
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
      f.defaultPath,
    );
    expect(f.apply).toHaveBeenCalledTimes(1);
  });

  it("keeps an acknowledged equivalent save across Dashboard navigation", async () => {
    const f = host();
    useConnectivityStore.setState({
      processStatus: [
        { name: "Rio", state: "Running", pid: 1, uptime_seconds: 1 },
      ],
    });
    const result = deferred<processApi.RioPreferences>();
    f.apply.mockReturnValueOnce(result.promise);
    renderProviderPages(f);
    fireEvent.change(await screen.findByLabelText("Grok model"), {
      target: { value: "grok-voice-3.0" },
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    const prefs = {
      provider: "grok",
      openai_auth_path: f.defaultPath,
    } as const;
    await waitFor(() =>
      expect(f.apply).toHaveBeenCalledExactlyOnceWith(prefs, false),
    );
    act(() => useUiStore.getState().setActiveTab("dashboard"));
    fireEvent.click(screen.getByText("Configure AI provider"));
    await screen.findByText("Applying provider settings…");
    await act(async () => result.resolve(prefs));
    await waitFor(() =>
      expect(screen.getByLabelText("AI provider")).toBeEnabled(),
    );
    expect(screen.getByText("Saved provider · Grok (xAI)")).toBeVisible();
    expect(screen.queryByRole("button", { name: "Restart Rio" })).toBeNull();
    expect(screen.queryByText(/activation was not confirmed/)).toBeNull();
    expect(f.current().xai.model).toBe("grok-voice-3.0");
  });

  it("reissues a pending preferences read when Settings reopens during Restart", async () => {
    const { f, action, pending, loseApplyReply } = serviceFlow("Running");
    await loseApplyReply();
    fireEvent.click(screen.getByRole("button", { name: "Restart Rio" }));
    act(() => useUiStore.getState().setActiveTab("dashboard"));
    const stale = deferred<processApi.RioPreferences>();
    const read = vi.mocked(processApi.getRioPreferences);
    read.mockReturnValueOnce(stale.promise);
    const before = read.mock.calls.length;
    fireEvent.click(screen.getByText("Configure AI provider"));
    await waitFor(() => expect(read).toHaveBeenCalledTimes(before + 1));
    await act(async () => pending.resolve());
    try {
      expect(await screen.findByLabelText("AI provider")).toHaveValue("openai");
    } finally {
      await act(async () =>
        stale.resolve({ provider: "grok", openai_auth_path: null }),
      );
    }
    expect(screen.getByLabelText("AI provider")).toHaveValue("openai");
    expect(read).toHaveBeenCalledTimes(before + 2);
    expect(action).toHaveBeenCalledTimes(1);
    expect(f.apply).toHaveBeenCalledTimes(1);
  });

  it("accepts new owner voice on explicit reload", async () => {
    const f = host();
    const view = render(f.section("AI provider"));
    await screen.findByLabelText("Grok voice");
    view.rerender(f.section("Audio & speech"));
    const next = structuredClone(f.current());
    next.xai.voice = "Ara";
    await f.adapter.update({
      resource: { resource: "runtime_settings" },
      expected_revision: "1",
      document: { kind: "runtime_settings", value: next },
    });
    const read = vi.mocked(f.adapter.read);
    const count = read.mock.calls.length;
    fireEvent.click(
      screen.getByRole("button", { name: "Reload Runtime settings" }),
    );
    await waitFor(() => expect(read.mock.calls.length).toBeGreaterThan(count));
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "Reload Runtime settings" }),
      ).toBeEnabled(),
    );
    view.rerender(f.section("AI provider"));
    expect(f.current().xai.voice).toBe("Ara");
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Ara");
  });

  it("preserves separately edited Grok fields and requires resolution of an overlapping reload", async () => {
    const f = host();
    const view = render(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.change(screen.getByLabelText("Grok model"), {
      target: { value: "fixture-model" },
    });
    view.rerender(f.section("Audio & speech"));
    const next = structuredClone(f.current());
    next.xai.voice = "Fixture remote";
    await f.adapter.update({
      resource: { resource: "runtime_settings" },
      expected_revision: "1",
      document: { kind: "runtime_settings", value: next },
    });
    const reload = screen.getByRole("button", {
      name: "Reload Runtime settings",
    });
    fireEvent.click(reload);
    await waitFor(() => expect(reload).toBeEnabled());
    view.rerender(f.section("AI provider"));
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Ara");
    expect(screen.getByLabelText("Grok model")).toHaveValue("fixture-model");
    expect(screen.getByText("Apply provider settings")).toBeDisabled();
    expect(f.apply).not.toHaveBeenCalled();
    fireEvent.click(
      screen.getByRole("button", { name: "Use latest saved values" }),
    );
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Fixture remote");
    fireEvent.click(screen.getByText("Apply provider settings"));
    await waitFor(() => expect(f.apply).toHaveBeenCalledTimes(1));
    expect(f.current().xai.voice).toBe("Fixture remote");
    expect(f.current().xai.model).toBe("fixture-model");
  });

  it("keeps the inactive path when a Grok save fails", async () => {
    const f = host();
    render(f.section("AI provider"));
    const select = await screen.findByLabelText("AI provider");
    fireEvent.change(select, { target: { value: "openai" } });
    fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
      target: { value: "C:/fixture/draft.json" },
    });
    fireEvent.change(select, { target: { value: "grok" } });
    fireEvent.change(screen.getByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    vi.mocked(f.adapter.update).mockRejectedValueOnce(
      new Error("fixture denied"),
    );
    fireEvent.click(screen.getByText("Apply provider settings"));
    await screen.findByText(/Current settings reloaded|Apply was rejected/);
    fireEvent.change(select, { target: { value: "openai" } });
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
      "C:/fixture/draft.json",
    );
  });

  it.each([
    true,
    false,
  ])("reconciles an incomplete VR override after stale provider Apply (overlap: %s)", async (overlap) => {
    const f = host();
    f.current().vr.style_overrides.opacity = 0.5;
    const view = render(f.section("VR overlay"));
    const opacity = () =>
      screen.getByLabelText("Appearance overrides opacity (0–1)");
    await screen.findByLabelText("Appearance overrides opacity (0–1)");
    fireEvent.change(opacity(), { target: { value: "-" } });
    view.rerender(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    const remote = structuredClone(f.current());
    if (overlap) remote.vr.style_overrides.opacity = 0.7;
    else remote.vr.style_overrides.padding_px = 10;
    await f.adapter.update({
      resource: { resource: "runtime_settings" },
      expected_revision: "1",
      document: { kind: "runtime_settings", value: remote },
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    await waitFor(() =>
      expect(
        vi
          .mocked(f.adapter.read)
          .mock.calls.filter(
            ([resource]) => resource.resource === "runtime_settings",
          ).length,
      ).toBeGreaterThan(1),
    );
    view.rerender(f.section("VR overlay"));
    expect(opacity()).toHaveValue("-");
    const save = screen.getByText("Save shared settings");
    expect(save).toBeDisabled();
    if (overlap) {
      await screen.findByText(/Saved Runtime settings overlap your draft/);
      expect(opacity()).toBeDisabled();
      fireEvent.click(save);
      expect(f.current().vr.style_overrides.opacity).toBe(0.7);
      expect(f.adapter.update).toHaveBeenCalledTimes(2);
      fireEvent.click(screen.getByText("Reload Runtime settings"));
      await waitFor(() => expect(opacity()).toHaveValue("0.7"));
    } else {
      expect(opacity()).toBeEnabled();
      fireEvent.change(opacity(), { target: { value: "" } });
      fireEvent.click(save);
      await waitFor(() =>
        expect(f.current().vr.style_overrides.opacity).toBeNull(),
      );
      expect(f.current().vr.style_overrides.padding_px).toBe(10);
    }
  });

  it("preserves a dirty Runtime field after a stale provider save", async () => {
    const f = host();
    const view = render(f.section("Audio & speech"));
    fireEvent.change(
      await screen.findByLabelText("Speech session timeout (seconds)"),
      { target: { value: "35" } },
    );
    view.rerender(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    f.nonUi();
    fireEvent.click(screen.getByText("Apply provider settings"));
    await screen.findByText(/Current settings reloaded|Apply was rejected/);
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Ara");
    view.rerender(f.section("Audio & speech"));
    expect(
      screen.getByLabelText("Speech session timeout (seconds)"),
    ).toHaveValue(35);
    fireEvent.click(screen.getByText("Save shared settings"));
    await waitFor(() =>
      expect(f.current().speech_session_timeout_secs).toBe(35),
    );
    expect(f.current().audio.system_volume).toBe(0.4);
  });

  it.each([
    false,
    true,
  ])("retires revision A application retry on adopting B (late result: %s)", async (late) => {
    const f = host();
    const failure: ConfigurationCommit = {
      resource: { resource: "runtime_settings" },
      status: "committed",
      revision: "1",
      application: "apply_failed",
      error: { code: "apply_failed" },
      fields: [],
    };
    let deliver!: (rows: ConfigurationCommit[]) => void;
    f.adapter.applicationDetail = vi.fn(async (_resource, revision) => {
      if (revision !== "1") return [];
      return late
        ? new Promise<ConfigurationCommit[]>((resolve) => {
            deliver = resolve;
          })
        : [failure];
    });
    const view = render(f.section("Audio & speech"));
    const oldRetry = late ? null : await screen.findByText("Retry application");
    view.rerender(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("AI provider"), {
      target: { value: "openai" },
    });
    f.apply.mockImplementationOnce(async () => {
      f.nonUi();
      throw new Error("lost apply");
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    await screen.findByText(/Current settings reloaded/);
    if (late) await act(async () => deliver([failure]));
    view.rerender(f.section("Audio & speech"));
    const retry = screen.queryByText("Retry application") ?? oldRetry;
    if (retry) fireEvent.click(retry);
    expect(f.adapter.update).not.toHaveBeenCalled();
    expect(screen.queryByText("Retry application")).toBeNull();
    fireEvent.click(screen.getByText("Save shared settings"));
    expect(
      vi.mocked(f.adapter.update).mock.lastCall?.[0].expected_revision,
    ).toBe("2");
  });

  it("publishes a provider recovery read before saving against the recovered Runtime revision", async () => {
    const f = host();
    const view = render(f.section("Audio & speech"));
    fireEvent.change(
      await screen.findByLabelText("Speech session timeout (seconds)"),
      { target: { value: "35" } },
    );
    view.rerender(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.change(screen.getByLabelText("Grok model"), {
      target: { value: "fixture-local" },
    });
    fireEvent.change(screen.getByLabelText("AI provider"), {
      target: { value: "openai" },
    });
    fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
      target: { value: "C:/fixture/draft.json" },
    });
    f.apply.mockImplementationOnce(async () => {
      const next = structuredClone(f.current());
      next.audio.system_volume = 0.4;
      next.xai.voice = "Fixture remote";
      next.xai.reasoning_effort = "none";
      await f.adapter.update({
        resource: { resource: "runtime_settings" },
        expected_revision: "1",
        document: { kind: "runtime_settings", value: next },
      });
      throw new Error("fixture rejected");
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    await screen.findByText(/Current settings reloaded/);
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
      "C:/fixture/draft.json",
    );
    fireEvent.change(screen.getByLabelText("AI provider"), {
      target: { value: "grok" },
    });
    expect(screen.getByLabelText("Grok reasoning effort")).toHaveValue("none");
    expect(screen.getByText("Apply provider settings")).toBeDisabled();
    fireEvent.click(screen.getByText("Use latest saved values"));
    fireEvent.click(screen.getByText("Apply provider settings"));
    await waitFor(() => expect(f.current().xai.model).toBe("fixture-local"));
    expect(f.current().xai.voice).toBe("Fixture remote");
    expect(
      vi.mocked(f.adapter.update).mock.lastCall?.[0].expected_revision,
    ).toBe("2");
    view.rerender(f.section("Audio & speech"));
    expect(
      screen.getByLabelText("Speech session timeout (seconds)"),
    ).toHaveValue(35);
    fireEvent.click(screen.getByText("Save shared settings"));
    await waitFor(() =>
      expect(f.current().speech_session_timeout_secs).toBe(35),
    );
    expect(f.current().audio.system_volume).toBe(0.4);
  });

  it("corroborates same-launch Ready after Waiting and serializes invalidations", async () => {
    const f = host();
    const ready: processApi.ProcessStatus = {
      name: "Rio",
      state: "Running",
      pid: 1,
      uptime_seconds: 1,
      rio_voice: { launch: "capture-life", provider: "grok", state: "ready" },
    };
    const waiting: processApi.ProcessStatus = {
      ...ready,
      rio_voice: {
        launch: "capture-life",
        provider: "grok",
        state: "waiting_for_audio",
      },
    };
    useConnectivityStore.setState({ processStatus: [ready] });
    const read = vi
      .mocked(processApi.getProcessStatus)
      .mockResolvedValue([waiting]);
    render(f.section("AI provider"));
    await screen.findByLabelText("AI provider");
    await act(async () => {
      await f.providerApply.getState().refresh();
    });
    expect(screen.getByText(/Waiting for runtime audio/)).toBeVisible();
    read.mockClear();
    let finish!: (rows: processApi.ProcessStatus[]) => void;
    read.mockImplementationOnce(
      () =>
        new Promise((r) => {
          finish = r;
        }),
    );
    act(() => {
      for (let i = 0; i < 3; i++)
        useConnectivityStore.getState().applyProcessStatusEvent([ready], true);
    });
    expect(screen.queryByText(/Ready for PTT/)).toBeNull();
    expect(read).toHaveBeenCalledTimes(1);
    await act(async () => finish([waiting]));
    expect(read).toHaveBeenCalledTimes(2);
    expect(screen.getByText(/Waiting for runtime audio/)).toBeVisible();
    read.mockResolvedValue([ready]);
    await act(async () =>
      useConnectivityStore.getState().applyProcessStatusEvent([ready], true),
    );
    expect(screen.getByText(/Ready for PTT/)).toBeVisible();
    read.mockRejectedValueOnce(new Error("status unavailable"));
    await act(async () =>
      useConnectivityStore.getState().applyProcessStatusEvent([ready], true),
    );
    expect(screen.queryByText(/Ready for PTT/)).toBeNull();
  });

  it("avoids promising a restart for an effective-default reset", async () => {
    const f = host("openai");
    useConnectivityStore.setState({
      processStatus: [
        {
          name: "Rio",
          state: "Running",
          pid: 1,
          uptime_seconds: 1,
          rio_voice: {
            launch: "fixture-reset",
            provider: "openai",
            state: "ready",
          },
        },
      ],
    });
    render(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("OpenAI auth file path"), {
      target: { value: "" },
    });
    expect(
      screen.queryByRole("button", { name: "Apply and restart Rio" }),
    ).toBeNull();
  });

  it.each([
    "default reset",
    "equivalent spelling",
  ])("keeps live OpenAI readiness on native no-op: %s", async (kind) => {
    const f = host("openai");
    useConnectivityStore.setState({
      processStatus: [
        {
          name: "Rio",
          state: "Running",
          pid: 1,
          uptime_seconds: 1,
          rio_voice: {
            launch: "default-path-noop",
            provider: "openai",
            state: "ready",
          },
        },
      ],
    });
    render(f.section("AI provider"));
    const input = await screen.findByLabelText("OpenAI auth file path");
    expect(input).toHaveValue(f.defaultPath);
    const alias = f.defaultPath.replace("auth.json", ".\\auth.json");
    const value = kind === "default reset" ? "" : alias;
    if (kind === "equivalent spelling")
      f.apply.mockResolvedValueOnce({
        provider: "openai",
        openai_auth_path: f.defaultPath,
      });
    fireEvent.change(input, { target: { value } });
    expect(
      screen.getByText(/restarts only if its effective configuration changes/),
    ).toBeVisible();
    fireEvent.click(
      screen.getByRole("button", { name: "Apply provider settings" }),
    );
    await waitFor(() => expect(input).toHaveValue(f.defaultPath));
    expect(screen.getByText("OpenAI · Ready for PTT")).toBeVisible();
    expect(f.apply).toHaveBeenCalledExactlyOnceWith(
      { provider: "openai", openai_auth_path: value || null },
      false,
    );
    expect(f.adapter.update).not.toHaveBeenCalled();
  });

  it("saves a cleared Runtime number as a number after visiting AI provider", async () => {
    const f = host();
    const view = render(f.section("Audio & speech"));
    const label = "Speech session timeout (seconds)";
    fireEvent.change(await screen.findByLabelText(label), {
      target: { value: "" },
    });
    view.rerender(f.section("AI provider"));
    await screen.findByLabelText("AI provider");
    view.rerender(f.section("Audio & speech"));
    const field = await screen.findByLabelText(label);
    expect((field as HTMLInputElement).value).toBe("");
    fireEvent.change(field, { target: { value: "35" } });
    fireEvent.click(screen.getByText("Save shared settings"));
    await waitFor(() =>
      expect(f.current().speech_session_timeout_secs).toBe(35),
    );
    expect(f.apply).not.toHaveBeenCalled();
  });

  it("previews both drafts, saves selected fields independently and reopens saved settings", async ({
    onTestFinished,
  }) => {
    const f = host();
    const view = render(f.section("Audio & speech"));
    const shared = await screen.findByLabelText(
      "Speech session timeout (seconds)",
    );
    fireEvent.change(shared, { target: { value: "35" } });
    const focusListener = new AbortController();
    onTestFinished(() => focusListener.abort());
    const providerFocused = new Promise<HTMLSelectElement>((resolve) => {
      document.addEventListener(
        "focus",
        (event) => {
          const target = event.target;
          if (
            target instanceof HTMLSelectElement &&
            target === screen.queryByLabelText("AI provider")
          ) {
            focusListener.abort();
            resolve(target);
          }
        },
        { capture: true, signal: focusListener.signal },
      );
    });
    view.rerender(f.section("AI provider"));
    const selector = await providerFocused;
    expect(selector).toHaveFocus();
    fireEvent.change(screen.getByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.change(selector, { target: { value: "openai" } });
    expect(
      screen.getByText(/gpt-realtime-2.1.*marin.*provider-default/),
    ).toBeVisible();
    fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
      target: { value: "C:\\Fixtures\\auth.json" },
    });
    fireEvent.change(selector, { target: { value: "grok" } });
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Ara");
    expect(f.apply).not.toHaveBeenCalled();
    expect(f.adapter.update).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Apply provider settings"));
    await waitFor(() =>
      expect(f.apply).toHaveBeenCalledWith(
        { provider: "grok", openai_auth_path: f.defaultPath },
        true,
      ),
    );
    expect(f.current().speech_session_timeout_secs).toBe(20);
    expect(f.current().xai.voice).toBe("Ara");
    fireEvent.change(selector, { target: { value: "openai" } });
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
      "C:\\Fixtures\\auth.json",
    );
    fireEvent.click(screen.getByText("Apply provider settings"));
    await waitFor(() =>
      expect(screen.getByText("Saved provider · OpenAI")).toBeVisible(),
    );
    view.rerender(f.section("Audio & speech"));
    expect(
      screen.getByLabelText("Speech session timeout (seconds)"),
    ).toHaveValue(35);
    fireEvent.click(screen.getByText("Save shared settings"));
    await waitFor(() =>
      expect(f.current().speech_session_timeout_secs).toBe(35),
    );
    expect(f.current().xai.voice).toBe("Ara");
    view.unmount();
    render(f.section("AI provider"));
    expect(await screen.findByLabelText("AI provider")).toHaveValue("openai");
    fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
      target: { value: "" },
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    await waitFor(() =>
      expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
        f.defaultPath,
      ),
    );
  });

  it.each([
    "available",
    "unreadable Runtime",
    "unreadable Rio",
  ])("keeps credential retry, save and removal independent with %s preferences", async (scenario) => {
    const f = host();
    if (scenario === "unreadable Runtime")
      vi.mocked(f.adapter.read).mockRejectedValue(
        new Error("fixture read failure"),
      );
    if (scenario === "unreadable Rio")
      vi.mocked(processApi.getRioPreferences).mockRejectedValue(
        new Error("fixture read failure"),
      );
    const restart = vi.spyOn(processApi, "restartRio").mockResolvedValue();
    useConnectivityStore.setState({
      processStatus: [
        {
          name: "Rio",
          state: "Running",
          pid: 1,
          uptime_seconds: 1,
          rio_voice: {
            launch: "fixture",
            provider: "grok",
            state: "grok_key_required",
          },
        },
      ],
    });
    let configured = false;
    const credential = {
      key: "xai.api-key",
      revision: "fixture",
      available: true,
    };
    vi.mocked(f.adapter.credentialStatus)
      .mockImplementation(async () => ({ ...credential, configured }))
      .mockRejectedValueOnce(new Error("fixture read failure"));
    const result = {
      resource: { resource: "runtime_environment" },
      status: "committed",
      application: "restart_required",
      revision: "fixture",
      fields: [],
      error: null,
    } as const;
    vi.mocked(f.adapter.replaceCredential).mockImplementation(async () => {
      configured = true;
      return { ...result, fields: [] };
    });
    vi.mocked(f.adapter.removeCredential).mockImplementation(async () => {
      configured = false;
      return { ...result, fields: [] };
    });
    const view = render(f.section("AI provider"));
    expect(await screen.findByText("Read failed")).toBeVisible();
    expect(screen.getByLabelText("New Grok API key")).toBeDisabled();
    fireEvent.click(screen.getByText("Retry credential status"));
    expect(await screen.findByText("Absent")).toBeVisible();
    fireEvent.change(screen.getByLabelText("New Grok API key"), {
      target: { value: "dummy-only" },
    });
    fireEvent.click(screen.getByText("Save Grok API key"));
    expect(await screen.findByText("Stored")).toBeVisible();
    expect(screen.getByLabelText("New Grok API key")).toHaveValue("");
    view.rerender(
      <SettingsNavigation.Provider
        value={{
          section: "AI provider",
          select: vi.fn(),
          providerApply: f.providerApply,
          ProviderControls: RioProviderControls,
        }}
      >
        <DashboardView />
      </SettingsNavigation.Provider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "Restart Rio" }));
    await waitFor(() => expect(restart).toHaveBeenCalledTimes(1));
    view.rerender(f.section("AI provider"));
    await screen.findByText("Stored");
    fireEvent.click(screen.getByText("Remove Grok API key"));
    expect(await screen.findByText("Absent")).toBeVisible();
    expect(f.apply).not.toHaveBeenCalled();
    expect(f.adapter.update).not.toHaveBeenCalled();
  });

  it("retains pending provider drafts across Settings sections without writes", async () => {
    const f = host();
    const view = render(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Eve" },
    });
    fireEvent.change(screen.getByLabelText("AI provider"), {
      target: { value: "openai" },
    });
    fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
      target: { value: "C:/fixtures/auth.json" },
    });
    view.rerender(f.section("Audio & speech"));
    view.rerender(f.section("AI provider"));
    expect(await screen.findByLabelText("AI provider")).toHaveValue("openai");
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
      "C:/fixtures/auth.json",
    );
    fireEvent.change(screen.getByLabelText("AI provider"), {
      target: { value: "grok" },
    });
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Eve");
    expect(f.adapter.update).not.toHaveBeenCalled();
    expect(f.apply).not.toHaveBeenCalled();
  });

  it("finishes an admitted provider Apply after switching Settings sections", async () => {
    const f = host();
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    const update = vi.mocked(f.adapter.update);
    const persist = update.getMockImplementation()!;
    update.mockImplementationOnce(async (request) => {
      await pending;
      return persist(request);
    });
    const view = render(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    expect(update).toHaveBeenCalledTimes(1);
    view.rerender(f.section("Audio & speech"));
    await act(async () => release());
    expect(f.current().xai.voice).toBe("Ara");
    expect(f.apply).toHaveBeenCalledExactlyOnceWith(
      { provider: "grok", openai_auth_path: f.defaultPath },
      true,
    );
  });

  it("keeps the final direct Stopped read when Settings unmounts for Dashboard", async () => {
    const f = host();
    const running: processApi.ProcessStatus = {
      name: "Rio",
      state: "Running",
      pid: 1,
      uptime_seconds: 1,
      rio_voice: { launch: "fixture", provider: "grok", state: "ready" },
    };
    const stopped: processApi.ProcessStatus = {
      name: "Rio",
      state: "Stopped",
      pid: null,
      uptime_seconds: null,
    };
    useConnectivityStore.setState({ processStatus: [running] });
    const view = render(f.section("AI provider"));
    await screen.findByText(/Ready for PTT/);
    let finish!: (rows: processApi.ProcessStatus[]) => void;
    vi.mocked(processApi.getProcessStatus).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    act(() =>
      useConnectivityStore.getState().applyProcessStatusEvent([stopped], true),
    );
    view.rerender(
      <SettingsNavigation.Provider
        value={{
          section: "AI provider",
          select: vi.fn(),
          providerApply: f.providerApply,
          ProviderControls: RioProviderControls,
        }}
      >
        <DashboardView />
      </SettingsNavigation.Provider>,
    );
    await act(async () => finish([stopped]));
    expect(screen.getByText("Rio stopped")).toBeVisible();
    expect(screen.queryByText(/Ready for PTT/)).toBeNull();
  });

  it("recovers the unchanged revision's pending application result after Grok rejection", async () => {
    const f = host();
    const failed: ConfigurationCommit = {
      resource: { resource: "runtime_settings" },
      status: "committed",
      revision: "1",
      application: "apply_failed",
      error: { code: "apply_failed" },
      fields: [],
    };
    let finish!: (rows: ConfigurationCommit[]) => void;
    const detail = vi
      .fn(async () => [failed])
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          }),
      );
    f.adapter.applicationDetail = (_resource, revision) =>
      revision === "1" && _resource.resource === "runtime_settings"
        ? detail()
        : Promise.resolve([]);
    vi.mocked(f.adapter.update).mockResolvedValueOnce({
      ...failed,
      status: "rejected",
    });
    const view = render(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.click(screen.getByText("Apply provider settings"));
    await screen.findByText(/Apply was rejected/);
    view.rerender(f.section("Audio & speech"));
    expect(await screen.findByText("Retry application")).toBeVisible();
    await act(async () => finish([]));
    expect(screen.getByText("Retry application")).toBeVisible();
    expect(f.adapter.update).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["original override", false],
    ["intervening override", false],
    ["confirmed default", false],
    ["original override", true],
    ["intervening override", true],
  ] as const)("rereads a lost OpenAI reset with %s (pending recovery: %s)", async (outcome, pendingRecovery) => {
    const f = host("openai");
    const initial = "D:\\fixture\\original.json";
    const rioDefault = "R:\\rio-account\\.codex\\auth.json";
    const laterOverride = "C:\\desktop-account\\.codex\\auth.json";
    let storedPath = pendingRecovery ? "D:/fixture/previous.json" : initial;
    vi.mocked(processApi.getRioPreferences).mockImplementation(async () => ({
      provider: "openai",
      openai_auth_path: storedPath,
    }));
    f.apply.mockImplementation(async (prefs) => {
      storedPath = prefs.openai_auth_path ?? rioDefault;
      return { ...prefs, openai_auth_path: storedPath };
    });
    const restart = vi.spyOn(processApi, "restartRio").mockResolvedValue();
    const start = vi.spyOn(processApi, "startRio").mockResolvedValue();
    useConnectivityStore.setState({
      processStatus: [
        {
          name: "Rio",
          state: "Running",
          pid: 1,
          uptime_seconds: 1,
          rio_voice: {
            launch: "fixture-reset",
            provider: "openai",
            state: "ready",
          },
        },
      ],
    });
    render(f.section("AI provider"));
    await screen.findByLabelText("OpenAI auth file path");
    const select = screen.getByLabelText("AI provider");
    fireEvent.change(select, { target: { value: "grok" } });
    fireEvent.change(screen.getByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.change(select, { target: { value: "openai" } });
    const editPath = (value: string) =>
      fireEvent.change(screen.getByLabelText("OpenAI auth file path"), {
        target: { value },
      });
    const apply = () =>
      fireEvent.click(
        screen.getByRole("button", { name: "Apply provider settings" }),
      );
    if (pendingRecovery) {
      f.apply.mockImplementationOnce(async (prefs) => {
        storedPath = prefs.openai_auth_path!;
        throw new Error("fixture lost reply after persisting custom path");
      });
      editPath(initial);
      apply();
      expect(
        await screen.findByRole("button", { name: "Restart Rio" }),
      ).toBeEnabled();
      expect(storedPath).toBe(initial);
    }
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(initial);
    if (outcome === "confirmed default") {
      editPath("");
      apply();
      await waitFor(() =>
        expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
          rioDefault,
        ),
      );
      editPath(initial);
      apply();
      await waitFor(() =>
        expect(
          screen.getByRole("button", { name: "Apply provider settings" }),
        ).toBeDisabled(),
      );
      expect(storedPath).toBe(initial);
    }
    f.apply.mockClear();
    f.apply.mockImplementationOnce(async () => {
      if (outcome === "confirmed default") storedPath = rioDefault;
      if (outcome === "intervening override" && !pendingRecovery)
        storedPath = laterOverride;
      vi.mocked(processApi.getRioPreferences).mockRejectedValueOnce(
        new Error("fixture read failed"),
      );
      throw new Error("fixture lost reply");
    });
    editPath("");
    apply();
    const check = await screen.findByRole("button", { name: "Check again" });
    expect(screen.queryByRole("button", { name: "Restart Rio" })).toBeNull();
    expect(screen.queryByText(/Saved provider ·/)).toBeNull();
    fireEvent.click(check);
    if (outcome === "confirmed default") {
      expect(
        await screen.findByRole("button", { name: "Restart Rio" }),
      ).toBeEnabled();
      expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
        rioDefault,
      );
    } else {
      await screen.findByText(
        /reset to the Windows default could not be confirmed/,
      );
      expect(screen.getByRole("alert")).toHaveTextContent(storedPath);
      expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue("");
      expect(screen.queryByRole("button", { name: "Restart Rio" })).toBeNull();
      if (outcome === "intervening override" && pendingRecovery)
        storedPath = laterOverride;
      fireEvent.click(screen.getByRole("button", { name: "Check again" }));
      fireEvent.click(
        await screen.findByRole("button", { name: "Use saved path" }),
      );
      expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
        storedPath,
      );
      const action = screen.queryByRole("button", { name: "Restart Rio" });
      if (pendingRecovery && outcome === "original override")
        expect(action).toBeEnabled();
      else expect(action).toBeNull();
    }
    expect(
      screen.queryByRole("button", { name: "Use latest saved preferences" }),
    ).toBeNull();
    expect(f.apply).toHaveBeenCalledTimes(1);
    expect(f.adapter.update).not.toHaveBeenCalled();
    expect(restart).not.toHaveBeenCalled();
    expect(start).not.toHaveBeenCalled();
    fireEvent.change(select, { target: { value: "grok" } });
    expect(screen.getByLabelText("Grok voice")).toHaveValue("Ara");
  });

  it.each([
    [false, false],
    [true, false],
    [false, true],
    [true, true],
  ] as const)("saves canonical Grok spelling without replacing Rio (outstanding recovery: %s, lost reply: %s)", async (recovering, lostReply) => {
    const f = host();
    const initial = structuredClone(f.current());
    initial.xai.model = "grok-2-realtime";
    await f.adapter.update({
      resource: { resource: "runtime_settings" },
      expected_revision: "1",
      document: { kind: "runtime_settings", value: initial },
    });
    vi.mocked(f.adapter.update).mockClear();
    useConnectivityStore.setState({
      processStatus: [
        {
          name: "Rio",
          state: "Running",
          pid: 1,
          uptime_seconds: 1,
          rio_voice: {
            launch: "fixture-alias",
            provider: "grok",
            state: "ready",
          },
        },
      ],
    });
    let replacements = 0;
    f.apply.mockImplementation(async (prefs, restartIfRunning) => {
      if (restartIfRunning) replacements++;
      return prefs;
    });
    const view = render(f.section("AI provider"));
    if (recovering) {
      const update = vi.mocked(f.adapter.update);
      const persist = update.getMockImplementation()!;
      update.mockImplementationOnce(async (request) => {
        await persist(request);
        throw new Error("fixture lost persisted voice reply");
      });
      fireEvent.change(await screen.findByLabelText("Grok voice"), {
        target: { value: "Ara" },
      });
      fireEvent.click(
        screen.getByRole("button", { name: "Apply and restart Rio" }),
      );
      await screen.findByRole("button", { name: "Restart Rio" });
      expect(f.current().xai.voice).toBe("Ara");
      expect(f.apply).not.toHaveBeenCalled();
    }
    if (lostReply) {
      const update = vi.mocked(f.adapter.update);
      const persist = update.getMockImplementation()!;
      update.mockImplementationOnce(async (request) => {
        await persist(request);
        throw new Error("fixture lost alias save reply");
      });
    }
    fireEvent.change(await screen.findByLabelText("Grok model"), {
      target: { value: "grok-voice-3.0" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "Apply provider settings" }),
    );
    await waitFor(() =>
      expect(screen.getByLabelText("Grok model")).toBeEnabled(),
    );
    await waitFor(() => expect(f.current().xai.model).toBe("grok-voice-3.0"));
    expect(f.apply).toHaveBeenCalledTimes(lostReply ? 0 : 1);
    expect(f.current().xai.model).toBe("grok-voice-3.0");
    expect(f.adapter.update).toHaveBeenCalledTimes(recovering ? 2 : 1);
    expect(replacements).toBe(0);
    if (recovering) {
      expect(screen.getByRole("button", { name: "Restart Rio" })).toBeEnabled();
      view.unmount();
      render(f.section("AI provider"));
      const restart = vi.spyOn(processApi, "restartRio").mockResolvedValue();
      fireEvent.click(
        await screen.findByRole("button", { name: "Restart Rio" }),
      );
      await waitFor(() =>
        expect(
          screen.queryByRole("button", { name: "Restart Rio" }),
        ).toBeNull(),
      );
      expect(restart).toHaveBeenCalledTimes(1);
      expect(f.apply).toHaveBeenCalledTimes(lostReply ? 0 : 1);
      return;
    }
    expect(screen.queryByRole("button", { name: "Restart Rio" })).toBeNull();
    fireEvent.change(screen.getByLabelText("Grok voice"), {
      target: { value: "Ara" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "Apply and restart Rio" }),
    );
    await waitFor(() => expect(replacements).toBe(1));
  });

  it.each([
    false,
    true,
  ])("rechecks provider-only Grok recovery after a voice change: %s", async (changed) => {
    const f = host("openai");
    useConnectivityStore.setState({
      processStatus: [
        { name: "Rio", state: "Stopped", pid: null, uptime_seconds: null },
      ],
    });
    const persist = f.apply.getMockImplementation()!;
    f.apply.mockImplementationOnce(async (prefs, hint) => {
      await persist(prefs, hint);
      throw new Error("fixture lost provider reply");
    });
    const start = vi.spyOn(processApi, "startRio");
    const restart = vi.spyOn(processApi, "restartRio");
    const view = render(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("AI provider"), {
      target: { value: "grok" },
    });
    fireEvent.click(
      screen.getByRole("button", { name: "Apply provider settings" }),
    );
    await screen.findByRole("button", { name: "Start Rio" });
    view.unmount();
    if (changed) {
      const value = structuredClone(f.current());
      value.xai.voice = "Ara";
      await f.adapter.update({
        resource: { resource: "runtime_settings" },
        expected_revision: "1",
        document: { kind: "runtime_settings", value },
      });
    }
    render(f.section("AI provider"));
    await screen.findByText("Saved provider · Grok (xAI)");
    if (changed)
      expect(screen.queryByRole("button", { name: "Start Rio" })).toBeNull();
    else
      expect(screen.getByRole("button", { name: "Start Rio" })).toBeEnabled();
    expect(f.apply).toHaveBeenCalledTimes(1);
    expect(f.adapter.update).toHaveBeenCalledTimes(changed ? 1 : 0);
    expect(start).not.toHaveBeenCalled();
    expect(restart).not.toHaveBeenCalled();
  });

  it.each([
    "provider",
    "reverted path",
    "divergent path",
  ] as const)("rereads independent edits after a %s draft", async (scenario) => {
    const f = host("openai");
    const view = render(f.section("AI provider"));
    const provider = await screen.findByLabelText("AI provider");
    if (scenario === "provider") {
      fireEvent.change(provider, { target: { value: "grok" } });
      fireEvent.change(provider, { target: { value: "openai" } });
    } else {
      const path = screen.getByLabelText("OpenAI auth file path");
      fireEvent.change(path, { target: { value: "D:/fixture/draft.json" } });
      if (scenario === "reverted path")
        fireEvent.change(path, { target: { value: f.defaultPath } });
    }
    view.unmount();
    vi.mocked(processApi.getRioPreferences).mockResolvedValue({
      provider: scenario === "provider" ? "grok" : "openai",
      openai_auth_path: "D:/fixture/independent.json",
    });
    render(f.section("AI provider"));
    const select = await screen.findByLabelText("AI provider");
    if (scenario === "divergent path") {
      expect(
        screen.getByRole("button", { name: "Use latest saved preferences" }),
      ).toBeEnabled();
      expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
        "D:/fixture/draft.json",
      );
    } else {
      expect(
        screen.queryByRole("button", {
          name: "Use latest saved preferences",
        }),
      ).toBeNull();
      if (scenario === "provider") expect(select).toHaveValue("grok");
      else
        expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
          "D:/fixture/independent.json",
        );
    }
    expect(f.apply).not.toHaveBeenCalled();
  });

  it.each([
    "Running",
    "Stopped",
    "exited",
  ] as const)("rereads an interrupted save and offers explicit recovery for %s Rio", async (state) => {
    const f = host();
    const launchSaved = async () => {
      const saved = await processApi.getRioPreferences();
      if (!saved) throw new Error("fixture preferences unavailable");
      const { provider } = saved;
      useConnectivityStore.getState().applyProcessStatusEvent(
        [
          {
            name: "Rio",
            state: "Running",
            pid: 2,
            uptime_seconds: 0,
            rio_voice: { launch: "fixture-next", provider, state: "ready" },
          },
        ],
        true,
      );
    };
    const start = vi
      .spyOn(processApi, "startRio")
      .mockImplementation(launchSaved);
    const restart = vi
      .spyOn(processApi, "restartRio")
      .mockImplementation(launchSaved);
    useConnectivityStore.setState({
      processStatus: [
        {
          name: "Rio",
          state: state === "exited" ? "Running" : state,
          pid: null,
          uptime_seconds: null,
          ...(state !== "Stopped" && {
            rio_voice: {
              launch: "fixture",
              provider: "grok",
              state: state === "exited" ? "process_exited" : "ready",
            },
          }),
        },
      ],
    });
    const persist = f.apply.getMockImplementation()!;
    f.apply.mockImplementationOnce(async (prefs, hint) => {
      await persist(prefs, hint);
      if (state === "Stopped")
        vi.mocked(processApi.getRioPreferences).mockRejectedValueOnce(
          new Error("fixture read failed"),
        );
      throw new Error("fixture reply lost");
    });
    const view = render(f.section("AI provider"));
    fireEvent.change(await screen.findByLabelText("AI provider"), {
      target: { value: "openai" },
    });
    fireEvent.click(
      screen.getByRole("button", {
        name:
          state === "Running"
            ? "Apply and restart Rio"
            : "Apply provider settings",
      }),
    );
    if (state === "Stopped") {
      const retry = await screen.findByRole("button", {
        name: "Check again",
      });
      expect(screen.queryByText(/Saved provider ·/)).toBeNull();
      expect(screen.queryByRole("button", { name: "Start Rio" })).toBeNull();
      fireEvent.click(retry);
    }
    await screen.findByText("Saved provider · OpenAI");
    if (state === "Running")
      expect(screen.getByText("Grok (xAI) · Ready for PTT")).toBeVisible();
    expect(start).not.toHaveBeenCalled();
    expect(restart).not.toHaveBeenCalled();
    fireEvent.click(
      await screen.findByRole("button", {
        name: state === "Stopped" ? "Start Rio" : "Restart Rio",
      }),
    );
    await waitFor(() =>
      expect(state === "Stopped" ? start : restart).toHaveBeenCalledTimes(1),
    );
    await screen.findByText("OpenAI · Ready for PTT");
    view.unmount();
    render(f.section("AI provider"));
    expect(await screen.findByLabelText("AI provider")).toHaveValue("openai");
    expect(screen.getByLabelText("OpenAI auth file path")).toHaveValue(
      f.defaultPath,
    );
    expect(state === "Stopped" ? restart : start).not.toHaveBeenCalled();
    expect(f.apply).toHaveBeenCalledTimes(1);
    expect(f.adapter.update).not.toHaveBeenCalled();
  });
});
