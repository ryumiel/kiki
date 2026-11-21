import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./preview-specs",
  testMatch: "settings-preview.browser.ts",
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: "list",
  outputDir: "../test-results/settings-preview",
  use: {
    baseURL: "http://127.0.0.1:1435",
    channel: "chromium",
    trace: "retain-on-failure",
  },
  webServer: {
    command: "npm run dev:settings-preview",
    url: "http://127.0.0.1:1435",
    reuseExistingServer: false,
  },
});
