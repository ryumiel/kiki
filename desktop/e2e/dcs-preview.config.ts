import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "./preview-specs",
  testMatch: "dcs-preview.browser.ts",
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: "list",
  outputDir: "../test-results/dcs-preview",
  use: {
    baseURL: "http://127.0.0.1:1437",
    channel: "chromium",
    trace: "retain-on-failure",
  },
  webServer: {
    command: "npm run dev:settings-preview -- --port 1437",
    url: "http://127.0.0.1:1437/dcs.html",
    reuseExistingServer: false,
  },
});
