import profile from "../../../contracts/integration-admin-profile.json";
import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import type { ConfigurationResource } from "../contracts/ConfigurationResource";
import type { ConfigurationUpdate } from "../contracts/ConfigurationUpdate";
import type { CredentialStatus } from "../contracts/CredentialStatus";
import type { LeaseStatusSnapshot } from "../contracts/LeaseStatusSnapshot";
import type { SettingsAction } from "../contracts/SettingsAction";
import type { SettingsChoiceCategory } from "../contracts/SettingsChoiceCategory";
import type { SettingsChoices } from "../contracts/SettingsChoices";
import type { SettingsLease } from "../contracts/SettingsLease";
import type { SettingsOutcome } from "../contracts/SettingsOutcome";
import type { SettingsPresentationVisibility } from "../contracts/SettingsPresentationVisibility";
import type { SettingsRead } from "../contracts/SettingsRead";
import type { SettingsSession } from "../contracts/SettingsSession";
import type { TemporarySettingsParameters } from "../contracts/TemporarySettingsParameters";
import { invokeCommand } from "./invoke";

export type AudioChoiceCategory = Extract<
  SettingsChoiceCategory,
  "audio_input" | "audio_output"
>;

export interface SettingsOperations {
  audioChoices?(category: AudioChoiceCategory): Promise<SettingsChoices>;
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
  readonly sessionId: string;
  openSession(
    viewGeneration: number,
    presentationRevision: number,
  ): Promise<SettingsSession>;
  retireSettingsView(viewGeneration: number): Promise<void>;
  closeSession(sessionId: string): Promise<void>;
  acquireTemporary(
    sessionId: string,
    parameters: TemporarySettingsParameters,
    acquireRequestId: string,
  ): Promise<SettingsLease>;
  settingsChoices(
    sessionId: string,
    category: SettingsChoiceCategory,
  ): Promise<SettingsChoices>;
  readTemporary(
    sessionId: string,
    leaseId: string | null,
  ): Promise<LeaseStatusSnapshot>;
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
  let statusRead: {
    leaseId: string | null;
    started: number;
    pending: boolean;
    promise: Promise<LeaseStatusSnapshot>;
  } | null = null;
  let leaseStatusRevision = 0;
  const request = async (action: SettingsAction, sessionId = session) => {
    if (!isCurrent() || sessionId !== session) {
      throw new Error("Settings session retired");
    }
    return send(session, action).then(
      (response) => {
        if (!isCurrent()) throw new Error("Settings session retired");
        return response;
      },
      (error: unknown) => {
        if (!isCurrent()) throw new Error("Settings session retired");
        throw error;
      },
    );
  };
  const choices = async (
    category: SettingsChoiceCategory,
    sessionId = session,
  ) =>
    result(await request({ action: "choices", category }, sessionId), "choices")
      .value;
  return {
    ...settingsLifecycle,
    audioChoices: (category) => choices(category),
    sessionId: session,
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
    acquireTemporary: async (sessionId, parameters, acquire_request_id) =>
      result(
        await request(
          { action: "acquire", parameters, acquire_request_id },
          sessionId,
        ),
        "lease",
      ).value,
    settingsChoices: (sessionId, category) => choices(category, sessionId),
    readTemporary: async (sessionId, lease_id) => {
      if (!isCurrent() || sessionId !== session)
        throw new Error("Settings session retired");
      if (
        statusRead &&
        (statusRead.pending ||
          performance.now() - statusRead.started <
            profile.limits.min_refresh_interval_ms)
      ) {
        if (statusRead.leaseId !== lease_id)
          throw new Error("Lease status read already pending");
        const snapshot = await statusRead.promise;
        if (!isCurrent()) throw new Error("Settings session retired");
        return snapshot;
      }
      // Simultaneous visible resource controls share one scoped snapshot. This
      // is lazy coalescing; it creates no timer or automatic operation.
      const promise = (async () => {
        const snapshot = result(
          await request({ action: "lease_read", lease_id }, sessionId),
          "lease_status",
        ).value;
        if (snapshot.revision < leaseStatusRevision) {
          throw new Error("Lease status read retired");
        }
        leaseStatusRevision = snapshot.revision;
        return snapshot;
      })();
      const reading = {
        leaseId: lease_id,
        started: performance.now(),
        pending: true,
        promise,
      };
      statusRead = reading;
      try {
        return await promise;
      } finally {
        reading.pending = false;
      }
    },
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
