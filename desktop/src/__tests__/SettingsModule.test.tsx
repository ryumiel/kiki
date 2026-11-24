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
  FrontendSettingsHost,
  IntegrationSettingsHost,
  ResourceEditor,
} from "../components/settings/SettingsModule";
import {
  createProviderApplyStore,
  SettingsNavigation,
  type SettingsSection,
} from "../components/settings/SettingsNavigation";
import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import type { ConfigurationSnapshot } from "../contracts/ConfigurationSnapshot";
import type { LeaseStatusSnapshot } from "../contracts/LeaseStatusSnapshot";
import type { Settings } from "../contracts/Settings";
import type { SettingsChoices } from "../contracts/SettingsChoices";
import type { SettingsLease } from "../contracts/SettingsLease";
import { normalizeCommandError } from "../core/invoke";
import * as processApi from "../core/processApi";
import type {
  SettingsHostAdapter,
  SettingsOperations,
} from "../core/settingsHost";
import { useConnectivityStore } from "../stores/connectivityStore";

const zone = {
  enabled: true,
  anchor: "bottom-center",
  max_stack: 1,
  dismiss_ms: 5000,
  width_m: 1,
  depth_m: 0.2,
  slice_count: 8,
};
const defaults: Settings = {
  version: 3,
  settings_folder: null,
  audio: {
    input_device: null,
    output_device: null,
    input_volume: 1,
    output_volume: 1,
    rio_volume: 1,
    sfx_volume: 1,
    system_volume: 1,
  },
  ptt: { enabled: true, bindings: {} },
  dcs: { install_path: null, saved_games_path: null, auto_detect: true },
  services: { auto_start: true, start_on_boot: false },
  xai: { voice: null, model: null, reasoning_effort: "high" },
  vr: {
    safe_zone_deg: 5,
    cylinder_radius_m: 1.5,
    cylinder_vertical_offset_m: 0,
    theme_preset: "dark",
    style_overrides: {
      subtitle_font_size: null,
      comms_font_size: null,
      checklist_font_size: null,
      padding_px: null,
      bg_color: null,
      text_color: null,
      border_color: null,
      opacity: null,
    },
    subtitle: zone,
    comms_card: zone,
    checklist: zone,
    dnd_phases: ["Approach"],
    earcons: { enabled: true, volume: 1 },
    accessibility: { shape_coding: false, font_size_preset: "readable" },
  },
  speech_session_timeout_secs: 20,
  speech_recognition_confidence_threshold: 0.3,
};
function fixture() {
  let settings = structuredClone(defaults),
    revision = 1;
  const adapter: SettingsOperations = {
    read: vi.fn(async (resource) => {
      if (resource.resource === "runtime_settings")
        return {
          resource,
          revision: String(revision),
          defaults: false,
          document: {
            kind: "runtime_settings",
            value: structuredClone(settings),
          },
        } satisfies ConfigurationSnapshot;
      if (resource.resource === "runtime_environment")
        throw new Error("environment unavailable");
      return {
        resource,
        revision: "aircraft",
        defaults: true,
        document: { kind: "aircraft_bindings", value: {} },
      } satisfies ConfigurationSnapshot;
    }),
    update: vi.fn(async (update) => {
      if (update.expected_revision !== String(revision))
        return {
          resource: update.resource,
          status: "rejected",
          revision: String(revision),
          application: "not_applicable",
          error: { code: "stale_revision" },
          fields: [],
        } satisfies ConfigurationCommit;
      if (update.document.kind !== "runtime_settings")
        throw new Error("unsupported fixture resource");
      if (update.document.value.audio.rio_volume > 1)
        return {
          resource: update.resource,
          status: "rejected",
          revision: String(revision),
          application: "not_applicable",
          error: { code: "invalid_request" },
          fields: [],
        } satisfies ConfigurationCommit;
      const changedXai =
        JSON.stringify(settings.xai) !==
        JSON.stringify(update.document.value.xai);
      settings = structuredClone(update.document.value);
      ++revision;
      return {
        resource: update.resource,
        status: "committed",
        revision: String(revision),
        application: "restart_required",
        error: null,
        fields: [
          {
            applied_revision: null,
            key: changedXai ? "xai.voice" : "dcs.auto_detect",
            application: "restart_required",
          },
        ],
      } satisfies ConfigurationCommit;
    }),
    applicationState: vi.fn(async () => []),
    credentialStatus: vi.fn(async () => {
      throw new Error("credentials unavailable");
    }),
    replaceCredential: vi.fn(),
    removeCredential: vi.fn(),
  };
  return {
    adapter,
    nonUi: () => {
      settings.audio.system_volume = 0.4;
      ++revision;
    },
    current: () => settings,
  };
}

it("saves the discovered authoritative name rather than the opaque ID or label", async () => {
  const f = fixture();
  f.adapter.audioChoices = vi.fn<
    NonNullable<SettingsOperations["audioChoices"]>
  >(async (category) => ({
    category,
    generation: "generation-1",
    supported_kinds: [],
    admission_health: "available",
    entries: [
      {
        id: "opaque-7",
        label: "Headset label",
        is_default: true,
        availability: "busy",
        saved_selection: { status: "name", name: "Native endpoint" },
      },
    ],
  }));
  render(<FrontendSettingsHost adapter={f.adapter} />);
  const input = await screen.findByLabelText("Integration input device");
  await waitFor(() =>
    expect(
      within(input).getByRole("option", { name: /Headset label/ }),
    ).toBeVisible(),
  );
  fireEvent.change(input, { target: { value: "choice:opaque-7" } });
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await waitFor(() =>
    expect(f.current().audio.input_device).toBe("Native endpoint"),
  );
});

it("retains an unavailable saved name and disables ambiguous or unmapped choices", async () => {
  const f = fixture();
  f.current().audio.input_device = "Previously saved";
  f.adapter.audioChoices = vi.fn<
    NonNullable<SettingsOperations["audioChoices"]>
  >(async (category) => ({
    category,
    generation: "generation-1",
    supported_kinds: [],
    admission_health: "available",
    entries: [
      {
        id: "a",
        label: "Duplicate",
        is_default: false,
        availability: "available",
        saved_selection: { status: "ambiguous" },
      },
      {
        id: "b",
        label: "No mapping",
        is_default: false,
        availability: "available",
      },
    ],
  }));
  render(<FrontendSettingsHost adapter={f.adapter} />);
  const input = await screen.findByLabelText("Integration input device");
  expect(input).toHaveValue("retained");
  expect(
    await within(input).findByRole("option", { name: /Duplicate/ }),
  ).toBeDisabled();
  expect(
    within(input).getByRole("option", { name: /No mapping/ }),
  ).toBeDisabled();
  fireEvent.click(screen.getByLabelText("dcs.auto_detect"));
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await waitFor(() => expect(f.adapter.update).toHaveBeenCalled());
  expect(f.current().audio.input_device).toBe("Previously saved");
});

