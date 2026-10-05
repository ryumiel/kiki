import { expect, it, vi } from "vitest";
import { gateLegacyCloudStart, selectCloudSource } from "./native-source";

it("keeps legacy default and accepts only explicit native client selection", () => {
  expect(selectCloudSource(undefined)).toBe("legacy");
  expect(selectCloudSource("legacy")).toBe("legacy");
  expect(selectCloudSource("native_client")).toBe("native_client");
  expect(() => selectCloudSource("other")).toThrow(/RIO_CLOUD_SOURCE/);
});

it("admits only the selected legacy ingress when both contenders could submit", () => {
  const nativeLegacySubmit = vi.fn(() => true);
  const selectedLegacySubmit = vi.fn(() => true);
  expect(
    gateLegacyCloudStart(
      selectCloudSource("native_client"),
      nativeLegacySubmit,
    ),
  ).toBe(false);
  expect(
    gateLegacyCloudStart(selectCloudSource(undefined), selectedLegacySubmit),
  ).toBe(true);
  expect(nativeLegacySubmit).not.toHaveBeenCalled();
  expect(selectedLegacySubmit).toHaveBeenCalledTimes(1);
});
