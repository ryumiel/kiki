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
import profile from "../../../contracts/integration-admin-profile.json";
import { fixture } from "../../test-support/settingsModuleFixture";
import {
  FrontendSettingsHost,
  IntegrationSettingsHost,
  ResourceEditor,
} from "../components/settings/SettingsModule";
import {
  SettingsNavigation,
  type SettingsSection,
} from "../components/settings/SettingsNavigation";
import type { LeaseStatusSnapshot } from "../contracts/LeaseStatusSnapshot";
import type { SettingsChoices } from "../contracts/SettingsChoices";
import { normalizeCommandError } from "../core/invoke";
import type {
  SettingsHostAdapter,
  SettingsOperations,
} from "../core/settingsHost";

afterEach(cleanup);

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

it("saves an exact Windows endpoint across same-name selections and reload", async () => {
  const f = fixture();
  const a = "{0.0.1.00000000}.{first-endpoint}";
  const b = "{0.0.1.00000000}.{second-endpoint}";
  f.current().audio.input_device = { wasapi_endpoint_id: a };
  f.current().audio.output_device = { wasapi_endpoint_id: "output-a" };
  f.adapter.audioChoices = async (category) => ({
    category,
    generation: "current",
    supported_kinds: [],
    admission_health: "available",
    entries: (category === "audio_input"
      ? [a, b]
      : ["output-a", "output-b"]
    ).map((endpoint_id, index) => ({
      id: `${category}-${index}`,
      label: category === "audio_input" ? "Microphone" : "Headset",
      is_default: false,
      availability: "available",
      saved_selection: { status: "windows_endpoint", endpoint_id },
    })),
  });
  const view = render(settingsSection("Audio & speech", f.adapter));
  const input = await screen.findByLabelText("Integration input device");
  const first = await within(input).findByRole("option", {
    name: /Microphone.*1 of 2/,
  });
  expect(first).not.toBeDisabled();
  expect(
    within(input).getByRole("option", { name: /Microphone.*2 of 2/ }),
  ).not.toBeDisabled();
  const output = screen.getByLabelText("Integration output device");
  await within(output).findByRole("option", { name: /Headset.*2 of 2/ });
  fireEvent.change(input, { target: { value: "choice:audio_input-1" } });
  fireEvent.change(output, { target: { value: "choice:audio_output-1" } });
  expect(
    screen.getByText(/Save will commit: .*Input device.*Output device/),
  ).toBeVisible();
  expect(screen.queryByText(/wasapi_endpoint_id/)).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Save shared settings" }));
  await waitFor(() =>
    expect(f.current().audio.input_device).toEqual({ wasapi_endpoint_id: b }),
  );
  expect(f.current().audio.output_device).toEqual({
    wasapi_endpoint_id: "output-b",
  });
  view.unmount();
  render(settingsSection("Audio & speech", f.adapter));
  await waitFor(() =>
    expect(screen.getByLabelText("Integration input device")).toHaveValue(
      "choice:audio_input-1",
    ),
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
    await captureControls().findByRole("button", { name: "Accept binding" }),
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
    await captureControls().findByRole("button", { name: "Accept binding" }),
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

function captureControls() {
  const fieldset = screen
    .getByText("Capture a PTT binding", { selector: "legend" })
    .closest("fieldset");
  if (!fieldset) throw new Error("Missing controller capture fieldset");
  return within(fieldset);
}

async function chooseBinding() {
  const capture = captureControls();
  const controller = capture.getByLabelText("Controller");
  await within(controller).findByRole("option", { name: "Throttle" });
  fireEvent.change(controller, {
    target: { value: "controller-instance" },
  });
  fireEvent.change(capture.getByLabelText("PTT slot"), {
    target: { value: "TX2" },
  });
  const listen = capture.getByRole("button", { name: "Listen for binding" });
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
    const listen = captureControls().getByRole("button", {
      name: "Listen for binding",
    });
    expect(listen).toBeEnabled();

    fireEvent.click(listen);
    expect(
      await captureControls().findByRole("button", {
        name: "Accept binding",
      }),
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
      await captureControls().findByRole("button", {
        name: "Accept binding",
      }),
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
      captureControls().getByRole("button", { name: "Listen for binding" }),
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
    captureControls().getByRole("button", { name: "Cancel binding capture" }),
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
  expect(f.adapter.update).not.toHaveBeenCalled();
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
    captureControls().getByRole("button", { name: "Listen for binding" }),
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

  const controller = captureControls().getByLabelText("Controller");
  const options = within(controller);
  expect(
    await options.findByRole("option", { name: "Throttle (1 of 2)" }),
  ).toBeVisible();
  expect(
    options.getByRole("option", { name: "Throttle (2 of 2)" }),
  ).toBeVisible();
  fireEvent.change(controller, {
    target: { value: "second-controller" },
  });
  const listen = captureControls().getByRole("button", {
    name: "Listen for binding",
  });
  await waitFor(() => expect(listen).toBeEnabled());
  fireEvent.click(listen);

  await captureControls().findByRole("button", { name: "Accept binding" });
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
  const controller = captureControls().getByLabelText("Controller");
  await within(controller).findByRole("option", {
    name: "LEFT VPC Throttle MT-50CM3",
  });
  fireEvent.change(controller, {
    target: { value: "controller-instance" },
  });
  const listen = captureControls().getByRole("button", {
    name: "Listen for binding",
  });
  await waitFor(() => expect(listen).toBeEnabled());
  fireEvent.click(listen);
  expect(
    await captureControls().findByRole("button", { name: "Accept binding" }),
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
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    await act(async () => loseReply(new Error("admission response lost")));
    expect(f.status).toHaveBeenCalledTimes(1);
    expect(f.release).not.toHaveBeenCalled();
    await act(() =>
      vi.advanceTimersByTimeAsync(profile.limits.min_refresh_interval_ms),
    );
    expect(f.status).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
  await waitFor(() =>
    expect(f.release).toHaveBeenCalledWith(
      f.adapter.sessionId,
      "binding-lease",
    ),
  );
  view.rerender(settingsSection("Push-to-talk", f.adapter));
  await waitFor(() =>
    expect(
      captureControls().getByRole("button", { name: "Listen for binding" }),
    ).toBeEnabled(),
  );
  expect(screen.queryByRole("button", { name: "Accept binding" })).toBeNull();
  expect(f.release).toHaveBeenCalledTimes(1);
  expect(f.acquire).toHaveBeenCalledTimes(1);
});
