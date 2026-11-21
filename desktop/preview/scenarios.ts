import type { RuntimeSettingsViewProps } from "../src/components/settings/RuntimeSettingsView";
import type { ConfigurationCommit } from "../src/contracts/ConfigurationCommit";
import { defaults } from "./defaults";

export const scenarioIds = [
  "loading",
  "read-failure",
  "defaults",
  "ready",
  "edited",
  "pending-save",
  "stale-rejection",
  "unknown-save",
  "restart-required",
  "mixed-application",
  "cleanup-unconfirmed",
] as const;
export type ScenarioId = (typeof scenarioIds)[number];
export type ScenarioState = Omit<
  RuntimeSettingsViewProps,
  "onChange" | "onReload" | "onSave" | "temporaryActions"
>;

export function commit(mixed = false): ConfigurationCommit {
  return {
    resource: { resource: "runtime_settings" },
    status: "committed",
    revision: "preview-2",
    application: "restart_required",
    error: null,
    fields: [
      {
        key: "audio.rio_volume",
        application: "applied",
        applied_revision: "preview-2",
      },
      {
        key: "dcs.auto_detect",
        application: "restart_required",
        applied_revision: null,
      },
      ...(mixed
        ? [
            {
              key: "vr.theme_preset",
              application: "apply_failed" as const,
              applied_revision: null,
            },
          ]
        : []),
    ],
  };
}

/** Fresh objects per mount: neither scenarios nor host compositions share drafts. */
export function scenarioState(id: ScenarioId): ScenarioState {
  const state: ScenarioState = {
    title: "Runtime settings",
    available: true,
    defaults: false,
    draft: structuredClone(defaults),
    error: null,
    applicationUnavailable: false,
    result: null,
    busy: false,
    reloadRequired: false,
  };
  if (id === "loading" || id === "read-failure") {
    state.available = false;
    state.draft = null;
    state.busy = id === "loading";
    if (id === "read-failure") state.error = "Preview read failed";
  }
  if (id === "defaults") state.defaults = true;
  if (id === "edited" && state.draft) state.draft.audio.rio_volume = 0.4;
  if (id === "pending-save") state.busy = true;
  if (id === "stale-rejection" || id === "unknown-save") {
    state.reloadRequired = true;
    state.error =
      id === "stale-rejection"
        ? "stale_revision"
        : "Save outcome unknown. Reload to reconcile before explicitly resubmitting.";
  }
  if (id === "restart-required" || id === "mixed-application")
    state.result = commit(id === "mixed-application");
  return state;
}
