import { defineConfig } from "@playwright/test";

process.env.KIKI_E2E_BROWSER = "0";

export default defineConfig({
  testDir: "./specs",
  outputDir: "../test-results/native",
  fullyParallel: false,
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: [
    ["list"],
    ["json", { outputFile: "../test-results/results.json" }],
  ],
  timeout: 30000,
  use: {
    baseURL: "http://tauri.localhost",
    trace: "on",
    screenshot: "only-on-failure",
  },
  globalSetup: "./global-setup.ts",
  globalTeardown: "./global-teardown.ts",
});
