import type { PttBindingConfig } from "../../contracts/PttBindingConfig";
import type { PttTxSlot } from "../../contracts/PttTxSlot";
import { PttFields, type RawButtons } from "./PttFields";

export function validBindings(
  bindings: Partial<Record<PttTxSlot, PttBindingConfig>>,
): boolean {
  const bytes = (value: string) => new TextEncoder().encode(value).length;
  return Object.values(bindings).every(
    (binding) =>
      binding !== undefined &&
      typeof binding.device_name === "string" &&
      bytes(binding.device_name) > 0 &&
      bytes(binding.device_name) <= 256 &&
      typeof binding.display_name === "string" &&
      bytes(binding.display_name) <= 256 &&
      (binding.device_uuid === null ||
        (typeof binding.device_uuid === "string" &&
          bytes(binding.device_uuid) <= 128)) &&
      Number.isInteger(binding.button_code) &&
      binding.button_code >= 0 &&
      binding.button_code <= 4294967295,
  );
}

export function AircraftPttView({
  aircraft,
  value,
  disabled,
  onChange,
  rawButtons,
  onButtonChange,
}: {
  aircraft: string;
  value: Partial<Record<PttTxSlot, PttBindingConfig>>;
  disabled: boolean;
  onChange: (value: Partial<Record<PttTxSlot, PttBindingConfig>>) => void;
  rawButtons: RawButtons;
  onButtonChange: (slot: PttTxSlot, raw: string) => void;
}) {
  return (
    <div>
      <p>Aircraft: {aircraft}</p>
      <PttFields
        value={value}
        path="bindings"
        disabled={disabled}
        onChange={onChange}
        rawButtons={rawButtons}
        onButtonChange={onButtonChange}
      />
      {!validBindings(value) && (
        <p role="alert">
          Complete each assigned binding with a valid device name and button
          code.
        </p>
      )}
    </div>
  );
}
