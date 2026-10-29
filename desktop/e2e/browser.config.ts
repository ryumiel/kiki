import { defineConfig } from "@playwright/test";

process.env.KIKI_E2E_BROWSER = "1";

export default defineConfig({
  testDir: "./specs",
  testMatch: ["navigation.spec.ts", "debug-dashboard.spec.ts"],
  forbidOnly: !!process.env.CI,
  retries: 0,
  workers: 1,
  reporter: [
    ["list"],
    ["json", { outputFile: "../test-results/browser-results.json" }],
  ],
  outputDir: "../test-results/browser",
  use: {
    baseURL: "http://127.0.0.1:1430",
    channel: "chromium",
    trace: "on",
    screenshot: "only-on-failure",
  },
  projects: [{ name: "portable-browser", metadata: { fixture: "browser" } }],
  webServer: {
    command:
      "npm run dev -- --config e2e/vite.browser.config.ts --host 127.0.0.1 --port 1430 --strictPort",
    url: "http://127.0.0.1:1430",
    reuseExistingServer: false,
    stdout: "pipe",
    stderr: "pipe",
    gracefulShutdown: { signal: "SIGTERM", timeout: 5000 },
  },
});