it("distinguishes duplicate labels using their separate mapped names", async () => {
  const f = fixture();
  f.adapter.audioChoices = vi.fn<
    NonNullable<SettingsOperations["audioChoices"]>
  >(async (category) => ({
    category,
    generation: "one",
    supported_kinds: [],
    admission_health: "available",
    entries: ["A", "B"].map((name) => ({
      id: `id-${name}`,
      label: "Same label",
      is_default: false,
      availability: "available",
      saved_selection: { status: "name", name },
    })),
  }));
  render(<FrontendSettingsHost adapter={f.adapter} />);
  const input = await screen.findByLabelText("Integration input device");
  expect(
    await within(input).findByRole("option", { name: "Same label (1 of 2)" }),
  ).toBeVisible();
  expect(
    within(input).getByRole("option", { name: "Same label (2 of 2)" }),
  ).toBeVisible();
  fireEvent.change(input, { target: { value: "choice:id-A" } });
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await waitFor(() => expect(f.current().audio.input_device).toBe("A"));
  fireEvent.change(input, { target: { value: "choice:id-B" } });
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await waitFor(() => expect(f.current().audio.input_device).toBe("B"));
  const updates = vi
    .mocked(f.adapter.update)
    .mock.calls.map(([update]) => update);
  expect(updates.map((update) => update.expected_revision)).toEqual(["1", "2"]);
  expect(
    updates.map(
      (update) =>
        update.document.kind === "runtime_settings" &&
        update.document.value.audio.input_device,
    ),
  ).toEqual(["A", "B"]);
});

function retainedSelectionCallback(input: HTMLElement) {
  const property = Object.keys(input).find((key) =>
    key.startsWith("__reactProps$"),
  );
  if (!property) throw new Error("React selection callback unavailable");
  return (
    input as unknown as Record<
      string,
      { onChange: (event: { target: { value: string } }) => void }
    >
  )[property].onChange;
}

it.each([
  "refresh",
  "adapter replacement",
])("rejects an obsolete option callback after %s", async (transition) => {
  const first = fixture();
  const next = fixture();
  const choices: NonNullable<SettingsOperations["audioChoices"]> = async (
    category,
  ) => ({
    category,
    generation: "first",
    supported_kinds: [],
    admission_health: "available",
    entries: [
      {
        id: "opaque-old",
        label: "Old label",
        is_default: false,
        availability: "available",
        saved_selection: { status: "name", name: "Old native name" },
      },
    ],
  });
  first.adapter.audioChoices = vi.fn(choices);
  next.adapter.audioChoices = vi.fn<
    NonNullable<SettingsOperations["audioChoices"]>
  >(async (category) => ({
    category,
    generation: "next",
    supported_kinds: [],
    admission_health: "available",
    entries: [],
  }));
  const resource = { resource: "runtime_settings" } as const;
  const view = render(
    <ResourceEditor
      adapter={first.adapter}
      title="Runtime settings"
      resource={resource}
    />,
  );
  const input = await screen.findByLabelText("Integration input device");
  await within(input).findByRole("option", { name: "Old label" });
  const obsolete = retainedSelectionCallback(input);
  if (transition === "refresh") {
    first.adapter.audioChoices = vi.fn(next.adapter.audioChoices);
    fireEvent.click(screen.getByText("Refresh saved devices"));
    await waitFor(() =>
      expect(
        within(input).queryByRole("option", { name: "Old label" }),
      ).toBeNull(),
    );
  } else {
    view.rerender(
      <ResourceEditor
        adapter={next.adapter}
        title="Runtime settings"
        resource={resource}
      />,
    );
    await waitFor(() =>
      expect(screen.getByLabelText("Integration input device")).toHaveValue(
        "default",
      ),
    );
  }
  act(() => obsolete({ target: { value: "choice:opaque-old" } }));
  fireEvent.click(screen.getByText("Save Runtime settings"));
  const active = transition === "refresh" ? first : next;
  await waitFor(() => expect(active.adapter.update).toHaveBeenCalledTimes(1));
  expect(active.current().audio.input_device).toBeNull();
  if (transition !== "refresh")
    expect(first.adapter.update).not.toHaveBeenCalled();
});

it("ignores an older device inventory after refresh without changing the draft", async () => {
  const f = fixture();
  let resolveOld!: (value: SettingsChoices) => void;
  const old = new Promise<SettingsChoices>((resolve) => {
    resolveOld = resolve;
  });
  let inputs = 0;
  const choice = (
    category: "audio_input" | "audio_output",
    id: string,
  ): SettingsChoices => ({
    category,
    generation: id,
    supported_kinds: [],
    admission_health: "available",
    entries: [
      {
        id,
        label: id,
        is_default: false,
        availability: "available",
        saved_selection: { status: "name", name: `name-${id}` },
      },
    ],
  });
  f.adapter.audioChoices = vi.fn((category) =>
    category === "audio_input" && inputs++ === 0
      ? old
      : Promise.resolve(
          choice(category, category === "audio_input" ? "new" : "output"),
        ),
  );
  render(
    <ResourceEditor
      adapter={f.adapter}
      title="Runtime settings"
      resource={{ resource: "runtime_settings" }}
    />,
  );
  const input = await screen.findByLabelText("Integration input device");
  fireEvent.click(screen.getByText("Refresh saved devices"));
  await within(input).findByRole("option", { name: "new" });
  await act(async () => resolveOld(choice("audio_input", "old")));
  expect(within(input).queryByRole("option", { name: "old" })).toBeNull();
  expect(input).toHaveValue("default");
  expect(f.adapter.update).not.toHaveBeenCalled();
});

it("blocks saving a manually assigned incomplete aircraft slot", async () => {
  const f = fixture();
  render(<FrontendSettingsHost adapter={f.adapter} />);
  const aircraft = screen.getByRole("region", {
    name: "Aircraft PTT bindings",
  });
  const assign = await within(aircraft).findByLabelText(
    "Aircraft TX1 assigned",
  );
  fireEvent.click(assign);
  expect(
    within(aircraft).getByText("Save Aircraft PTT bindings"),
  ).toBeDisabled();
  expect(f.adapter.update).not.toHaveBeenCalled();
});

it("preserves an explicitly empty backend identity", async () => {
  const f = fixture();
  f.current().ptt.bindings.TX1 = {
    device_uuid: "identity",
    device_name: "Stick",
    button_code: 0,
    display_name: "",
  };
  render(<FrontendSettingsHost adapter={f.adapter} />);
  fireEvent.change(
    await screen.findByLabelText("Global TX1 backend identity"),
    { target: { value: "" } },
  );
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await waitFor(() => expect(f.adapter.update).toHaveBeenCalled());
  expect(f.current().ptt.bindings.TX1?.device_uuid).toBe("");
});

it("retains incomplete button text and blocks the previous typed binding", async () => {
  const f = fixture();
  f.current().ptt.bindings.TX1 = {
    device_uuid: null,
    device_name: "Stick",
    button_code: 7,
    display_name: "",
  };
  render(<FrontendSettingsHost adapter={f.adapter} />);
  const button = await screen.findByLabelText("Global TX1 button code");
  fireEvent.change(button, { target: { value: "1e" } });
  expect(button).toHaveValue("1e");
  expect(button).toHaveAttribute("aria-invalid", "true");
  expect(screen.getByText("Save Runtime settings")).toBeDisabled();
  expect(f.adapter.update).not.toHaveBeenCalled();
});

it("places temporary microphone and sample actions alongside runtime audio", async () => {
  const f = bindingFixture();
  render(<FrontendSettingsHost adapter={f.adapter} />);
  const runtime = screen.getByRole("region", { name: "Runtime settings" });
  expect(
    await within(runtime).findByRole("button", {
      name: "Start microphone test",
    }),
  ).toBeVisible();
  expect(
    within(runtime).getByRole("button", { name: "Play sample" }),
  ).toBeVisible();
  expect(document.getElementById("settings-microphone-test")).toContainElement(
    within(runtime).getByRole("button", { name: "Start microphone test" }),
  );
});

