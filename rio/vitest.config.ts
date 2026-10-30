import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    globals: true,
    globalSetup: ["tests/global-setup.ts"],
    include: ["src/**/*.test.ts", "tests/e2e/**/*.test.ts"],
    setupFiles: ["tests/setup.ts"],
  },
});
