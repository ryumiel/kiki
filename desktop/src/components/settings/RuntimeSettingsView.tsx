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
import {
  FieldEditor,
  type Json,
  type OptionalNumberInputs,
} from "./FieldEditor";
import { PttFields, type RawButtons, validButtons } from "./PttFields";
import {
  type SettingsSection,
  useSettingsNavigation,
} from "./SettingsNavigation";

import type { vrDraftErrors } from "./vrDraftErrors";

const sharedPanels: Partial<
  Record<SettingsSection, { title: string; fields: (keyof Settings)[] }>
> = {
  "Audio & speech": {
    title: "Audio devices, volume and recognition",
    fields: [
      "speech_session_timeout_secs",
      "speech_recognition_confidence_threshold",
    ],
  },
  "Push-to-talk": { title: "Global bindings", fields: [] },
  "DCS World": { title: "DCS folders", fields: ["dcs"] },
  "VR overlay": { title: "Overlay preferences", fields: ["vr"] },
  "Services & startup": { title: "Service startup", fields: ["services"] },
};

const fieldLabels: Record<string, string> = {
  dcs: "DCS folders",
  services: "Service startup",
  vr: "Overlay preferences",
  speech_session_timeout_secs: "Speech session timeout (seconds)",
  speech_recognition_confidence_threshold:
    "Recognition confidence threshold (0–1)",
  "dcs.auto_detect": "Detect DCS folders automatically",
  "dcs.install_path": "DCS installation folder",
  "dcs.saved_games_path": "DCS Saved Games folder",
  "services.auto_start": "Start services when Kiki opens",
  "services.start_on_boot": "Start services on system boot",
  "vr.safe_zone_deg": "Horizontal safe zone (degrees)",
  "vr.cylinder_radius_m": "Overlay distance (metres)",
  "vr.cylinder_vertical_offset_m": "Overlay vertical offset (metres)",
  "vr.theme_preset": "Overlay theme",
  "vr.dnd_phases": "Quiet flight phases",
  "vr.accessibility.font_size_preset": "Accessible font size preset",
  "vr.accessibility.shape_coding": "Use shape coding",
  "vr.earcons.enabled": "Enable overlay sound cues",
  "vr.earcons.volume": "Sound cue volume (0–1)",
  "vr.style_overrides.subtitle_font_size": "Subtitle font size (pixels)",
  "vr.style_overrides.comms_font_size":
    "Communications card font size (pixels)",
  "vr.style_overrides.checklist_font_size": "Checklist font size (pixels)",
  "vr.style_overrides": "Appearance overrides",
  "vr.earcons": "Sound cues",
  "vr.comms_card": "Communications card",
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
  if (key.startsWith("vr.")) {
    const words = (part: string) => part.replace(/_/g, " ");
    const [, group, field] = key.split(".");
    const object = fieldLabels[`vr.${group}`] ?? words(group);
    if (!field) return object;
    const quantities: Record<string, string> = {
      width_m: "width (metres)",
      depth_m: "height (metres)",
      dismiss_ms: "auto-dismiss delay (milliseconds)",
      max_stack: "maximum stacked widgets",
      slice_count: "curve slices",
      padding_px: "padding (pixels)",
      opacity: "opacity (0–1)",
      bg_color: "background color",
    };
    return `${object} ${quantities[field] ?? words(field)}`;
  }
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
  optionalNumbers?: OptionalNumberInputs;
  vrErrors?: ReturnType<typeof vrDraftErrors>;
  invalidOverridePaths?: string[];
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
  optionalNumbers,
  vrErrors = [],
  invalidOverridePaths = [],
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
  const audio = !section || section === "Audio & speech";
  const ptt = !section || section === "Push-to-talk";
  const panel = section && sharedPanels[section];
  const fields = panel?.fields ?? [];
  const showLegacyProvider =
    section === "Services & startup" && !navigation?.ProviderControls;
  const invalidSpeech =
    draft &&
    (!Number.isInteger(draft.speech_session_timeout_secs) ||
      draft.speech_session_timeout_secs < 5 ||
      draft.speech_session_timeout_secs > 120 ||
      !Number.isFinite(draft.speech_recognition_confidence_threshold) ||
      draft.speech_recognition_confidence_threshold < 0 ||
      draft.speech_recognition_confidence_threshold > 1);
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
      <h3>{panel?.title ?? "Audio devices and volume"}</h3>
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
          {(showLegacyProvider ? [...fields, "xai" as const] : fields).map(
            (key) => (
              <FieldEditor
                key={key}
                value={draft[key] as unknown as Json}
                baseline={baseline?.[key] as unknown as Json | undefined}
                path={key}
                optionalNumbers={optionalNumbers}
                labelFor={(path) => applicationFieldLabel(path) ?? path}
                disabled={busy || reloadRequired}
                onChange={(value) => onChange({ ...draft, [key]: value })}
              />
            ),
          )}
          {!section && (
            <details className="settings-disclosure">
              <summary>Other runtime settings</summary>
              <FieldEditor
                baseline={baseline as unknown as Json | undefined}
                value={
                  Object.fromEntries(
                    Object.entries(draft).filter(
                      ([key]) => key !== "audio" && key !== "ptt",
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
          )}
        </>
      )}
      <div hidden={!!section && section !== "VR overlay"}>
        {temporaryActions}
      </div>
      {section && (
        <div className="settings-save-scope">
          <p>Shared Save includes pending changes across Settings sections.</p>
          <p role="status">
            {pendingLabels?.length
              ? `Save will commit: ${pendingLabels.join(", ")}.`
              : "No pending shared settings changes."}
          </p>
          {invalidOverridePaths.map((path) => (
            <p key={path} role="alert">
              VR overlay — {applicationFieldLabel(path)}. Enter a number or
              clear the field.
            </p>
          ))}
          {vrErrors.map(({ path, requirement }) => (
            <p key={path} role="alert">
              VR overlay — {applicationFieldLabel(path)}. {requirement}
            </p>
          ))}
          {invalidSpeech && (
            <p role="alert">
              Check Audio &amp; speech. Speech timeout must be 5–120 whole
              seconds and recognition confidence must be 0–1.
            </p>
          )}
          {(invalidVolumes ||
            (draft &&
              (!validBindings(draft.ptt.bindings) ||
                !validButtons(draft.ptt.bindings, rawButtons)))) && (
            <p role="alert">
              {invalidVolumes
                ? "Check the volume entries in Audio & speech before saving."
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
          invalidOverridePaths.length > 0 ||
          vrErrors.some((error) => error.blocksSave) ||
          (!!section && !!invalidSpeech) ||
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
