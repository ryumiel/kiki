import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    globalSetup: ["tests/fixtures/ipc/global-setup.ts"],
    env: { KIKI_E2E_LIVE_CORE: "0" },
    include: ["tests/fixtures/ipc/*.test.ts"],
  },
});
