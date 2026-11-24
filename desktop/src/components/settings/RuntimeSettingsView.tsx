import type { ReactNode } from "react";
import type { ConfigurationCommit } from "../../contracts/ConfigurationCommit";
import type { PttTxSlot } from "../../contracts/PttTxSlot";
import type { Settings } from "../../contracts/Settings";
import type { SettingsChoice } from "../../contracts/SettingsChoice";
import { validBindings } from "./AircraftPttView";
import { AudioDeviceSelect } from "./AudioDeviceSelect";
import {
  AudioVolumes,
  parseVolume,
  type RawVolumes,
  type VolumeField,
  volumeDraft,
} from "./AudioVolumes";
import { FieldEditor, type Json } from "./FieldEditor";
import { PttFields, type RawButtons, validButtons } from "./PttFields";
import { useSettingsNavigation } from "./SettingsNavigation";

const fieldLabels: Record<string, string> = {
  "audio.input_device": "Input device",
  "audio.output_device": "Output device",
  "audio.input_volume": "Input volume",
  "audio.output_volume": "Output volume",
  "audio.rio_volume": "Rio volume",
  "audio.sfx_volume": "Effects volume",
  "audio.system_volume": "System volume",
  "ptt.enabled": "PTT enabled",
  "ptt.bindings": "Global PTT bindings",
};

export function applicationFieldLabel(key: string): string | undefined {
  if (fieldLabels[key]) return fieldLabels[key];
  const match =
    /^(ptt\.bindings|bindings)\.(TX[1-4])(?:\.(device_name|device_uuid|button_code|display_name))?$/.exec(
      key,
    );
  if (!match) return undefined;
  const fields: Record<string, string> = {
    device_name: "device name",
    device_uuid: "backend identity",
    button_code: "button code",
    display_name: "display name",
  };
  return `${match[1] === "ptt.bindings" ? "Global" : "Aircraft"} ${match[2]}${match[3] ? ` ${fields[match[3]]}` : " binding"}`;
}

/** Passive runtime-settings presentation. The connected owner supplies every effect. */
export interface RuntimeSettingsViewProps {
  title: string;
  pendingLabels?: string[];
  available: boolean;
  defaults: boolean | null;
  draft: Settings | null;
  baseline?: Settings;
  error: string | null;
  applicationUnavailable: boolean;
  result: ConfigurationCommit | null;
  busy: boolean;
  reloadRequired: boolean;
  onReload: () => void;
  onSave: () => void;
  onChange: (value: Settings) => void;
  temporaryActions?: ReactNode;
  microphoneAction?: ReactNode;
  sampleAction?: ReactNode;
  rawVolumes?: RawVolumes;
  onVolumeChange?: (field: VolumeField, raw: string) => void;
  inputChoices?: SettingsChoice[];
  outputChoices?: SettingsChoice[];
  onRefreshDevices?: () => void;
  deviceStatus?: string;
  deviceChoicesCurrent?: () => boolean;
  rawButtons?: RawButtons;
  onButtonChange?: (slot: PttTxSlot, raw: string) => void;
  dirty?: boolean;
}

