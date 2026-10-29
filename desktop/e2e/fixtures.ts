import { resolve } from "node:path";
import { test as base, chromium, expect, type Page } from "@playwright/test";
import { browserTest } from "./browser-fixtures";

async function resetPttState(page: Page): Promise<void> {
  await page.evaluate(async () => {
    const win = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string) => Promise<unknown> };
    };
    await win.__TAURI_INTERNALS__.invoke("stop_ptt_listening");
  });
}

const nativeTest = base.extend<{ tauriPage: Page }>({
  // Override runner fixtures so assertion traces include the native CDP page.
  // biome-ignore lint/correctness/noEmptyPattern: Playwright requires fixture dependency destructuring
  browser: async ({}, use) => {
    const browser = await chromium.connectOverCDP(
      process.env.CDP_ENDPOINT_URL || "http://127.0.0.1:9222",
      { timeout: 10_000 },
    );
    try {
      await use(browser);
    } finally {
      await browser.close();
    }
  },
  context: async ({ browser }, use) => {
    const context = browser.contexts()[0];
    if (!context) throw new Error("Owned native browser context not found");
    await use(context);
  },
  page: async ({ context }, use) => {
    const page = context
      .pages()
      .find((p) =>
        /https?:\/\/(tauri\.localhost|localhost:1420)(?:\/|$)/.test(p.url()),
      );
    if (!page) throw new Error("Owned native application page not found");
    await page.reload();
    const configPath = await page.evaluate(async () => {
      const win = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (command: string) => Promise<{ config_path: string }>;
        };
      };
      return (await win.__TAURI_INTERNALS__.invoke("get_bootstrap"))
        .config_path;
    });
    if (
      !process.env.KIKI_E2E_DATA_DIR ||
      resolve(configPath) !==
        resolve(process.env.KIKI_E2E_DATA_DIR, "config/desktop-client.json")
    ) {
      throw new Error(
        "Native application does not use the owned qualification data directory",
      );
    }
    // Hydration collapses Monitor once; settle it before shared tests expand it.
    await expect(
      page.locator(".header-status-pills .status-pill", {
        hasText: "Core: OK",
      }),
    ).toBeVisible();
    await expect(page.locator(".sidebar-section-collapsible")).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await use(page);
  },
  tauriPage: async ({ page }, use) => {
    try {
      if (process.env.KIKI_E2E_INJECT_FAILURE === "assertion")
        throw new Error("Intentional native scenario failure");
      await use(page);
      if (process.env.KIKI_E2E_INJECT_FAILURE === "teardown")
        throw new Error("Intentional native fixture teardown failure");
    } finally {
      await resetPttState(page);
    }
  },
});

export const test =
  process.env.KIKI_E2E_BROWSER === "1" ? browserTest : nativeTest;
export { expect } from "@playwright/test";
