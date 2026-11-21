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
  fireEvent.change(screen.getByLabelText("audio.input_device"), {
    target: { value: "" },
  });
  expect(state.draft?.audio.input_device).toBeNull();
  fireEvent.change(screen.getByLabelText("audio.rio_volume"), {
    target: { value: "" },
  });
  expect(state.draft?.audio.rio_volume).toBeNull();
  expect(screen.getByLabelText("audio.rio_volume")).toHaveAttribute(
    "type",
    "number",
  );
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
  const volume = await screen.findByLabelText("audio.rio_volume");
  fireEvent.change(volume, { target: { value: "0.4" } });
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
  expect(volume).toHaveValue(0.4);
  await act(async () => oldDetails.resolve([commit()]));
  expect(screen.queryByText(/Saved\./)).toBeNull();
  fake.read(Promise.resolve(snapshot()));
  fake.detail("preview-1", Promise.resolve([]));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  await waitFor(() => expect(volume).toHaveValue(1));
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
  await screen.findByDisplayValue("0.7");
  await act(async () => save.resolve(commit()));
  expect(screen.getByLabelText("audio.rio_volume")).toHaveValue(0.7);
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
  const volume = await screen.findByLabelText("audio.rio_volume");
  fireEvent.change(volume, { target: { value: "0.4" } });
  fake.read(Promise.reject(new Error("read unavailable")));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  expect(await screen.findByText("read unavailable")).toBeVisible();
  expect(screen.getByLabelText("audio.rio_volume")).toHaveValue(0.4);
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
  const volume = await screen.findByLabelText("audio.rio_volume");
  fireEvent.change(volume, { target: { value: "0.4" } });
  fireEvent.click(screen.getByText("Save Runtime settings"));
  await screen.findByText("stale_revision");
  fake.read(Promise.reject(new Error("read unavailable")));
  fireEvent.click(screen.getByText("Reload Runtime settings"));
  await screen.findByText("read unavailable");
  expect(screen.getByLabelText("audio.rio_volume")).toHaveValue(0.4);
  expect(screen.getByText("Save Runtime settings")).toBeDisabled();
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
