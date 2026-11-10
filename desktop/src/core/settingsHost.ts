import type { ConfigurationCommit } from "../contracts/ConfigurationCommit";
import type { ConfigurationResource } from "../contracts/ConfigurationResource";
import type { ConfigurationSnapshot } from "../contracts/ConfigurationSnapshot";
import type { ConfigurationUpdate } from "../contracts/ConfigurationUpdate";
import type { CredentialStatus } from "../contracts/CredentialStatus";
import { invokeCommand } from "./invoke";

export interface SettingsHostAdapter {
  read(resource: ConfigurationResource): Promise<ConfigurationSnapshot>;
  update(update: ConfigurationUpdate): Promise<ConfigurationCommit>;
  applicationState(): Promise<ConfigurationCommit[]>;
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

/** Direct owner adapter. #523 supplies the equivalent authenticated local adapter. */
export const directSettingsHost: SettingsHostAdapter = {
  read: (resource) => invokeCommand("configuration_read", { resource }),
  update: (update) => invokeCommand("configuration_update", { update }),
  applicationState: () => invokeCommand("configuration_application_state"),
  credentialStatus: (key) =>
    invokeCommand("configuration_credential_status", { key }),
  replaceCredential: (key, expectedRevision, value) =>
    invokeCommand("configuration_credential_replace", {
      key,
      expectedRevision,
      value,
    }),
  removeCredential: (key, expectedRevision) =>
    invokeCommand("configuration_credential_remove", { key, expectedRevision }),
};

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