it("keeps the microphone destination available when configuration read fails", async () => {
  const f = bindingFixture();
  f.adapter.read = vi.fn().mockRejectedValue(new Error("read unavailable"));
  render(<FrontendSettingsHost adapter={f.adapter} />);
  expect(await screen.findAllByText("read unavailable")).toHaveLength(3);
  expect(document.getElementById("settings-microphone-test")).toContainElement(
    screen.getByRole("button", { name: "Start microphone test" }),
  );
});

it("reports controller failure separately from cleanup", async () => {
  const f = bindingFixture();
  f.status.mockImplementation(async () => {
    const captured = f.captured();
    return {
      ...captured,
      leases: captured.leases.map((lease) => ({
        ...lease,
        state: "retired",
        outcome: "failed",
        reason: "native_failed",
        cleanup: "unconfirmed",
        result: null,
      })),
    };
  });
  render(<FrontendSettingsHost adapter={f.adapter} />);
  await chooseBinding();
  expect(
    await screen.findByText("The controller listener failed."),
  ).toBeVisible();
  expect(
    screen.getByText("Controller listener cleanup is unconfirmed."),
  ).toBeVisible();
});

it("retires a captured candidate when the aircraft draft changes", async () => {
  const f = bindingFixture();
  f.status.mockImplementation(async () => f.captured());
  render(<FrontendSettingsHost adapter={f.adapter} />);
  await chooseBinding();
  expect(
    await screen.findByRole("button", { name: "Accept binding" }),
  ).toBeEnabled();
  fireEvent.click(screen.getByLabelText("Aircraft TX1 assigned"));
  expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
  expect(f.adapter.update).not.toHaveBeenCalled();
});

it("retires a captured candidate on invalid raw aircraft input", async () => {
  const f = bindingFixture();
  const read = f.adapter.read;
  f.adapter.read = vi.fn<SettingsOperations["read"]>(async (resource) => {
    const snapshot = await read(resource);
    return snapshot.document.kind === "aircraft_bindings"
      ? {
          ...snapshot,
          document: {
            kind: "aircraft_bindings",
            value: {
              TX1: {
                device_name: "Stick",
                device_uuid: null,
                button_code: 7,
                display_name: "",
              },
            },
          },
        }
      : snapshot;
  });
  f.status.mockImplementation(async () => f.captured());
  render(<FrontendSettingsHost adapter={f.adapter} />);
  await chooseBinding();
  expect(
    await screen.findByRole("button", { name: "Accept binding" }),
  ).toBeEnabled();
  fireEvent.change(screen.getByLabelText("Aircraft TX1 button code"), {
    target: { value: "1e" },
  });
  expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
  expect(screen.getByText("Save Aircraft PTT bindings")).toBeDisabled();
});

it("retries a failed aircraft application with an unchanged revisioned document", async () => {
  const f = fixture();
  f.adapter.applicationState = vi.fn<SettingsOperations["applicationState"]>(
    async () => [
      {
        resource: { resource: "aircraft_bindings", resource_key: "F-14" },
        status: "committed",
        revision: "aircraft",
        application: "apply_failed",
        error: null,
        fields: [
          { key: "TX1", application: "apply_failed", applied_revision: null },
        ],
      },
    ],
  );
  f.adapter.update = vi.fn<SettingsOperations["update"]>(async (update) => ({
    resource: update.resource,
    status: "committed",
    revision: "aircraft-2",
    application: "applied",
    error: null,
    fields: [],
  }));
  render(<FrontendSettingsHost adapter={f.adapter} />);
  const aircraft = screen.getByRole("region", {
    name: "Aircraft PTT bindings",
  });
  fireEvent.click(
    await within(aircraft).findByRole("button", { name: "Retry application" }),
  );
  expect(f.adapter.update).toHaveBeenCalledWith({
    resource: { resource: "aircraft_bindings", resource_key: "F-14" },
    expected_revision: "aircraft",
    document: { kind: "aircraft_bindings", value: {} },
  });
});
function previewFixture() {
  const f = fixture();
  let accept: (value: SettingsLease) => void = () => {};
  let status: LeaseStatusSnapshot = { revision: 0, leases: [] };
  const adapter: SettingsHostAdapter = {
    ...f.adapter,
    sessionId: "settings-session",
    openSession: vi.fn(),
    retireSettingsView: vi.fn(),
    closeSession: vi.fn(),
    settingsChoices: vi.fn(
      async (): Promise<SettingsChoices> => ({
        category: "capabilities",
        generation: "capabilities",
        supported_kinds: ["vr_preview", "vr_headset_demo"],
        admission_health: "available",
        entries: [],
      }),
    ),
    acquireTemporary: vi.fn(
      () =>
        new Promise<SettingsLease>((resolve) => {
          accept = resolve;
        }),
    ),
    readTemporary: vi.fn(async () => status),
    renewTemporary: vi.fn(),
    releaseTemporary: vi.fn(async () => {}),
  };
  return {
    ...f,
    adapter,
    acknowledge: (lease: SettingsLease) => accept(lease),
    updateStatus: (next: LeaseStatusSnapshot) => {
      status = next;
    },
  };
}

