import { useId } from "react";
import type { PttBindingConfig } from "../../contracts/PttBindingConfig";
import type { PttTxSlot } from "../../contracts/PttTxSlot";

type Bindings = Partial<Record<PttTxSlot, PttBindingConfig>>;
export type RawButtons = Partial<Record<PttTxSlot, string>>;
const slots: PttTxSlot[] = ["TX1", "TX2", "TX3", "TX4"];
export function parseButton(raw: string): number | null {
  if (!/^\d+$/.test(raw)) return null;
  const value = Number(raw);
  return Number.isSafeInteger(value) && value <= 4294967295 ? value : null;
}
export function buttonDraft(bindings: Bindings): RawButtons {
  return Object.fromEntries(
    Object.entries(bindings).map(([slot, binding]) => [
      slot,
      String(binding.button_code),
    ]),
  );
}
export function validButtons(bindings: Bindings, raw: RawButtons): boolean {
  return slots.every(
    (slot) =>
      !bindings[slot] ||
      parseButton(raw[slot] ?? String(bindings[slot].button_code)) !== null,
  );
}

export function PttFields({
  value,
  path,
  disabled,
  onChange,
  rawButtons,
  onButtonChange,
}: {
  value: Bindings;
  path: string;
  disabled: boolean;
  onChange: (value: Bindings) => void;
  rawButtons?: RawButtons;
  onButtonChange?: (slot: PttTxSlot, raw: string) => void;
}) {
  const id = useId();
  return (
    <fieldset disabled={disabled}>
      <legend>{path}</legend>
      {slots.map((slot) => {
        const context = path === "ptt.bindings" ? "Global" : "Aircraft";
        const binding = value[slot];
        const bytes = (text: string) => new TextEncoder().encode(text).length;
        const nameInvalid =
          !!binding &&
          (bytes(binding.device_name) === 0 ||
            bytes(binding.device_name) > 256);
        const uuidInvalid =
          !!binding &&
          binding.device_uuid !== null &&
          bytes(binding.device_uuid) > 128;
        const displayInvalid = !!binding && bytes(binding.display_name) > 256;
        const buttonInvalid =
          !!binding &&
          parseButton(rawButtons?.[slot] ?? String(binding.button_code)) ===
            null;
        const errorId = (field: string) => `${id}-${slot}-${field}-error`;
        const update = (patch: Partial<PttBindingConfig>) => {
          if (binding) onChange({ ...value, [slot]: { ...binding, ...patch } });
        };
        return (
          <fieldset
            className="settings-form-fields settings-ptt-slot"
            key={slot}
          >
            <legend>{slot}</legend>
            <label>
              Assigned{" "}
              <input
                aria-label={`${context} ${slot} assigned`}
                type="checkbox"
                checked={!!binding}
                onChange={(event) => {
                  const next = { ...value };
                  if (event.target.checked)
                    next[slot] = {
                      device_name: "",
                      device_uuid: null,
                      button_code: 0,
                      display_name: "",
                    };
                  else delete next[slot];
                  onChange(next);
                  if (event.target.checked) onButtonChange?.(slot, "0");
                }}
              />
            </label>
            {binding && (
              <>
                <label>
                  Device name{" "}
                  <input
                    aria-label={`${context} ${slot} device name`}
                    aria-invalid={nameInvalid}
                    aria-describedby={nameInvalid ? errorId("name") : undefined}
                    value={binding.device_name}
                    onChange={(event) =>
                      update({ device_name: event.target.value })
                    }
                  />
                  {nameInvalid && (
                    <span id={errorId("name")}>Enter 1–256 UTF-8 bytes.</span>
                  )}
                </label>
                <label>
                  Backend identity present{" "}
                  <input
                    aria-label={`${context} ${slot} backend identity present`}
                    type="checkbox"
                    checked={binding.device_uuid !== null}
                    onChange={(event) =>
                      update({ device_uuid: event.target.checked ? "" : null })
                    }
                  />
                </label>
                <label>
                  Backend identity{" "}
                  <input
                    aria-label={`${context} ${slot} backend identity`}
                    aria-invalid={uuidInvalid}
                    aria-describedby={uuidInvalid ? errorId("uuid") : undefined}
                    value={binding.device_uuid ?? ""}
                    disabled={binding.device_uuid === null}
                    onChange={(event) =>
                      update({ device_uuid: event.target.value })
                    }
                  />
                  {uuidInvalid && (
                    <span id={errorId("uuid")}>
                      Use at most 128 UTF-8 bytes.
                    </span>
                  )}
                </label>
                <label>
                  Button code{" "}
                  <input
                    aria-label={`${context} ${slot} button code`}
                    aria-invalid={buttonInvalid}
                    aria-describedby={
                      buttonInvalid ? errorId("button") : undefined
                    }
                    type="text"
                    inputMode="numeric"
                    value={rawButtons?.[slot] ?? String(binding.button_code)}
                    onChange={(event) => {
                      if (onButtonChange)
                        return onButtonChange(slot, event.target.value);
                      const button_code = parseButton(event.target.value);
                      if (button_code !== null) update({ button_code });
                    }}
                  />
                  {buttonInvalid && (
                    <span id={errorId("button")}>
                      Enter a whole number from 0 to 4294967295.
                    </span>
                  )}
                </label>
                <label>
                  Display name{" "}
                  <input
                    aria-label={`${context} ${slot} display name`}
                    aria-invalid={displayInvalid}
                    aria-describedby={
                      displayInvalid ? errorId("display") : undefined
                    }
                    value={binding.display_name}
                    onChange={(event) =>
                      update({ display_name: event.target.value })
                    }
                  />
                  {displayInvalid && (
                    <span id={errorId("display")}>
                      Use at most 256 UTF-8 bytes.
                    </span>
                  )}
                </label>
              </>
            )}
          </fieldset>
        );
      })}
    </fieldset>
  );
}
