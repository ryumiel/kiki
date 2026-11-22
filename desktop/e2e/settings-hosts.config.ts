import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./preview-specs",
  testMatch: "settings-hosts.browser.ts",
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: "list",
  outputDir: "../test-results/settings-hosts",
  use: {
    baseURL: "http://127.0.0.1:1436",
    channel: "chromium",
    trace: "retain-on-failure",
    viewport: { width: 800, height: 600 },
  },
  webServer: {
    command: "npm run dev:settings-hosts",
    env: { KIKI_SETTINGS_HOST_TEST: "1" },
    url: "http://127.0.0.1:1436/hosts.html",
    reuseExistingServer: false,
  },
});