afterEach(cleanup);
describe("shared settings hosts", () => {
  it.each([
    FrontendSettingsHost,
    IntegrationSettingsHost,
  ])("lists Integration audio through the scoped adapter in %s", async (Host) => {
    const { adapter } = fixture();
    let disconnected = false;
    adapter.audioChoices = vi.fn<
      NonNullable<SettingsOperations["audioChoices"]>
    >(async (category) => {
      if (disconnected) throw new Error("unavailable");
      return {
        category,
        generation: "snapshot",
        admission_health: "available",
        supported_kinds: [],
        entries:
          category === "audio_input"
            ? [
                {
                  id: "input-0",
                  label: "Mic",
                  is_default: true,
                  availability: "available",
                },
                {
                  id: "input-1",
                  label: "Mic",
                  is_default: false,
                  availability: "busy",
                },
              ]
            : [],
      };
    });
    render(<Host adapter={adapter} />);

    expect(await screen.findByText("Mic (1) · Default")).toBeTruthy();
    expect(await screen.findByText("Mic (2) · In use")).toBeTruthy();
    expect(await screen.findByText("No devices found.")).toBeTruthy();
    expect(adapter.audioChoices).toHaveBeenCalledWith("audio_input");
    expect(adapter.audioChoices).toHaveBeenCalledWith("audio_output");
    expect(adapter.update).not.toHaveBeenCalled();

    disconnected = true;
    fireEvent.click(
      screen.getByRole("button", { name: "Refresh audio devices" }),
    );
    expect(await screen.findAllByText("Device list unavailable.")).toHaveLength(
      2,
    );
    expect(screen.queryByText("Mic (1) · Default")).toBeNull();
    expect(screen.queryByText("No devices found.")).toBeNull();
  });

  it.each([
    FrontendSettingsHost,
    IntegrationSettingsHost,
  ])("previews an unsaved immutable draft and waits for renderer feedback in %s", async (Host) => {
    const f = previewFixture();
    render(<Host adapter={f.adapter} />);
    const preview = await screen.findByRole("button", {
      name: "Open desktop preview",
    });
    await waitFor(() =>
      expect((preview as HTMLButtonElement).disabled).toBe(false),
    );
    const radius = screen.getByLabelText("vr.cylinder_radius_m");
    fireEvent.change(radius, { target: { value: "2.3" } });
    fireEvent.click(preview);

    const [session, action, requestId] = vi.mocked(f.adapter.acquireTemporary)
      .mock.calls[0];
    expect(session).toBe(f.adapter.sessionId);
    if (action.kind !== "vr_preview") throw new Error("Unexpected lease kind");
    expect(action.parameters.settings.cylinder_radius_m).toBe(2.3);
    fireEvent.change(radius, { target: { value: "2.5" } });
    expect(action.parameters.settings.cylinder_radius_m).toBe(2.3);
    expect(f.current().vr.cylinder_radius_m).toBe(1.5);
    expect(f.adapter.update).not.toHaveBeenCalled();

    await act(async () => {
      f.acknowledge({
        lease_id: "preview-lease",
        acquire_request_id: requestId,
        admission: "accepted",
        kind: "vr_preview",
        remaining_ms: 30000,
        maximum_remaining_ms: 300000,
      });
    });
    expect(screen.queryByText("Preview is open on Integration.")).toBeNull();
    f.updateStatus({
      revision: 1,
      leases: [
        {
          lease_id: "preview-lease",
          acquire_request_id: requestId,
          kind: "vr_preview",
          state: "running",
          outcome: "pending",
          reason: null,
          cleanup: "not_started",
          remaining_ms: 29900,
          maximum_remaining_ms: 299900,
          result: { draft_id: action.parameters.draft_id, rendered: true },
        },
      ],
    });
    await screen.findByText("Preview is open on Integration.");
    fireEvent.click(screen.getByRole("button", { name: "Cancel preview" }));
    await waitFor(() =>
      expect(f.adapter.releaseTemporary).toHaveBeenCalledWith(
        session,
        "preview-lease",
      ),
    );
  });
  it.each([
    FrontendSettingsHost,
    IntegrationSettingsHost,
  ])("publishes an immutable headset demo draft only on explicit request in %s", async (Host) => {
    const f = previewFixture();
    render(<Host adapter={f.adapter} />);
    const preview = await screen.findByRole("button", {
      name: "Show demo in headset",
    });
    await waitFor(() =>
      expect((preview as HTMLButtonElement).disabled).toBe(false),
    );
    const radius = screen.getByLabelText("vr.cylinder_radius_m");
    fireEvent.change(radius, { target: { value: "2.3" } });
    fireEvent.click(preview);

    const [session, action, requestId] = vi.mocked(f.adapter.acquireTemporary)
      .mock.calls[0];
    expect(session).toBe(f.adapter.sessionId);
    if (action.kind !== "vr_headset_demo")
      throw new Error("Unexpected lease kind");
    expect(action.parameters.settings.cylinder_radius_m).toBe(2.3);
    fireEvent.change(radius, { target: { value: "2.5" } });
    expect(action.parameters.settings.cylinder_radius_m).toBe(2.3);
    expect(f.current().vr.cylinder_radius_m).toBe(1.5);
    expect(f.adapter.update).not.toHaveBeenCalled();

    await act(async () => {
      f.acknowledge({
        lease_id: "preview-lease",
        acquire_request_id: requestId,
        admission: "accepted",
        kind: "vr_headset_demo",
        remaining_ms: 30000,
        maximum_remaining_ms: 300000,
      });
    });
    expect(
      screen.queryByText(
        "Demo published to the headset overlay. Check its appearance in the headset or VR View.",
      ),
    ).toBeNull();
    f.updateStatus({
      revision: 1,
      leases: [
        {
          lease_id: "preview-lease",
          acquire_request_id: requestId,
          kind: "vr_headset_demo",
          state: "running",
          outcome: "pending",
          reason: null,
          cleanup: "not_started",
          remaining_ms: 29900,
          maximum_remaining_ms: 299900,
          result: { draft_id: action.parameters.draft_id, published: true },
        },
      ],
    });
    await screen.findByText(
      "Demo published to the headset overlay. Check its appearance in the headset or VR View.",
    );
    vi.mocked(f.adapter.readTemporary).mockRejectedValueOnce(
      new Error("status response lost"),
    );
    await screen.findByText("Preview status unavailable. Checking again.");
    expect(
      screen.queryByText(
        "Demo published to the headset overlay. Check its appearance in the headset or VR View.",
      ),
    ).toBeNull();
    await screen.findByText(
      "Demo published to the headset overlay. Check its appearance in the headset or VR View.",
    );
    let rejectCancel: (error: Error) => void = () => {};
    vi.mocked(f.adapter.releaseTemporary).mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectCancel = reject;
        }),
    );
    fireEvent.click(
      screen.getByRole("button", { name: "Cancel headset demo" }),
    );
    expect(screen.getByText("Closing preview…")).toBeInTheDocument();
    expect(
      screen.queryByText(
        "Demo published to the headset overlay. Check its appearance in the headset or VR View.",
      ),
    ).toBeNull();
    await waitFor(() =>
      expect(f.adapter.releaseTemporary).toHaveBeenCalledWith(
        session,
        "preview-lease",
      ),
    );
    await act(async () => rejectCancel(new Error("cancel response lost")));
    await screen.findByText(
      "Cancel response unavailable. Checking preview status.",
    );
    expect(
      screen.queryByText(
        "Demo published to the headset overlay. Check its appearance in the headset or VR View.",
      ),
    ).toBeNull();
  });

  it("permits a corrected draft after a definitive acquire rejection", async () => {
    const f = previewFixture();
    vi.mocked(f.adapter.acquireTemporary).mockRejectedValueOnce({
      code: "unavailable",
    });
    render(<FrontendSettingsHost adapter={f.adapter} />);
    const preview = await screen.findByRole("button", {
      name: "Open desktop preview",
    });
    await waitFor(() =>
      expect((preview as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(preview);
    await screen.findByText("Preview request rejected (unavailable).");
    expect((preview as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(preview);
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(2);
  });

  it("keeps a replacement rejection visible while the old preview is polled", async () => {
    const f = previewFixture();
    const acquire = vi.mocked(f.adapter.acquireTemporary);
    acquire
      .mockImplementationOnce(async (_session, _action, requestId) => ({
        lease_id: "preview-lease",
        acquire_request_id: requestId,
        admission: "accepted",
        kind: "vr_preview",
        remaining_ms: 30000,
        maximum_remaining_ms: 300000,
      }))
      .mockRejectedValueOnce({ code: "invalid_request" });
    render(<IntegrationSettingsHost adapter={f.adapter} />);
    const preview = await screen.findByRole("button", {
      name: "Open desktop preview",
    });
    await waitFor(() =>
      expect((preview as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(preview);
    const [, action, requestId] = acquire.mock.calls[0];
    if (action.kind !== "vr_preview") throw new Error("Unexpected lease kind");
    f.updateStatus({
      revision: 1,
      leases: [
        {
          lease_id: "preview-lease",
          acquire_request_id: requestId,
          kind: "vr_preview",
          state: "running",
          outcome: "pending",
          reason: null,
          cleanup: "not_started",
          remaining_ms: 29900,
          maximum_remaining_ms: 299900,
          result: { draft_id: action.parameters.draft_id, rendered: true },
        },
      ],
    });
    await screen.findByText("Preview is open on Integration.");
    fireEvent.click(preview);
    const rejection = "Preview request rejected (invalid_request).";
    await screen.findByText(rejection);
    const reads = vi.mocked(f.adapter.readTemporary).mock.calls.length;
    await waitFor(() =>
      expect(f.adapter.readTemporary).toHaveBeenCalledTimes(reads + 1),
    );
    expect(screen.getByText(rejection)).toBeTruthy();
    expect(screen.getByText("Preview is open on Integration.")).toBeTruthy();
    expect(f.adapter.releaseTemporary).not.toHaveBeenCalled();
  });

  it("shows cleanup quarantine that develops after the view has reopened", async () => {
    const f = previewFixture();
    const capabilities = {
      category: "capabilities",
      generation: "current",
      supported_kinds: ["vr_preview"],
      entries: [],
    } satisfies Omit<SettingsChoices, "admission_health">;
    let first = true;
    let health: SettingsChoices["admission_health"] = "busy";
    vi.mocked(f.adapter.settingsChoices).mockImplementation(
      async (_session, category) => {
        if (category === "capabilities" && first) {
          first = false;
          throw new Error("Initial capability read timed out");
        }
        return { ...capabilities, category, admission_health: health };
      },
    );
    render(<FrontendSettingsHost adapter={f.adapter} />);
    await act(async () => {});
    health = "cleanup_unconfirmed";
    await screen.findAllByText("Temporary resource cleanup is unconfirmed.");
    health = "available";
    await waitFor(() =>
      expect(
        screen.queryAllByText("Temporary resource cleanup is unconfirmed."),
      ).toHaveLength(0),
    );
    expect(f.adapter.readTemporary).not.toHaveBeenCalled();
    expect(f.adapter.acquireTemporary).not.toHaveBeenCalled();
  });

  it("retains pending cancellation through a failed draft reload", async () => {
    const f = previewFixture();
    render(<FrontendSettingsHost adapter={f.adapter} />);
    const preview = await screen.findByRole("button", {
      name: "Open desktop preview",
    });
    await waitFor(() =>
      expect((preview as HTMLButtonElement).disabled).toBe(false),
    );
    fireEvent.click(preview);
    vi.mocked(f.adapter.read).mockRejectedValueOnce(new Error("Read failed"));
    fireEvent.click(
      screen.getByRole("button", { name: "Reload Runtime settings" }),
    );
    await screen.findByText("Read failed");

    fireEvent.click(screen.getByRole("button", { name: "Cancel preview" }));
    expect(f.adapter.releaseTemporary).not.toHaveBeenCalled();

    const [session, , requestId] = vi.mocked(f.adapter.acquireTemporary).mock
      .calls[0];
    await act(async () => {
      f.acknowledge({
        lease_id: "late-preview",
        acquire_request_id: requestId,
        admission: "accepted",
        kind: "vr_preview",
        remaining_ms: 30000,
        maximum_remaining_ms: 300000,
      });
    });
    expect(f.adapter.releaseTemporary).toHaveBeenCalledWith(
      session,
      "late-preview",
    );
    expect(f.adapter.acquireTemporary).toHaveBeenCalledTimes(1);
  });

  it.each([
    FrontendSettingsHost,
    IntegrationSettingsHost,
  ])("preserves empty required text and clears populated optional text in %s", async (Host) => {
    const f = fixture();
    const binding = {
      device_uuid: "fixture-uuid",
      device_name: "HOTAS",
      button_code: 1,
      display_name: "Push to talk",
    };
    f.current().ptt.bindings.TX1 = structuredClone(binding);
    f.current().audio.input_device = "Headset";
    const read = f.adapter.read;
    f.adapter.read = vi.fn(async (resource) =>
      resource.resource === "aircraft_bindings"
        ? ({
            resource,
            revision: "aircraft",
            defaults: false,
            document: {
              kind: "aircraft_bindings",
              value: { TX1: structuredClone(binding) },
            },
          } satisfies ConfigurationSnapshot)
        : read(resource),
    );
    const update = f.adapter.update;
    f.adapter.update = vi.fn(async (request) =>
      request.document.kind === "aircraft_bindings"
        ? ({
            resource: request.resource,
            revision: "aircraft-saved",
            status: "committed",
            application: "applied",
            error: null,
            fields: [],
          } satisfies ConfigurationCommit)
        : update(request),
    );
    render(<Host adapter={f.adapter} />);
    await waitFor(() =>
      expect(screen.getByLabelText("Global TX1 display name")).toBeTruthy(),
    );
    for (const path of ["Global TX1 display name"])
      fireEvent.change(screen.getByLabelText(path), { target: { value: "" } });
    fireEvent.click(
      screen.getByLabelText("Global TX1 backend identity present"),
    );
    fireEvent.change(screen.getByLabelText("Integration input device"), {
      target: { value: "default" },
    });
    fireEvent.click(screen.getByText("Save Runtime settings"));
    await waitFor(() => expect(f.adapter.update).toHaveBeenCalledOnce());
    const runtime = vi.mocked(f.adapter.update).mock.calls[0][0].document;
    if (runtime.kind !== "runtime_settings") throw new Error("wrong document");
    expect(runtime.value.ptt.bindings.TX1?.display_name).toBe("");
    expect(runtime.value.ptt.bindings.TX1?.device_uuid).toBeNull();
    expect(runtime.value.audio.input_device).toBeNull();
    await waitFor(() =>
      expect(screen.getByText(/Saved\. restart required/)).toBeTruthy(),
    );
    for (const path of ["Aircraft TX1 display name"])
      fireEvent.change(screen.getByLabelText(path), { target: { value: "" } });
    fireEvent.click(
      screen.getByLabelText("Aircraft TX1 backend identity present"),
    );
    fireEvent.click(screen.getByText("Save Aircraft PTT bindings"));
    await waitFor(() => expect(f.adapter.update).toHaveBeenCalledTimes(2));
    const aircraft = vi.mocked(f.adapter.update).mock.calls[1][0].document;
    if (aircraft.kind !== "aircraft_bindings")
      throw new Error("wrong document");
    expect(aircraft.value.TX1?.display_name).toBe("");
    expect(aircraft.value.TX1?.device_uuid).toBeNull();
    await waitFor(() =>
      expect(screen.getByText(/Saved\. applied/)).toBeTruthy(),
    );
    f.adapter.update = vi.fn(
      async (request) =>
        ({
          resource: request.resource,
          revision: request.expected_revision,
          status: "rejected",
          application: "not_applicable",
          error: { code: "invalid_request" },
          fields: [],
        }) satisfies ConfigurationCommit,
    );
    fireEvent.change(screen.getByLabelText("vr.theme_preset"), {
      target: { value: "" },
    });
    fireEvent.click(screen.getByText("Save Runtime settings"));
    await waitFor(() =>
      expect(screen.getByText("invalid_request")).toBeTruthy(),
    );
    const rejected = vi.mocked(f.adapter.update).mock.calls[0][0].document;
    if (rejected.kind !== "runtime_settings") throw new Error("wrong document");
    expect(rejected.value.vr.theme_preset).toBe("");
    expect(screen.queryByText(/Save outcome unknown/)).toBeNull();
  });
  it.each([
    FrontendSettingsHost,
    IntegrationSettingsHost,
  ])("keeps numeric fields typed after clearing and replacing their values in %s", async (Host) => {
    const f = fixture();
    render(<Host adapter={f.adapter} />);
    await waitFor(() =>
      expect(screen.getByLabelText("Rio volume")).toBeTruthy(),
    );
    fireEvent.click(screen.getByLabelText("Global TX1 assigned"));
    fireEvent.change(screen.getByLabelText("Global TX1 device name"), {
      target: { value: "HOTAS" },
    });
    for (const [path, replacement] of [
      ["Rio volume", "60"],
      ["vr.style_overrides.opacity", "0.5"],
      ["Global TX1 button code", "3"],
    ]) {
      fireEvent.change(screen.getByLabelText(path), { target: { value: "" } });
      expect(screen.getByLabelText(path).getAttribute("type")).toBe(
        path === "vr.style_overrides.opacity" ? "number" : "text",
      );
      fireEvent.change(screen.getByLabelText(path), {
        target: { value: replacement },
      });
    }
    fireEvent.click(screen.getByText("Save Runtime settings"));
    await waitFor(() => expect(f.adapter.update).toHaveBeenCalledOnce());
    const update = vi.mocked(f.adapter.update).mock.calls[0][0];
    expect(update.document.kind).toBe("runtime_settings");
    if (update.document.kind !== "runtime_settings")
      throw new Error("wrong document");
    expect(update.document.value.audio.rio_volume).toBe(0.6);
    expect(update.document.value.vr.style_overrides.opacity).toBe(0.5);
    expect(update.document.value.ptt.bindings.TX1?.button_code).toBe(3);
    await waitFor(() =>
      expect(screen.getByText(/Saved\. restart required/)).toBeTruthy(),
    );
  });
  it("keeps the new save result when an older application query arrives late", async () => {
    const f = fixture();
    const oldQueries: ((value: ConfigurationCommit[]) => void)[] = [];
    f.adapter.applicationState = vi.fn(
      () =>
        new Promise<ConfigurationCommit[]>((resolve) => {
          oldQueries.push(resolve);
        }),
    );
    render(<FrontendSettingsHost adapter={f.adapter} />);
    await waitFor(() =>
      expect(screen.getByLabelText("dcs.auto_detect")).toBeTruthy(),
    );
    fireEvent.click(screen.getByLabelText("dcs.auto_detect"));
    fireEvent.click(screen.getByText("Save Runtime settings"));
    await waitFor(() =>
      expect(screen.getByText("Saved. restart required")).toBeTruthy(),
    );
    await act(async () => {
      for (const resolve of oldQueries) resolve([]);
    });
    expect(screen.getByText("Saved. restart required")).toBeTruthy();
  });
  it.each([
    "rejected",
    "superseded",
  ])("preserves the confirmed save when its application details are %s", async (detailOutcome) => {
    const f = fixture();
    f.adapter.applicationDetail =
      detailOutcome === "rejected"
        ? vi.fn().mockRejectedValue(new Error("unavailable"))
        : vi.fn().mockResolvedValue([]);
    f.adapter.update = vi.fn(
      async (update): Promise<ConfigurationCommit> => ({
        resource: update.resource,
        status: "committed",
        revision: "new",
        application: "restart_required",
        error: null,
        fields: [],
      }),
    );
    render(<FrontendSettingsHost adapter={f.adapter} />);
    const runtime = within(
      screen.getByRole("region", { name: "Runtime settings" }),
    );
    const detailFailure =
      "Application details unavailable. Reload to check again.";
    if (detailOutcome === "rejected") {
      expect(await runtime.findByText(detailFailure)).toBeTruthy();
    } else {
      await runtime.findByLabelText("dcs.auto_detect");
      expect(await runtime.findByText(detailFailure)).toBeVisible();
    }

    fireEvent.click(runtime.getByLabelText("dcs.auto_detect"));
    fireEvent.click(runtime.getByText("Save Runtime settings"));
    expect(await runtime.findByText("Saved. restart required")).toBeTruthy();
    expect(await runtime.findByText(detailFailure)).toBeTruthy();
  });
  it("renders the same module in two hosts and rejects a stale editor plus non-UI change", async () => {
    const f = fixture();
    render(
      <>
        <div data-testid="frontend">
          <FrontendSettingsHost adapter={f.adapter} />
        </div>
        <div data-testid="integration">
          <IntegrationSettingsHost adapter={f.adapter} />
        </div>
      </>,
    );
    const a = within(screen.getByTestId("frontend")),
      b = within(screen.getByTestId("integration"));
    await waitFor(() =>
      expect(a.getByLabelText("dcs.auto_detect")).toBeTruthy(),
    );
    expect(a.getByText("environment unavailable")).toBeTruthy();
    expect(b.getByText("environment unavailable")).toBeTruthy();
    fireEvent.click(a.getByLabelText("dcs.auto_detect"));
    fireEvent.click(a.getByText("Save Runtime settings"));
    await waitFor(() =>
      expect(a.getByText("Saved. restart required")).toBeTruthy(),
    );
    f.nonUi();
    fireEvent.click(b.getByText("Save Runtime settings"));
    await waitFor(() => expect(b.getByText("stale_revision")).toBeTruthy());
    expect(
      (b.getByText("Save Runtime settings") as HTMLButtonElement).disabled,
    ).toBe(true);
    expect(f.current().audio.system_volume).toBe(0.4);
    expect(f.current().dcs.auto_detect).toBe(false);
    const calls = vi.mocked(f.adapter.update).mock.calls.length;
    fireEvent.click(b.getByText("Reload Runtime settings"));
    await waitFor(() =>
      expect(
        (b.getByText("Save Runtime settings") as HTMLButtonElement).disabled,
      ).toBe(false),
    );
    expect(vi.mocked(f.adapter.update).mock.calls.length).toBe(calls);
    expect((a.getByText("Play sample") as HTMLButtonElement).disabled).toBe(
      true,
    );
  });
  it.each([
    FrontendSettingsHost,
    IntegrationSettingsHost,
  ])("keeps unavailable shell and reports failed application after persistence", async (Host) => {
    const f = fixture();
    f.adapter.read = vi.fn().mockRejectedValue(new Error("owner unavailable"));
    render(<Host adapter={f.adapter} />);
    await waitFor(() =>
      expect(screen.getAllByText("owner unavailable")).toHaveLength(3),
    );
    expect(
      screen.getAllByText(
        "Configuration unavailable. Dependent actions are disabled.",
      ),
    ).toHaveLength(3);
    cleanup();
    const next = fixture();
    next.adapter.update = vi.fn(
      async (update): Promise<ConfigurationCommit> => ({
        resource: update.resource,
        status: "committed",
        revision: "new",
        application: "apply_failed",
        error: { code: "apply_failed" },
        fields: [
          {
            applied_revision: null,
            key: "audio.rio_volume",
            application: "apply_failed",
          },
          {
            applied_revision: null,
            key: "dcs.auto_detect",
            application: "restart_required",
          },
        ],
      }),
    );
    render(<Host adapter={next.adapter} />);
    await waitFor(() =>
      expect(screen.getByLabelText("dcs.auto_detect")).toBeTruthy(),
    );
    fireEvent.click(screen.getByText("Save Runtime settings"));
    await waitFor(() =>
      expect(screen.getByText("Saved. apply failed")).toBeTruthy(),
    );
    expect(screen.getByText("dcs.auto_detect: restart required")).toBeTruthy();
  });
  it("retains invalid draft and treats a lost save reply as unknown without replay", async () => {
    const f = fixture();
    render(<FrontendSettingsHost adapter={f.adapter} />);
    await waitFor(() =>
      expect(screen.getByLabelText("Rio volume")).toBeTruthy(),
    );
    fireEvent.change(screen.getByLabelText("Rio volume"), {
      target: { value: "200" },
    });
    expect(screen.getByText("Save Runtime settings")).toBeDisabled();
    expect(f.current().audio.rio_volume).toBe(1);
    expect(
      (screen.getByLabelText("Rio volume") as HTMLInputElement).value,
    ).toBe("200");
    fireEvent.change(screen.getByLabelText("Rio volume"), {
      target: { value: "70" },
    });
    fireEvent.click(screen.getByText("Save Runtime settings"));
    expect(await screen.findByText("Saved. restart required")).toBeTruthy();
    f.adapter.update = vi.fn().mockRejectedValue(new Error("disconnected"));
    fireEvent.change(screen.getByLabelText("Rio volume"), {
      target: { value: "80" },
    });
    fireEvent.click(screen.getByText("Save Runtime settings"));
    await waitFor(() =>
      expect(screen.getByText(/Save outcome unknown/)).toBeTruthy(),
    );
    expect(screen.queryByText("Saved. restart required")).toBeNull();
    expect(
      (screen.getByLabelText("Rio volume") as HTMLInputElement).value,
    ).toBe("80");
    expect(vi.mocked(f.adapter.update)).toHaveBeenCalledTimes(1);
  });
});

it.each([
  { defaults: true, label: true, host: IntegrationSettingsHost },
  { defaults: false, label: false, host: IntegrationSettingsHost },
  { defaults: null, label: false, host: FrontendSettingsHost },
])("shows a defaults label only for confirmed absence ($defaults)", async ({
  defaults,
  label,
  host: Host,
}) => {
  const { adapter } = fixture();
  const read = adapter.read;
  adapter.read = async (resource) => {
    const snapshot = await read(resource);
    return resource.resource === "aircraft_bindings"
      ? { ...snapshot, defaults }
      : snapshot;
  };
  render(<Host adapter={adapter} />);
  const aircraft = within(
    screen.getByRole("region", { name: "Aircraft PTT bindings" }),
  );
  await waitFor(() =>
    expect(
      aircraft.getByRole("button", { name: "Save Aircraft PTT bindings" }),
    ).toHaveProperty("disabled", false),
  );
  expect(
    aircraft.queryByText(/no saved configuration exists yet/) !== null,
  ).toBe(label);
  expect(aircraft.queryByText(/^Saved\./)).toBeNull();
});

function bindingFixture() {
  const base = fixture();
  const acquire = vi.fn<SettingsHostAdapter["acquireTemporary"]>(
    async (_session, parameters, acquire_request_id) => ({
      lease_id: "binding-lease",
      kind: parameters.kind,
      acquire_request_id,
      admission: "accepted",
      remaining_ms: 30_000,
      maximum_remaining_ms: 300_000,
    }),
  );
  const status = vi.fn<SettingsHostAdapter["readTemporary"]>();
  const release = vi.fn<SettingsHostAdapter["releaseTemporary"]>(
    async () => {},
  );
  const adapter: SettingsHostAdapter = {
    ...base.adapter,
    sessionId: "visible-settings",
    openSession: vi.fn(),
    retireSettingsView: vi.fn(),
    closeSession: vi.fn(),
    settingsChoices: vi.fn<SettingsHostAdapter["settingsChoices"]>(
      async (_session, category) => ({
        category,
        generation: "controller-generation",
        supported_kinds: ["binding_listen"],
        admission_health: "available",
        entries:
          category === "gamepad"
            ? [
                {
                  id: "controller-instance",
                  label: "Throttle",
                  availability: "available",
                  is_default: false,
                },
              ]
            : [],
      }),
    ),
    acquireTemporary: acquire,
    readTemporary: status,
    renewTemporary: vi.fn(),
    releaseTemporary: release,
  };

  function captured(): LeaseStatusSnapshot {
    const [, request, acquireId] =
      acquire.mock.calls[acquire.mock.calls.length - 1];
    if (request.kind !== "binding_listen")
      throw new Error("Unexpected request kind");
    return {
      revision: 4,
      leases: [
        {
          lease_id: "binding-lease",
          acquire_request_id: acquireId,
          kind: "binding_listen",
          state: "retired",
          outcome: "succeeded",
          reason: null,
          cleanup: "confirmed",
          remaining_ms: 0,
          maximum_remaining_ms: 0,
          result: {
            draft_id: request.parameters.draft_id,
            expected_revision: request.parameters.expected_revision,
            aircraft_key: request.parameters.aircraft_key,
            slot: request.parameters.slot,
            candidate: {
              button: {
                device_uuid: "controller-model",
                device_name: "Throttle",
                button_code: 7,
              },
              display_name: "Button 7",
            },
          },
        },
      ],
    };
  }

  return { adapter, acquire, status, release, captured };
}

async function chooseBinding() {
  await screen.findByRole("option", { name: "Throttle" });
  fireEvent.change(screen.getByLabelText("Controller"), {
    target: { value: "controller-instance" },
  });
  fireEvent.change(screen.getByLabelText("PTT slot"), {
    target: { value: "TX2" },
  });
  const listen = screen.getByRole("button", { name: "Listen for binding" });
  await waitFor(() => expect(listen).toBeEnabled());
  fireEvent.click(listen);
}

describe.each([
  FrontendSettingsHost,
  IntegrationSettingsHost,
])("controller capture in %p", (Host) => {
  it.each([
    "busy",
    { code: "busy" },
  ])("shows admission rejection %j and permits retry without status reconciliation", async (error) => {
    const f = bindingFixture();
    f.acquire.mockRejectedValueOnce(normalizeCommandError(error));
    f.status.mockImplementation(async () => f.captured());
    render(<Host adapter={f.adapter} />);
    await chooseBinding();

    expect(
      await screen.findByText("Controller capture is already in use."),
    ).toBeVisible();
    expect(f.status).not.toHaveBeenCalled();
    expect(f.release).not.toHaveBeenCalled();
    const listen = screen.getByRole("button", { name: "Listen for binding" });
    expect(listen).toBeEnabled();

    fireEvent.click(listen);
    expect(
      await screen.findByRole("button", { name: "Accept binding" }),
    ).toBeEnabled();
    expect(f.acquire).toHaveBeenCalledTimes(2);
    expect(f.adapter.update).not.toHaveBeenCalled();
  });

  it("accepts into the exact draft and uses an explicit CAS save", async () => {
    const f = bindingFixture();
    f.status.mockImplementation(async () => f.captured());
    render(<Host adapter={f.adapter} />);
    await chooseBinding();

    fireEvent.click(
      await screen.findByRole("button", { name: "Accept binding" }),
    );
    expect(f.adapter.update).not.toHaveBeenCalled();
    const aircraft = screen.getByRole("region", {
      name: "Aircraft PTT bindings",
    });
    fireEvent.click(
      within(aircraft).getByRole("button", {
        name: "Save Aircraft PTT bindings",
      }),
    );

    expect(f.adapter.update).toHaveBeenCalledWith({
      resource: { resource: "aircraft_bindings", resource_key: "F-14" },
      expected_revision: "aircraft",
      document: {
        kind: "aircraft_bindings",
        value: {
          TX2: {
            device_uuid: "controller-model",
            device_name: "Throttle",
            button_code: 7,
            display_name: "Button 7",
          },
        },
      },
    });
  });
});

it("discards a candidate arriving after the aircraft draft was reloaded", async () => {
  const f = bindingFixture();
  let finish!: (result: LeaseStatusSnapshot) => void;
  f.status.mockReturnValue(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  render(<FrontendSettingsHost adapter={f.adapter} />);
  await chooseBinding();
  await waitFor(() => expect(f.status).toHaveBeenCalled());

  fireEvent.click(
    screen.getByRole("button", { name: "Reload Aircraft PTT bindings" }),
  );
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "Reload Aircraft PTT bindings" }),
    ).toBeEnabled(),
  );
  await act(async () => finish(f.captured()));

  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "Listen for binding" }),
    ).toBeEnabled(),
  );
  expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
  expect(f.adapter.update).not.toHaveBeenCalled();
});

