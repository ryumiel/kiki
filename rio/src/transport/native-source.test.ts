import { expect, it } from "vitest";
import { selectCloudSource } from "./native-source";

it("keeps legacy default and accepts only explicit native client selection", () => {
  expect(selectCloudSource(undefined)).toBe("legacy");
  expect(selectCloudSource("legacy")).toBe("legacy");
  expect(selectCloudSource("native_client")).toBe("native_client");
  expect(() => selectCloudSource("other")).toThrow(/RIO_CLOUD_SOURCE/);
});
