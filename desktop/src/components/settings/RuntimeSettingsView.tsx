import type { ReactNode } from "react";
import type { ConfigurationCommit } from "../../contracts/ConfigurationCommit";
import type { Settings } from "../../contracts/Settings";
import { FieldEditor, type Json } from "./FieldEditor";

/** Passive runtime-settings presentation. The connected owner supplies every effect. */
export interface RuntimeSettingsViewProps {
  title: string;
  available: boolean;
  defaults: boolean | null;
  draft: Settings | null;
  error: string | null;
  applicationUnavailable: boolean;
  result: ConfigurationCommit | null;
  busy: boolean;
  reloadRequired: boolean;
  onReload: () => void;
  onSave: () => void;
  onChange: (value: Settings) => void;
  temporaryActions?: ReactNode;
}

export function RuntimeSettingsView({
  title,
  available,
  defaults,
  draft,
  error,
  applicationUnavailable,
  result,
  busy,
  reloadRequired,
  onReload,
  onSave,
  onChange,
  temporaryActions,
}: RuntimeSettingsViewProps) {
  return (
    <section className="panel" aria-label={title} id="settings-audio">
      <h3>{title}</h3>
      {defaults === true && (
        <p>Defaults — no saved configuration exists yet.</p>
      )}
      {error && <p role="alert">{error}</p>}
      {applicationUnavailable && (
        <p role="alert">
          Application details unavailable. Reload to check again.
        </p>
      )}
      {!available && (
        <p>Configuration unavailable. Dependent actions are disabled.</p>
      )}
      <button type="button" disabled={busy} onClick={onReload}>
        Reload {title}
      </button>
      {draft && (
        <FieldEditor
          value={draft as unknown as Json}
          path=""
          disabled={busy || reloadRequired}
          onChange={(next) => onChange(next as unknown as Settings)}
        />
      )}
      {temporaryActions}
      <button
        type="button"
        disabled={busy || !available || !draft || reloadRequired}
        onClick={onSave}
      >
        Save {title}
      </button>
      {result?.status === "committed" && (
        <div role="status">
          <p>Saved. {result.application.replace(/_/g, " ")}</p>
          {result.fields.map((field) => (
            <p key={field.key}>
              {field.key}: {field.application.replace(/_/g, " ")}
            </p>
          ))}
        </div>
      )}
      {reloadRequired && (
        <p>
          Your draft is retained. Reload explicitly, review the latest values,
          then resubmit.
        </p>
      )}
    </section>
  );
}