it("releases a lease admitted after the pilot cancelled", async () => {
  const f = bindingFixture();
  let admitted!: (
    value: Awaited<ReturnType<SettingsHostAdapter["acquireTemporary"]>>,
  ) => void;
  f.acquire.mockReturnValue(
    new Promise((resolve) => {
      admitted = resolve;
    }),
  );
  f.status.mockImplementation(async () => f.captured());
  render(<IntegrationSettingsHost adapter={f.adapter} />);
  await chooseBinding();

  fireEvent.click(
    screen.getByRole("button", { name: "Cancel binding capture" }),
  );
  const requestId = f.acquire.mock.calls[0][2];
  await act(async () =>
    admitted({
      lease_id: "binding-lease",
      kind: "binding_listen",
      acquire_request_id: requestId,
      admission: "accepted",
      remaining_ms: 30_000,
      maximum_remaining_ms: 300_000,
    }),
  );

  await waitFor(() =>
    expect(f.release).toHaveBeenCalledWith("visible-settings", "binding-lease"),
  );
  expect(await screen.findByText("Binding capture cancelled.")).toBeVisible();
  expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
});

it("shows retained cleanup health when controller discovery is unavailable", async () => {
  const f = bindingFixture();
  vi.mocked(f.adapter.settingsChoices).mockImplementation(
    async (_session, category) => {
      if (category === "gamepad") throw new Error("discovery unavailable");
      return {
        category,
        generation: "capabilities",
        supported_kinds: ["binding_listen"],
        admission_health: "cleanup_unconfirmed",
        entries: [],
      };
    },
  );
  render(<FrontendSettingsHost adapter={f.adapter} />);
  expect(
    await screen.findByText(
      "Integration reports incomplete temporary settings cleanup.",
    ),
  ).toBeVisible();
  expect(
    screen.getByRole("button", { name: "Listen for binding" }),
  ).toBeDisabled();
});

