import { useId } from "react";
import type { AudioSettings } from "../../contracts/AudioSettings";

export const volumeFields = [
  "input_volume",
  "output_volume",
  "rio_volume",
  "sfx_volume",
  "system_volume",
] as const;
export type VolumeField = (typeof volumeFields)[number];
export type RawVolumes = Record<VolumeField, string>;
const labels: Record<VolumeField, string> = {
  input_volume: "Input volume",
  output_volume: "Output volume",
  rio_volume: "Rio volume",
  sfx_volume: "Effects volume",
  system_volume: "System volume",
};

export function volumeDraft(audio: AudioSettings): RawVolumes {
  return Object.fromEntries(
    volumeFields.map((field) => {
      const [coefficient, exponent = "0"] = String(audio[field]).split("e");
      return [field, String(Number(`${coefficient}e${Number(exponent) + 2}`))];
    }),
  ) as RawVolumes;
}

export function parseVolume(raw: string): number | null {
  if (!/^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?$/.test(raw.trim()))
    return null;
  const value = Number(raw);
  return Number.isFinite(value) && value >= 0 && value <= 100
    ? value / 100
    : null;
}

export function AudioVolumes({
  raw,
  disabled,
  onChange,
}: {
  raw: RawVolumes;
  disabled: boolean;
  onChange: (field: VolumeField, raw: string) => void;
}) {
  const id = useId();
  return (
    <fieldset className="settings-form-fields" disabled={disabled}>
      <legend>Volume (%)</legend>
      {volumeFields.map((field) => (
        <label key={field}>
          {labels[field]}
          <input
            aria-label={`audio.${field}`}
            type="text"
            inputMode="decimal"
            value={raw[field]}
            aria-invalid={parseVolume(raw[field]) === null}
            aria-describedby={
              parseVolume(raw[field]) === null
                ? `${id}-${field}-error`
                : undefined
            }
            onChange={(event) => onChange(field, event.target.value)}
          />
          {parseVolume(raw[field]) === null && (
            <span id={`${id}-${field}-error`} role="alert">
              Enter a percentage from 0 to 100.
            </span>
          )}
        </label>
      ))}
    </fieldset>
  );
}
