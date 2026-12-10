import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    globalSetup: ["tests/fixtures/ipc/global-setup.ts"],
    include: [
      "tests/fixtures/tooling/*.test.ts",
      "tests/fixtures/ipc/*.test.ts",
    ],
  },
});
