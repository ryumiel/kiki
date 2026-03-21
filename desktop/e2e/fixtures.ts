import {
  type Browser,
  type BrowserContext,
  test as base,
  chromium,
  type Page,
} from "@playwright/test";

let browser: Browser;
let context: BrowserContext;
let page: Page;

export const test = base.extend<{ tauriPage: Page }>({
  // biome-ignore lint/correctness/noEmptyPattern: Playwright requires destructuring for fixture deps
  tauriPage: async ({}, use) => {
    if (!browser) {
      const cdpUrl = process.env.CDP_ENDPOINT_URL || "http://127.0.0.1:9222";
      browser = await chromium.connectOverCDP(cdpUrl);
      context = browser.contexts()[0];
      page = context.pages()[0];
    }
    await use(page);
  },
});

export { expect } from "@playwright/test";
