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
  value: string | null;
  entries: SettingsChoice[];
  disabled: boolean;
  onChange: (value: string | null) => void;
  isCurrent?: () => boolean;
}) {
  const displayLabel =
    label === "audio.input_device"
      ? "Integration input device"
      : "Integration output device";
  const mapped = entries.filter(
    (entry) =>
      entry.saved_selection?.status === "name" &&
      entry.saved_selection.name === value,
  );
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
          if (entry?.saved_selection?.status === "name")
            onChange(entry.saved_selection.name);
        }}
      >
        <option value="default">System default</option>
        {selected === "retained" && (
          <option value="retained" disabled>
            Retained: {value === "" ? "(empty name)" : value}
          </option>
        )}
        {entries.map((entry) => {
          const count = counts.get(entry.label) ?? 1;
          const ordinal = (seen.get(entry.label) ?? 0) + 1;
          seen.set(entry.label, ordinal);
          return (
            <option
              key={entry.id}
              value={`choice:${entry.id}`}
              disabled={entry.saved_selection?.status !== "name"}
            >
              {entry.label}
              {count > 1 ? ` (${ordinal} of ${count})` : ""}
              {entry.is_default ? " · Default" : ""}
              {entry.availability !== "available"
                ? ` · ${entry.availability.replace(/_/g, " ")}`
                : ""}
              {entry.saved_selection?.status !== "name"
                ? " · Cannot save this device"
                : ""}
            </option>
          );
        })}
      </select>
    </label>
  );
}
