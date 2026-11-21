import { defineConfig } from "@playwright/test";
import preview from "./conversation-preview.config";
export default defineConfig({
  ...preview,
  testMatch: "conversation-host.browser.ts",
  outputDir: "../test-results/conversation-host",
  use: { ...preview.use, baseURL: "http://127.0.0.1:1439" },
  webServer: {
    cwd: decodeURIComponent(new URL("..", import.meta.url).pathname).replace(
      /^\/([A-Za-z]:)/,
      "$1",
    ),
    command:
      "node node_modules/vite/bin/vite.js --config preview/conversation-host.vite.config.ts",
    url: "http://127.0.0.1:1439/conversation-host.html",
    reuseExistingServer: false,
  },
});