export function RuntimeSettingsView({
  title,
  available,
  defaults,
  draft,
  baseline,
  error,
  applicationUnavailable,
  result,
  busy,
  reloadRequired,
  onReload,
  onSave,
  onChange,
  temporaryActions,
  microphoneAction,
  sampleAction,
  rawVolumes,
  onVolumeChange,
  inputChoices = [],
  outputChoices = [],
  onRefreshDevices,
  deviceStatus,
  deviceChoicesCurrent,
  rawButtons = {},
  onButtonChange,
  dirty,
  pendingLabels,
}: RuntimeSettingsViewProps) {
  const navigation = useSettingsNavigation();
  const section = navigation?.section;
  const audio = !section || section === "Audio";
  const ptt = !section || section === "Push-to-talk";
  const runtime = !section || section === "Runtime";
  const volumes = draft ? (rawVolumes ?? volumeDraft(draft.audio)) : null;
  const invalidVolumes =
    volumes &&
    Object.values(volumes).some((value) => parseVolume(value) === null);
  return (
    <section
      className="panel"
      aria-label={title}
      id="settings-audio"
      tabIndex={-1}
    >
      <h3>
        {audio
          ? "Audio devices and volume"
          : ptt
            ? "Global bindings"
            : "Runtime preferences"}
      </h3>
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
      <div hidden={!audio}>
        {draft && (
          <AudioDeviceSelect
            label="audio.input_device"
            value={draft.audio.input_device}
            entries={inputChoices}
            disabled={busy || reloadRequired}
            isCurrent={deviceChoicesCurrent}
            onChange={(input_device) =>
              onChange({ ...draft, audio: { ...draft.audio, input_device } })
            }
          />
        )}
        <div id="settings-microphone-test" tabIndex={-1}>
          {microphoneAction}
        </div>
        {draft && (
          <AudioDeviceSelect
            label="audio.output_device"
            value={draft.audio.output_device}
            entries={outputChoices}
            disabled={busy || reloadRequired}
            isCurrent={deviceChoicesCurrent}
            onChange={(output_device) =>
              onChange({ ...draft, audio: { ...draft.audio, output_device } })
            }
          />
        )}
        <div id="settings-playback" tabIndex={-1}>
          {sampleAction}
        </div>
      </div>
      {draft && volumes && (
        <>
          {audio && (
            <>
              {dirty !== undefined && (
                <p>{dirty ? "Unsaved changes." : "No unsaved changes."}</p>
              )}
              {deviceStatus && <p role="status">{deviceStatus}</p>}
              {onRefreshDevices && (
                <button type="button" onClick={onRefreshDevices}>
                  Refresh saved devices
                </button>
              )}
              <p>
                Input and output devices and volumes require restart. Rio,
                effects and system volumes apply live when available.
              </p>
              <AudioVolumes
                raw={volumes}
                disabled={busy || reloadRequired}
                onChange={(field, raw) => {
                  if (onVolumeChange) return onVolumeChange(field, raw);
                  const value = parseVolume(raw);
                  if (value !== null)
                    onChange({
                      ...draft,
                      audio: { ...draft.audio, [field]: value },
                    });
                }}
              />
            </>
          )}
          {ptt && (
            <fieldset
              id="settings-global-ptt"
              tabIndex={-1}
              disabled={busy || reloadRequired}
            >
              <legend>Global PTT</legend>
              <p>
                Global bindings apply without aircraft context. The saved
                enabled setting is not a flight kill switch.
              </p>
              <label>
                PTT enabled{" "}
                <input
                  type="checkbox"
                  checked={draft.ptt.enabled}
                  onChange={(event) =>
                    onChange({
                      ...draft,
                      ptt: { ...draft.ptt, enabled: event.target.checked },
                    })
                  }
                />
              </label>
              <PttFields
                value={draft.ptt.bindings}
                path="ptt.bindings"
                disabled={busy || reloadRequired}
                rawButtons={rawButtons}
                onButtonChange={onButtonChange}
                onChange={(bindings) =>
                  onChange({ ...draft, ptt: { ...draft.ptt, bindings } })
                }
              />
              {!validBindings(draft.ptt.bindings) && (
                <p role="alert">Complete each assigned global binding.</p>
              )}
            </fieldset>
          )}
          <details hidden={!runtime} className="settings-disclosure">
            <summary>Other runtime settings</summary>
            <FieldEditor
              baseline={baseline as unknown as Json | undefined}
              value={
                Object.fromEntries(
                  Object.entries(draft).filter(
                    ([key]) =>
                      key !== "audio" &&
                      key !== "ptt" &&
                      !(navigation?.ProviderControls && key === "xai"),
                  ),
                ) as unknown as Json
              }
              path=""
              disabled={busy || reloadRequired}
              onChange={(next) => {
                const value = next as unknown as Settings;
                onChange({
                  ...draft,
                  ...value,
                  audio: draft.audio,
                  ptt: draft.ptt,
                });
              }}
            />
          </details>
        </>
      )}
      <div hidden={!runtime}>{temporaryActions}</div>
      {section && (
        <div className="settings-save-scope">
          <p>Shared save includes audio, global PTT and runtime preferences.</p>
          <p role="status">
            {pendingLabels?.length
              ? `Save will commit: ${pendingLabels.join(", ")}.`
              : "No pending shared settings changes."}
          </p>
          {(invalidVolumes ||
            (draft &&
              (!validBindings(draft.ptt.bindings) ||
                !validButtons(draft.ptt.bindings, rawButtons)))) && (
            <p role="alert">
              {invalidVolumes
                ? "Check the volume entries in Audio before saving."
                : "Complete the global binding in Push-to-talk before saving."}
            </p>
          )}
        </div>
      )}
      <button
        type="button"
        disabled={
          busy ||
          !available ||
          !draft ||
          reloadRequired ||
          !!invalidVolumes ||
          !validBindings(draft.ptt.bindings) ||
          !validButtons(draft.ptt.bindings, rawButtons)
        }
        onClick={onSave}
      >
        {section ? "Save shared settings" : `Save ${title}`}
      </button>
      {result?.status === "committed" && (
        <div role="status">
          <p>Saved. {result.application.replace(/_/g, " ")}</p>
          <p>Saved revision: {result.revision}</p>
          {result.fields.map((field) => (
            <p key={field.key}>
              {applicationFieldLabel(field.key) && (
                <>
                  <span>{applicationFieldLabel(field.key)}</span>
                  {" — "}
                </>
              )}
              <span>
                {field.key}: {field.application.replace(/_/g, " ")}
              </span>
            </p>
          ))}
          {!dirty &&
            (result.application === "apply_failed" ||
              result.fields.some(
                (field) => field.application === "apply_failed",
              )) && (
              <button
                type="button"
                disabled={busy || reloadRequired}
                onClick={onSave}
              >
                Retry application
              </button>
            )}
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