it("distinguishes same-name controllers and requests the selected ID", async () => {
  const f = bindingFixture();
  vi.mocked(f.adapter.settingsChoices).mockImplementation(
    async (_session, category) => ({
      category,
      generation: "controller-generation",
      supported_kinds: ["binding_listen"],
      admission_health: "available",
      entries:
        category === "gamepad"
          ? ["first-controller", "second-controller"].map((id) => ({
              id,
              label: "Throttle",
              availability: "available",
              is_default: false,
            }))
          : [],
    }),
  );
  f.status.mockImplementation(async () => f.captured());
  render(<FrontendSettingsHost adapter={f.adapter} />);

  expect(
    await screen.findByRole("option", { name: "Throttle (1 of 2)" }),
  ).toBeVisible();
  expect(
    screen.getByRole("option", { name: "Throttle (2 of 2)" }),
  ).toBeVisible();
  fireEvent.change(screen.getByLabelText("Controller"), {
    target: { value: "second-controller" },
  });
  const listen = screen.getByRole("button", { name: "Listen for binding" });
  await waitFor(() => expect(listen).toBeEnabled());
  fireEvent.click(listen);

  await screen.findByRole("button", { name: "Accept binding" });
  expect(f.acquire.mock.calls[0][1]).toMatchObject({
    parameters: {
      gamepad: { id: "second-controller", generation: "controller-generation" },
    },
  });
});

