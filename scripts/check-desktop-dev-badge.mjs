import { createRequire } from "node:module";
import { expectDevBadge } from "../desktop/e2e/dev-badge.ts";

const require = createRequire(
  new URL("../desktop/package.json", import.meta.url),
);
const { chromium } = require("@playwright/test");
const cases = [
  { name: "dev-visible", mode: "dev", text: "DEV", pass: true },
  { name: "custom-absent", mode: "custom", text: null, pass: true },
  { name: "installed-absent", mode: "installed", text: null, pass: true },
  {
    name: "dev-missing",
    mode: "dev",
    text: null,
    pass: false,
    error: /toHaveText|toBeVisible/,
  },
  {
    name: "dev-wrong-text",
    mode: "dev",
    text: "INVALID",
    pass: false,
    error: /toHaveText|toContain/,
  },
  {
    name: "dev-hidden",
    mode: "dev",
    text: "DEV",
    hidden: true,
    pass: false,
    error: /toBeVisible/,
  },
  {
    name: "custom-wrong-badge",
    mode: "custom",
    text: "DEV",
    pass: false,
    error: /toHaveText/,
  },
  {
    name: "installed-wrong-badge",
    mode: "installed",
    text: "DEV",
    pass: false,
    error: /toHaveText/,
  },
  {
    name: "unknown-mode",
    mode: "unrecognized",
    text: "DEV",
    pass: false,
    error: /toContain[\s\S]*unrecognized/,
  },
];
const observations = [];
const browser = await chromium.launch({ channel: "chromium", headless: true });
try {
  for (const entry of cases) {
    const page = await browser.newPage();
    try {
      await page.setContent("<!doctype html><html><body></body></html>");
      await page.evaluate(
        ({ mode, text, hidden }) => {
          Object.assign(window, {
            __TAURI_INTERNALS__: {
              invoke: async (command) => {
                if (command !== "get_app_mode")
                  throw new Error(`Unexpected command: ${command}`);
                return mode;
              },
            },
          });
          if (text !== null) {
            const badge = document.createElement("span");
            badge.className = "dev-badge";
            badge.textContent = text;
            badge.hidden = !!hidden;
            document.body.append(badge);
          }
        },
        { mode: entry.mode, text: entry.text, hidden: entry.hidden },
      );
      let observedPass = true;
      let error = null;
      try {
        await expectDevBadge(page);
      } catch (failure) {
        observedPass = false;
        error = failure instanceof Error ? failure.message : String(failure);
      }
      const matched =
        observedPass === entry.pass &&
        (entry.pass || entry.error.test(error ?? ""));
      observations.push({
        name: entry.name,
        mode: entry.mode,
        expectedPass: entry.pass,
        observedPass,
        matched,
        error,
      });
    } finally {
      await page.close();
    }
  }
} finally {
  await browser.close();
}
const passed = observations.every((entry) => entry.matched);
console.log(
  JSON.stringify(
    {
      scope:
        "Shared assertion against controlled DOM only; no app/native execution",
      cases: observations,
      result: passed ? "passed" : "failed",
    },
    null,
    2,
  ),
);
process.exitCode = passed ? 0 : 1;
