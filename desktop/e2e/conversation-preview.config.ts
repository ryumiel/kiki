import { defineConfig } from "@playwright/test";
export default defineConfig({
  testDir: "./preview-specs",
  testMatch: "conversation-preview.browser.ts",
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: "list",
  outputDir: "../test-results/conversation-preview",
  use: {
    baseURL: "http://127.0.0.1:1438",
    channel: "chromium",
    trace: "retain-on-failure",
  },
  projects: [
    { name: "desktop", use: { viewport: { width: 800, height: 600 } } },
    { name: "mobile", use: { viewport: { width: 390, height: 700 } } },
  ],
  webServer: {
    cwd: decodeURIComponent(new URL("..", import.meta.url).pathname).replace(
      /^\/([A-Za-z]:)/,
      "$1",
    ),
    command:
      "node node_modules/vite/bin/vite.js --config preview/conversation.vite.config.ts",
    url: "http://127.0.0.1:1438/conversation.html",
    reuseExistingServer: false,
  },
});
