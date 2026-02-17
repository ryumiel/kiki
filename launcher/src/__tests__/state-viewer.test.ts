import { describe, it, expect } from "vitest";
import {
  formatSectionTitle,
  buildSections,
} from "../lib/state-viewer-utils";

describe("formatSectionTitle", () => {
  it("converts snake_case to Title Case", () => {
    expect(formatSectionTitle("power_state")).toBe("Power State");
  });

  it("converts camelCase to spaced words", () => {
    const result = formatSectionTitle("dcsBios");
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
    const result = buildSections({ version: "1.0", status: { dcsBios: {} } });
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
