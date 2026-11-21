import "@testing-library/jest-dom/vitest";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { commit, scenarioState } from "../../preview/scenarios";
import {
  deferred,
  runtimeSettingsFake,
} from "../../test-support/runtimeSettingsFake";
import { RuntimeSettingsView } from "../components/settings/RuntimeSettingsView";
import { ResourceEditor } from "../components/settings/SettingsModule";
import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import type { SettingsRead } from "../contracts/SettingsRead";

afterEach(cleanup);
const resource = { resource: "runtime_settings" } as const;
function snapshot(): SettingsRead {
  const value = scenarioState("ready").draft;
  if (!value) throw new Error("Missing scenario draft");
  return {
    resource,
    revision: "preview-1",
    defaults: false,
    document: { kind: "runtime_settings", value },
  };
}

function revisionCommit(revision: string): ConfigurationCommit {
  const result = commit();
  return {
    ...result,
    revision,
    fields: result.fields.map((field) => ({
      ...field,
      applied_revision: field.applied_revision === null ? null : revision,
    })),
  };
}

it.each([
  { details: [] },
  { details: [revisionCommit("other")] },
])("reports missing reload application details without attributing stale results", async ({
  details,
}) => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([revisionCommit("preview-1")]));
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  await screen.findByText(/Saved\./);
  const next = snapshot();
  next.revision = "preview-2";
  if (next.document.kind === "runtime_settings")
    next.document.value.audio.rio_volume = 0.4;
  fake.read(Promise.resolve(next));
  fake.detail("preview-2", Promise.resolve(details));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  expect(
    await screen.findByText(
      "Application details unavailable. Reload to check again.",
    ),
  ).toBeVisible();
  expect(screen.getByLabelText("Rio volume")).toHaveValue("40");
  expect(screen.queryByText(/Saved\./)).toBeNull();
  expect(screen.getByText("Save Runtime settings")).toBeEnabled();
  fake.assertConsumed();
});

it("exposes understandable names for audio and PTT controls", () => {
  const state = scenarioState("ready");
  if (!state.draft) throw new Error("Missing draft");
  state.draft.ptt.bindings.TX1 = {
    device_name: "Stick",
    device_uuid: "",
    button_code: 0,
    display_name: "",
  };
  render(
    <RuntimeSettingsView
      {...state}
      onSave={() => {}}
      onReload={() => {}}
      onChange={() => {}}
    />,
  );
  expect(
    screen.getByRole("combobox", { name: "Integration input device" }),
  ).toBeVisible();
  expect(screen.getByRole("textbox", { name: "Rio volume" })).toBeVisible();
  expect(screen.getByRole("checkbox", { name: "PTT enabled" })).toBeVisible();
  expect(
    screen.getByRole("textbox", { name: "Global TX1 button code" }),
  ).toBeVisible();
});

it("renders the passive field editor with nullable and invalid numeric drafts", () => {
  let state = scenarioState("ready");
  const draw = () => (
    <RuntimeSettingsView
      {...state}
      onSave={() => {}}
      onReload={() => {}}
      onChange={(draft) => {
        state = { ...state, draft };
        view.rerender(draw());
      }}
    />
  );
  const view = render(draw());
  fireEvent.change(screen.getByLabelText("Integration input device"), {
    target: { value: "default" },
  });
  expect(state.draft?.audio.input_device).toBeNull();
  fireEvent.change(screen.getByLabelText("Rio volume"), {
    target: { value: "37.5" },
  });
  expect(state.draft?.audio.rio_volume).toBe(0.375);
  expect(screen.getByLabelText("Rio volume")).toHaveAttribute("type", "text");
});

it("uses the production controller for deferred save, stale reply and explicit reload", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  const oldDetails = deferred<ConfigurationCommit[]>();
  fake.detail("preview-1", oldDetails.promise);
  const save = deferred<ConfigurationCommit>();
  fake.save(save.promise);
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  const volume = await screen.findByLabelText("Rio volume");
  fireEvent.change(volume, { target: { value: "40" } });
  fireEvent.click(screen.getByText("Save Runtime settings"));
  expect(volume).toBeDisabled();
  expect(fake.updates[0].expected_revision).toBe("preview-1");
  await act(async () =>
    save.resolve({
      ...commit(),
      status: "rejected",
      error: { code: "stale_revision" },
    }),
  );
  expect(screen.getByRole("alert")).toHaveTextContent("stale_revision");
  expect(volume).toHaveValue("40");
  await act(async () => oldDetails.resolve([commit()]));
  expect(screen.queryByText(/Saved\./)).toBeNull();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  await waitFor(() => expect(volume).toHaveValue("100"));
  fake.assertConsumed();
});

it("retires deferred saves on adapter replacement without changing the next owner's draft", async () => {
  const first = runtimeSettingsFake();
  first.read(Promise.resolve(snapshot()));
  first.detail("preview-1", Promise.resolve([]));
  const save = deferred<ConfigurationCommit>();
  first.save(save.promise);
  const view = render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={first.adapter}
    />,
  );
  fireEvent.click(await screen.findByText("Save Runtime settings"));
  const next = runtimeSettingsFake();
  const read = snapshot();
  if (read.document.kind === "runtime_settings")
    read.document.value.audio.rio_volume = 0.7;
  next.read(Promise.resolve(read));
  next.detail("preview-1", Promise.resolve([]));
  view.rerender(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={next.adapter}
    />,
  );
  await screen.findByDisplayValue("70");
  await act(async () => save.resolve(commit()));
  expect(screen.getByLabelText("Rio volume")).toHaveValue("70");
  expect(screen.queryByText(/Saved\./)).toBeNull();
  first.assertConsumed();
  next.assertConsumed();
});

