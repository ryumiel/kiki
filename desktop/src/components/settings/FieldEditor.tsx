import { useId, useRef } from "react";

export type Json =
  | string
  | number
  | boolean
  | null
  | Json[]
  | { [key: string]: Json };

export function FieldEditor({
  value,
  baseline,
  path,
  onChange,
  disabled,
  labelFor,
}: {
  value: Json;
  baseline?: Json;
  path: string;
  onChange: (value: Json) => void;
  disabled: boolean;
  labelFor?: (path: string) => string;
}) {
  const id = useId();
  const label = labelFor?.(path) ?? path;
  const baselineFields =
    baseline && typeof baseline === "object" && !Array.isArray(baseline)
      ? baseline
      : undefined;
  // The saved value retains the type when a cleared draft is remounted.
  const numeric = useRef(
    typeof baseline === "number" ||
      typeof value === "number" ||
      (value === null &&
        path.includes("style_overrides.") &&
        !path.endsWith("_color")),
  ).current;
  // These rendered DTO fields are String, while other text fields are nullable.
  // Use the owning type's nullability even when an optional value is populated.
  const nullableText =
    !/(?:^|\.)bindings\.TX[1-4]\.(?:device_name|display_name)$/.test(path) &&
    ![
      "xai.reasoning_effort",
      "vr.theme_preset",
      "vr.accessibility.font_size_preset",
      "vr.subtitle.anchor",
      "vr.comms_card.anchor",
      "vr.checklist.anchor",
    ].includes(path);
  if (
    path.endsWith("bindings") &&
    value !== null &&
    typeof value === "object" &&
    !Array.isArray(value)
  ) {
    return (
      <fieldset disabled={disabled}>
        <legend>{label}</legend>
        {["TX1", "TX2", "TX3", "TX4"].map((slot) => (
          <div key={slot}>
            <label>
              {slot}
              <input
                aria-label={`${path}.${slot}.enabled`}
                type="checkbox"
                checked={slot in value}
                onChange={(e) => {
                  const next = { ...value };
                  if (e.target.checked)
                    next[slot] = {
                      device_uuid: null,
                      device_name: "",
                      button_code: 0,
                      display_name: "",
                    };
                  else delete next[slot];
                  onChange(next);
                }}
              />
            </label>
            {value[slot] && (
              <FieldEditor
                labelFor={labelFor}
                value={value[slot]}
                baseline={baselineFields?.[slot]}
                path={`${path}.${slot}`}
                disabled={disabled}
                onChange={(next) => onChange({ ...value, [slot]: next })}
              />
            )}
          </div>
        ))}
      </fieldset>
    );
  }
  if (value !== null && typeof value === "object" && !Array.isArray(value)) {
    return (
      <fieldset disabled={disabled}>
        <legend>{label || "Values"}</legend>
        {Object.entries(value)
          .filter(
            ([key]) =>
              !["version", "settings_folder", "_kiki_configuration"].includes(
                key,
              ),
          )
          .map(([key, child]) => (
            <FieldEditor
              labelFor={labelFor}
              key={key}
              value={child}
              baseline={baselineFields?.[key]}
              path={path ? `${path}.${key}` : key}
              disabled={disabled}
              onChange={(next) => onChange({ ...value, [key]: next })}
            />
          ))}
      </fieldset>
    );
  }
  // Arrays (DND phases) retain their typed members; no JSON editor or implicit coercion.
  if (Array.isArray(value))
    return (
      <fieldset disabled={disabled}>
        <legend>{label}</legend>
        {[
          "Startup",
          "Taxi",
          "Takeoff",
          "Enroute",
          "Bfm",
          "Refuel",
          "Approach",
          "Landing",
          "Shutdown",
        ].map((phase) => (
          <label key={phase}>
            {phase}
            <input
              type="checkbox"
              aria-label={labelFor ? `${label}: ${phase}` : `${path}.${phase}`}
              checked={value.includes(phase)}
              onChange={(e) =>
                onChange(
                  e.target.checked
                    ? [...value, phase]
                    : value.filter((v) => v !== phase),
                )
              }
            />
          </label>
        ))}
      </fieldset>
    );
  return (
    <label
      htmlFor={id}
      style={{ display: "flex", gap: "1rem", margin: "0.5rem 0" }}
    >
      <span>{label}</span>
      {typeof value === "boolean" ? (
        <input
          id={id}
          aria-label={label}
          type="checkbox"
          checked={value}
          disabled={disabled}
          onChange={(e) => onChange(e.target.checked)}
        />
      ) : (
        <input
          id={id}
          aria-label={label}
          type={numeric ? "number" : "text"}
          step="any"
          value={value ?? ""}
          disabled={disabled}
          onChange={(e) =>
            onChange(
              numeric
                ? e.target.value === ""
                  ? null
                  : Number(e.target.value)
                : e.target.value === "" && nullableText
                  ? null
                  : e.target.value,
            )
          }
        />
      )}
    </label>
  );
}
