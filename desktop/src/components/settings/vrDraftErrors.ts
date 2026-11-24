import type { VrSettingsCompat } from "../../contracts/VrSettingsCompat";

// Mirror the editable VR constraints in configuration.rs before sending the shared draft.
export function vrDraftErrors(
  vr: VrSettingsCompat,
  baseline?: VrSettingsCompat,
) {
  const errors: { path: string; requirement: string; blocksSave: boolean }[] =
    [];
  function reject(path: string, requirement: string, blocksSave = true) {
    errors.push({ path: `vr.${path}`, requirement, blocksSave });
  }
  function number(
    path: string,
    value: number,
    min: number,
    max: number,
    whole = false,
  ) {
    if (
      !Number.isFinite(value) ||
      value < min ||
      value > max ||
      (whole && !Number.isInteger(value))
    ) {
      reject(
        path,
        `Enter ${whole ? "a whole number" : "a value"} from ${min} to ${max}.`,
      );
    }
  }
  function choice(path: string, value: string, options: string[]) {
    if (!options.includes(value))
      reject(path, `Choose one of ${options.join(", ")}.`);
  }
  number("safe_zone_deg", vr.safe_zone_deg, 0, 20);
  number("cylinder_radius_m", vr.cylinder_radius_m, 0.5, 3.5);
  // Native snapshots can carry the widened f32 spelling of either endpoint.
  const offset = vr.cylinder_vertical_offset_m;
  if (Math.abs(offset) !== Math.fround(1.2))
    number("cylinder_vertical_offset_m", offset, -1.2, 1.2);
  choice("theme_preset", vr.theme_preset, [
    "dark",
    "cockpit",
    "high-contrast",
    "high_contrast",
  ]);
  choice("accessibility.font_size_preset", vr.accessibility.font_size_preset, [
    "glance",
    "readable",
    "fine",
    "custom",
  ]);
  number("earcons.volume", vr.earcons.volume, 0, 1);
  const style = vr.style_overrides;
  for (const field of ["bg_color", "text_color", "border_color"] as const) {
    const value = style[field];
    if (
      value !== null &&
      !/^#?(?:[0-9a-f]{3}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(value)
    ) {
      const unchanged = value === baseline?.style_overrides[field];
      const guidance =
        "Enter 3, 6, or 8 hexadecimal digits with an optional #, or clear the field.";
      reject(
        `style_overrides.${field}`,
        unchanged ? `Saved value cannot be previewed. ${guidance}` : guidance,
        !unchanged,
      );
    }
  }
  if (style.opacity !== null)
    number("style_overrides.opacity", style.opacity, 0, 1);
  for (const field of [
    "subtitle_font_size",
    "comms_font_size",
    "checklist_font_size",
    "padding_px",
  ] as const) {
    const value = style[field];
    if (value !== null && (value < 0 || !Number.isFinite(Math.fround(value)))) {
      reject(
        `style_overrides.${field}`,
        "Enter a finite nonnegative size or leave it blank.",
      );
    }
  }
  for (const widget of ["subtitle", "comms_card", "checklist"] as const) {
    const zone = vr[widget];
    const anchors = [
      "top-left",
      "top-center",
      "top-right",
      "middle-left",
      "center",
      "middle-right",
      "bottom-left",
      "bottom-center",
      "bottom-right",
    ];
    choice(`${widget}.anchor`, zone.anchor, anchors);
    number(`${widget}.max_stack`, zone.max_stack, 1, 8, true);
    number(`${widget}.slice_count`, zone.slice_count, 1, 64, true);
    number(`${widget}.dismiss_ms`, zone.dismiss_ms, 0, 60000, true);
    for (const field of ["width_m", "depth_m"] as const) {
      const value = Math.fround(zone[field]);
      if (!Number.isFinite(value) || value <= 0)
        reject(`${widget}.${field}`, "Enter a positive finite size.");
    }
  }
  return errors;
}
