import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import type { ConfigurationResource } from "../contracts/ConfigurationResource";
import type { ConfigurationUpdate } from "../contracts/ConfigurationUpdate";
import type { CredentialStatus } from "../contracts/CredentialStatus";
import type { SettingsAction } from "../contracts/SettingsAction";
import type { SettingsLease } from "../contracts/SettingsLease";
import type { SettingsOutcome } from "../contracts/SettingsOutcome";
import type { SettingsPresentationVisibility } from "../contracts/SettingsPresentationVisibility";
import type { SettingsRead } from "../contracts/SettingsRead";
import type { SettingsSession } from "../contracts/SettingsSession";
import type { TemporarySettingsKind } from "../contracts/TemporarySettingsKind";
import { invokeCommand } from "./invoke";

export interface SettingsOperations {
  read(resource: ConfigurationResource): Promise<SettingsRead>;
  update(update: ConfigurationUpdate): Promise<ConfigurationCommit>;
  applicationState(): Promise<ConfigurationCommit[]>;
  applicationDetail?(
    resource: ConfigurationResource,
    revision: string,
  ): Promise<ConfigurationCommit[]>;
  credentialStatus(key: string): Promise<CredentialStatus>;
  replaceCredential(
    key: string,
    expectedRevision: string,
    value: string,
  ): Promise<ConfigurationCommit>;
  removeCredential(
    key: string,
    expectedRevision: string,
  ): Promise<ConfigurationCommit>;
}

export interface SettingsHostAdapter extends SettingsOperations {
  openSession(
    viewGeneration: number,
    presentationRevision: number,
  ): Promise<SettingsSession>;
  retireSettingsView(viewGeneration: number): Promise<void>;
  closeSession(sessionId: string): Promise<void>;
  acquireTemporary(
    sessionId: string,
    kind: TemporarySettingsKind,
  ): Promise<SettingsLease>;
  renewTemporary(sessionId: string, leaseId: string): Promise<SettingsLease>;
  releaseTemporary(sessionId: string, leaseId: string): Promise<void>;
}

export const settingsLifecycle = {
  getPresentationVisibility: () =>
    invokeCommand<SettingsPresentationVisibility>(
      "get_settings_presentation_visibility",
    ),
  openSession: (viewGeneration: number, presentationRevision: number) =>
    invokeCommand<SettingsSession>("open_settings_session", {
      viewGeneration,
      presentationRevision,
    }),
  retireSettingsView: (viewGeneration: number) =>
    invokeCommand<void>("retire_settings_view", { viewGeneration }),
  closeSession: (sessionId: string) =>
    invokeCommand<void>("close_settings_session", { session: sessionId }),
  waitForDisconnect: (sessionId: string) =>
    invokeCommand<void>("wait_settings_disconnect", { session: sessionId }),
};

async function send(
  session: string,
  action: SettingsAction,
): Promise<SettingsOutcome> {
  return invokeCommand<SettingsOutcome>("settings_action", { session, action });
}

function result<K extends SettingsOutcome["result"]>(
  response: SettingsOutcome,
  expected: K,
): Extract<SettingsOutcome, { result: K }> {
  if (response.result !== expected)
    throw new Error("Unexpected settings result");
  return response as Extract<SettingsOutcome, { result: K }>;
}

export function settingsAdapter(
  session: string,
  isCurrent: () => boolean,
): SettingsHostAdapter {
  const request = (action: SettingsAction, sessionId = session) => {
    if (!isCurrent() || sessionId !== session) {
      return Promise.reject(new Error("Settings session retired"));
    }
    return send(session, action);
  };
  return {
    ...settingsLifecycle,
    read: async (resource) =>
      result(await request({ action: "read", resource }), "read").value,
    update: async (update) =>
      result(await request({ action: "update", update }), "commit").value,
    applicationState: async () =>
      result(
        await request({
          action: "application_state",
          resource: null,
          revision: null,
        }),
        "application_state",
      ).value,
    applicationDetail: async (resource, revision) =>
      result(
        await request({ action: "application_state", resource, revision }),
        "application_state",
      ).value,
    credentialStatus: async (key) =>
      result(
        await request({ action: "credential_status", key }),
        "credential_status",
      ).value,
    replaceCredential: async (key, expected_revision, value) =>
      result(
        await request({
          action: "replace_credential",
          key,
          expected_revision,
          value,
        }),
        "commit",
      ).value,
    removeCredential: async (key, expected_revision) =>
      result(
        await request({ action: "remove_credential", key, expected_revision }),
        "commit",
      ).value,
    acquireTemporary: async (sessionId, kind) =>
      result(await request({ action: "acquire", kind }, sessionId), "lease")
        .value,
    renewTemporary: async (sessionId, lease_id) =>
      result(await request({ action: "renew", lease_id }, sessionId), "lease")
        .value,
    releaseTemporary: async (sessionId, lease_id) => {
      result(
        await request({ action: "release", lease_id }, sessionId),
        "released",
      );
    },
  };
}

/** Legacy shortcut callers still receive explicit persisted/apply failure text. */
export function requireConfigurationCommit(result: ConfigurationCommit): void {
  if (result.status !== "committed")
    throw new Error(
      `Configuration rejected: ${result.error?.code ?? "unavailable"}. Reload before retrying.`,
    );
  if (result.application === "apply_failed")
    throw new Error(
      "Configuration saved; runtime application failed. Reload before explicitly retrying application.",
    );
}
