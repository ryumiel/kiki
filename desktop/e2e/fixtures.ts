import {
  type Browser,
  type BrowserContext,
  test as base,
  chromium,
  type Page,
} from "@playwright/test";

const CDP_CONNECT_TIMEOUT_MS = 10_000;

let browser: Browser | undefined;
let context: BrowserContext;
let page: Page;

async function resetPttState(p: Page): Promise<void> {
  try {
    await p.evaluate(async () => {
      const win = window as unknown as {
        __TAURI_INTERNALS__?: {
          invoke?: (cmd: string) => Promise<unknown>;
        };
      };
      const invoke = win.__TAURI_INTERNALS__?.invoke;
      if (!invoke) return;
      await invoke("stop_ptt_listening");
    });
  } catch {
    // Page may be disconnected — swallow to avoid masking the real test failure.
  }
}

export const test = base.extend<{ tauriPage: Page }>({
  // biome-ignore lint/correctness/noEmptyPattern: Playwright requires destructuring for fixture deps
  tauriPage: async ({}, use) => {
    if (!browser || !browser.isConnected()) {
      browser = undefined;
      const cdpUrl = process.env.CDP_ENDPOINT_URL || "http://127.0.0.1:9222";
      browser = await chromium.connectOverCDP(cdpUrl, {
        timeout: CDP_CONNECT_TIMEOUT_MS,
      });
      context = browser.contexts()[0];
      page = context.pages()[0];
    }
    await use(page);
    await resetPttState(page);
  },
});

export { expect } from "@playwright/test";
