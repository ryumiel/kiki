import { describe, expect, it } from "vitest";
import {
  buildSections,
  formatSectionTitle,
  formatValue,
} from "../lib/state-viewer-utils";

describe("formatSectionTitle", () => {
  it("converts snake_case to Title Case", () => {
    expect(formatSectionTitle("power_state")).toBe("Power State");
  });

  it("converts camelCase to spaced words", () => {
    const result = formatSectionTitle("dcs_bios");
    expect(result).toMatch(/Dcs\s+Bios/i);
  });

  it("handles single word", () => {
    expect(formatSectionTitle("snapshot")).toBe("Snapshot");
  });
});

describe("buildSections", () => {
  it("returns empty array for empty object", () => {
    expect(buildSections({})).toEqual([]);
  });

  it("returns empty array for null", () => {
    expect(buildSections(null)).toEqual([]);
  });

  it("builds sections from object keys", () => {
    const result = buildSections({ version: "1.0", status: { dcs_bios: {} } });
    expect(result).toHaveLength(2);
    expect(result[0].key).toBe("version");
    expect(result[1].key).toBe("status");
  });

  it("handles absent optional fields gracefully (comms missing)", () => {
    const result = buildSections({ version: "1.0", engine: null });
    expect(result).toHaveLength(2);
    expect(result.find((s) => s.key === "comms")).toBeUndefined();
  });

  it("handles unexpected new keys dynamically", () => {
    const result = buildSections({ newField: 42, anotherNew: "hello" });
    expect(result).toHaveLength(2);
    expect(result[0].key).toBe("newField");
    expect(result[0].title).toBe("New Field");
  });
});

describe("formatValue", () => {
  it("formats null as dash", () => {
    expect(formatValue(null)).toBe("—");
  });
  it("formats true as 'true'", () => {
    expect(formatValue(true)).toBe("true");
  });
  it("formats numbers as locale string", () => {
    expect(formatValue(42)).toBe((42).toLocaleString());
  });
  it("formats strings as-is", () => {
    expect(formatValue("hello")).toBe("hello");
  });
});
