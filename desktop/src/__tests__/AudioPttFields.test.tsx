import { expect, it } from "vitest";
import { validBindings } from "../components/settings/AircraftPttView";
import { parseVolume, volumeDraft } from "../components/settings/AudioVolumes";
import { parseButton } from "../components/settings/PttFields";

it.each([
  ["", null],
  ["1e", null],
  ["Infinity", null],
  ["-1", null],
  ["100.01", null],
  ["37.5", 0.375],
  ["0", 0],
  ["100", 1],
])("parses percentage %s as %s", (raw, expected) => {
  expect(parseVolume(raw as string)).toBe(expected);
});

it.each([
  ["", null],
  ["1e", null],
  ["-1", null],
  ["1.5", null],
  ["4294967296", null],
  ["0", 0],
  ["4294967295", 4294967295],
])("parses button %s as %s", (raw, expected) => {
  expect(parseButton(raw as string)).toBe(expected);
});

it("validates native UTF-8 limits and preserves nullable versus empty identity", () => {
  const binding = {
    device_name: "é".repeat(128),
    device_uuid: "",
    button_code: 4294967295,
    display_name: "",
  };
  expect(validBindings({ TX1: binding })).toBe(true);
  expect(validBindings({ TX1: { ...binding, device_uuid: null } })).toBe(true);
  expect(
    validBindings({ TX1: { ...binding, device_name: "é".repeat(129) } }),
  ).toBe(false);
  expect(validBindings({ TX1: { ...binding, device_name: "" } })).toBe(false);
  expect(
    validBindings({ TX1: { ...binding, device_uuid: "é".repeat(65) } }),
  ).toBe(false);
  expect(
    validBindings({ TX1: { ...binding, display_name: "é".repeat(129) } }),
  ).toBe(false);
});

it("shows a fractional volume without binary multiplication noise", () => {
  const audio = {
    input_device: null,
    output_device: null,
    input_volume: 0.29,
    output_volume: 1,
    rio_volume: 1,
    sfx_volume: 1,
    system_volume: 1,
  };
  expect(volumeDraft(audio).input_volume).toBe("29");
});