it("accepts a scoped candidate when the OEM label differs from the backend name", async () => {
  const f = bindingFixture();
  vi.mocked(f.adapter.settingsChoices).mockImplementation(
    async (_session, category) => ({
      category,
      generation: "controller-generation",
      supported_kinds: ["binding_listen"],
      admission_health: "available",
      entries:
        category === "gamepad"
          ? [
              {
                id: "controller-instance",
                label: "LEFT VPC Throttle MT-50CM3",
                availability: "available",
                is_default: false,
              },
            ]
          : [],
    }),
  );
  f.status.mockImplementation(async () => f.captured());
  render(<FrontendSettingsHost adapter={f.adapter} />);
  await screen.findByRole("option", { name: "LEFT VPC Throttle MT-50CM3" });
  fireEvent.change(screen.getByLabelText("Controller"), {
    target: { value: "controller-instance" },
  });
  const listen = screen.getByRole("button", { name: "Listen for binding" });
  await waitFor(() => expect(listen).toBeEnabled());
  fireEvent.click(listen);
  expect(
    await screen.findByRole("button", { name: "Accept binding" }),
  ).toBeEnabled();
  expect(
    screen.getByText(/LEFT VPC Throttle MT-50CM3, Button 7 for F-14 TX1/),
  ).toBeVisible();
  expect(f.adapter.update).not.toHaveBeenCalled();
});

