import type { AudioDeviceSelection } from "../../contracts/AudioDeviceSelection";
import type { SettingsChoice } from "../../contracts/SettingsChoice";

export function AudioDeviceSelect({
  label,
  value,
  entries,
  disabled,
  onChange,
  isCurrent,
}: {
  label: string;
  value: AudioDeviceSelection | null;
  entries: SettingsChoice[];
  disabled: boolean;
  onChange: (value: AudioDeviceSelection | null) => void;
  isCurrent?: () => boolean;
}) {
  const displayLabel =
    label === "audio.input_device"
      ? "Integration input device"
      : "Integration output device";
  const mapped = entries.filter((entry) => {
    const choice = entry.saved_selection;
    return typeof value === "string"
      ? choice?.status === "name" && choice.name === value
      : value !== null &&
          choice?.status === "windows_endpoint" &&
          choice.endpoint_id === value.wasapi_endpoint_id;
  });
  const selected =
    value === null
      ? "default"
      : mapped.length === 1
        ? `choice:${mapped[0].id}`
        : "retained";
  const counts = new Map<string, number>();
  for (const entry of entries)
    counts.set(entry.label, (counts.get(entry.label) ?? 0) + 1);
  const seen = new Map<string, number>();
  return (
    <label className="settings-device-field">
      {displayLabel}
      <select
        aria-label={displayLabel}
        value={selected}
        disabled={disabled}
        onChange={(event) => {
          if (isCurrent && !isCurrent()) return;
          if (event.target.value === "default") return onChange(null);
          const entry = entries.find(
            (candidate) => `choice:${candidate.id}` === event.target.value,
          );
          const choice = entry?.saved_selection;
          if (choice?.status === "name") onChange(choice.name);
          if (
            choice?.status === "windows_endpoint" &&
            entry?.availability !== "unavailable"
          )
            onChange({ wasapi_endpoint_id: choice.endpoint_id });
        }}
      >
        <option value="default">System default</option>
        {selected === "retained" && (
          <option value="retained" disabled>
            {typeof value === "object"
              ? "Saved Windows device unavailable"
              : `Retained: ${value === "" ? "(empty name)" : value}`}
          </option>
        )}
        {entries.map((entry) => {
          const count = counts.get(entry.label) ?? 1;
          const ordinal = (seen.get(entry.label) ?? 0) + 1;
          seen.set(entry.label, ordinal);
          const choice = entry.saved_selection;
          const selectable =
            choice?.status === "name" ||
            (choice?.status === "windows_endpoint" &&
              entry.availability !== "unavailable");
          const duplicate =
            count > 1 && choice?.status === "windows_endpoint"
              ? ` (${ordinal} of ${count}, …${choice.endpoint_id.slice(-12)})`
              : count > 1
                ? ` (${ordinal} of ${count})`
                : "";
          return (
            <option
              key={entry.id}
              value={`choice:${entry.id}`}
              disabled={!selectable}
            >
              {entry.label}
              {duplicate}
              {entry.is_default ? " · Default" : ""}
              {entry.availability !== "available"
                ? ` · ${entry.availability.replace(/_/g, " ")}`
                : ""}
              {!selectable ? " · Cannot save this device" : ""}
            </option>
          );
        })}
      </select>
    </label>
  );
}
