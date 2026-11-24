import { defineConfig } from "vitest/config";

if (process.platform !== "win32") {
  throw new Error("Windows listener integration requires Windows");
}

export default defineConfig({
  test: {
    include: ["e2e/windows-listeners.integration.ts"],
    environment: "node",
    testTimeout: 60000,
  },
});