function settingsSection(
  section: SettingsSection,
  adapter: SettingsOperations,
) {
  return (
    <SettingsNavigation.Provider value={{ section, select: vi.fn() }}>
      <IntegrationSettingsHost adapter={adapter} />
    </SettingsNavigation.Provider>
  );
}

it("saves a cleared numeric draft as a number after a section switch", async () => {
  const f = fixture();
  const view = render(settingsSection("Audio & speech", f.adapter));
  const field = () => screen.getByLabelText("Speech session timeout (seconds)");
  await screen.findByLabelText("Speech session timeout (seconds)");
  fireEvent.change(field(), { target: { value: "" } });
  view.rerender(settingsSection("DCS World", f.adapter));
  view.rerender(settingsSection("Audio & speech", f.adapter));
  fireEvent.change(field(), { target: { value: "35" } });
  fireEvent.click(screen.getByRole("button", { name: "Save shared settings" }));
  await waitFor(() => expect(f.current().speech_session_timeout_secs).toBe(35));
});

it("releases the matching controller lease after a section switch and lost acquisition reply", async () => {
  const f = bindingFixture();
  let loseReply!: (error: Error) => void;
  f.acquire.mockImplementationOnce(
    () =>
      new Promise((_resolve, reject) => {
        loseReply = reject;
      }),
  );
  f.status.mockImplementation(async () => {
    const snapshot = f.captured();
    const lease = snapshot.leases[0];
    if (!f.release.mock.calls.length) {
      lease.state = "running";
      lease.outcome = "pending";
      lease.result = null;
    }
    snapshot.leases.unshift({
      ...lease,
      acquire_request_id: "other-request",
      lease_id: "other-lease",
    });
    return snapshot;
  });
  const view = render(settingsSection("Push-to-talk", f.adapter));
  await chooseBinding();
  expect(f.acquire).toHaveBeenCalledTimes(1);
  view.rerender(settingsSection("Audio & speech", f.adapter));
  await act(async () => loseReply(new Error("admission response lost")));
  await waitFor(() =>
    expect(f.release).toHaveBeenCalledWith(
      f.adapter.sessionId,
      "binding-lease",
    ),
  );
  view.rerender(settingsSection("Push-to-talk", f.adapter));
  await waitFor(() =>
    expect(
      screen.getByRole("button", { name: "Listen for binding" }),
    ).toBeEnabled(),
  );
  expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
  expect(f.release).toHaveBeenCalledTimes(1);
  expect(f.acquire).toHaveBeenCalledTimes(1);
});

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
      const retry = await screen.findByRole("button", { name: "Check again" });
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

  it("previews both drafts, saves selected fields independently and reopens saved settings", async () => {
    const f = host();
    const view = render(f.section("Audio & speech"));
    const shared = await screen.findByLabelText(
      "Speech session timeout (seconds)",
    );
    fireEvent.change(shared, { target: { value: "35" } });
    view.rerender(f.section("AI provider"));
    const selector = await screen.findByLabelText("AI provider");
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
