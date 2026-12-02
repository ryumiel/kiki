import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    globalSetup: ["rio/tests/global-setup.ts"],
    setupFiles: ["rio/tests/setup.ts"],
    env: { KIKI_E2E_LIVE_CORE: "0" },
    include: [
      "rio/tests/e2e/ipc-chain.test.ts",
      "rio/tests/e2e/regression.test.ts",
    ],
  },
});
