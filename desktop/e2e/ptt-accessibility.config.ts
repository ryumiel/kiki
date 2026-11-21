import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./preview-specs",
  testMatch: "ptt-accessibility.browser.ts",
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: "list",
  outputDir: "../test-results/ptt-accessibility",
  use: {
    baseURL: "http://127.0.0.1:1442",
    channel: "chromium",
    trace: "retain-on-failure",
  },
  projects: [
    { name: "desktop", use: { viewport: { width: 800, height: 600 } } },
    { name: "compact", use: { viewport: { width: 390, height: 700 } } },
  ],
  webServer: {
    command:
      "npm run dev -- --config e2e/vite.browser.config.ts --host 127.0.0.1 --port 1442 --strictPort",
    url: "http://127.0.0.1:1442",
    reuseExistingServer: false,
    stdout: "pipe",
    stderr: "pipe",
    gracefulShutdown: { signal: "SIGTERM", timeout: 5000 },
  },
});