it("retains the same owner's draft when an explicit reload fails", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  const volume = await screen.findByLabelText("Rio volume");
  fireEvent.change(volume, { target: { value: "40" } });
  fake.read(Promise.reject(new Error("read unavailable")));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  expect(await screen.findByText("read unavailable")).toBeVisible();
  expect(screen.getByLabelText("Rio volume")).toHaveValue("40");
  fake.assertConsumed();
});

it("keeps the stale-save gate after a failed reconciliation read", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  fake.save(
    Promise.resolve({
      ...commit(),
      status: "rejected",
      error: { code: "stale_revision" },
    }),
  );
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  const volume = await screen.findByLabelText("Rio volume");
  fireEvent.change(volume, { target: { value: "40" } });
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await screen.findByText("stale_revision");
  fake.read(Promise.reject(new Error("read unavailable")));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  await screen.findByText("read unavailable");
  expect(screen.getByLabelText("Rio volume")).toHaveValue("40");
  expect(screen.getByText("Save Runtime settings")).toBeDisabled();
  fake.assertConsumed();
});

it("retains an invalid percentage and blocks submitting the previous typed value", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  const volume = await screen.findByLabelText("Rio volume");
  fireEvent.change(volume, { target: { value: "101" } });
  expect(volume).toHaveValue("101");
  expect(screen.getByText("Save Runtime settings")).toBeDisabled();
  expect(fake.updates).toHaveLength(0);
  fake.assertConsumed();
});

it("retains incomplete percentage text", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  const volume = await screen.findByLabelText("Rio volume");
  fireEvent.change(volume, { target: { value: "1e" } });
  expect(volume).toHaveValue("1e");
  expect(screen.getByText("Save Runtime settings")).toBeDisabled();
  fake.assertConsumed();
});

it("shows unsaved input separately from the last saved outcome", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail(
    "preview-1",
    Promise.resolve([
      {
        ...commit(),
        revision: "preview-1",
        fields: [
          ...commit().fields,
          {
            key: "ptt.bindings.TX1.button_code",
            application: "apply_failed",
            applied_revision: null,
          },
          {
            key: "future.field",
            application: "applied",
            applied_revision: "preview-1",
          },
        ],
      },
    ]),
  );
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  await screen.findByText(/Saved\./);
  expect(screen.getAllByText("Rio volume")).toHaveLength(2);
  expect(screen.getByText("Global TX1 button code")).toBeVisible();
  expect(screen.getByText("future.field: applied")).toBeVisible();
  expect(screen.getByText("No unsaved changes.")).toBeVisible();
  fireEvent.change(screen.getByLabelText("Rio volume"), {
    target: { value: "" },
  });
  expect(screen.getByText("Unsaved changes.")).toBeVisible();
  expect(screen.getByText(/Saved\./)).toBeVisible();
  fake.assertConsumed();
});

it("returns to clean when an unrelated field is reverted", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail(
    "preview-1",
    Promise.resolve([{ ...commit(), revision: "preview-1" }]),
  );
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  const field = await screen.findByLabelText("dcs.auto_detect");
  fireEvent.click(field);
  expect(screen.getByText("Unsaved changes.")).toBeVisible();
  fireEvent.click(field);
  expect(screen.getByText("No unsaved changes.")).toBeVisible();
  expect(screen.getByText(/Saved\./)).toBeVisible();
  fake.assertConsumed();
});

it("replaces invalid raw input on an equal-valued explicit read", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  const volume = await screen.findByLabelText("Rio volume");
  fireEvent.change(volume, { target: { value: "1e" } });
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  await waitFor(() => expect(volume).toHaveValue("100"));
  expect(screen.getByText("Save Runtime settings")).toBeEnabled();
  fake.assertConsumed();
});

it("saves a fractional percentage with an unrelated edit in one complete document", async () => {
  const fake = runtimeSettingsFake();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  fake.save(Promise.resolve(commit()));
  render(
    <ResourceEditor
      title="Runtime settings"
      resource={resource}
      adapter={fake.adapter}
    />,
  );
  fireEvent.change(await screen.findByLabelText("Rio volume"), {
    target: { value: "37.5" },
  });
  fireEvent.click(screen.getByLabelText("dcs.auto_detect"));
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await waitFor(() => expect(fake.updates).toHaveLength(1));
  const update = fake.updates[0];
  expect(update.expected_revision).toBe("preview-1");
  if (update.document.kind !== "runtime_settings")
    throw new Error("wrong document");
  expect(update.document.value.audio.rio_volume).toBe(0.375);
  expect(update.document.value.dcs.auto_detect).toBe(false);
  expect(update.document.value.audio.system_volume).toBe(1);
  fake.assertConsumed();
});

it("rejects unsupported and unplanned operations in the strict harness", async () => {
  const { adapter } = runtimeSettingsFake();
  await expect(
    adapter.read({ resource: "runtime_environment" }),
  ).rejects.toThrow("Unsupported");
  await expect(adapter.read(resource)).rejects.toThrow("Unexpected");
  await expect(adapter.credentialStatus("xai.api-key")).rejects.toThrow(
    "Unsupported",
  );
  await expect(adapter.applicationDetail?.(resource, "wrong")).rejects.toThrow(
    "Unexpected",
  );
});

it("retains unplanned actual-host action violations after a caller catches them", async () => {
  const fake = runtimeSettingsFake();
  await expect(
    fake.handle({ action: "release", lease_id: "unplanned" }),
  ).rejects.toThrow("Unplanned");
  expect(() => fake.assertConsumed()).toThrow("Unplanned");
});
