import { resolve } from "node:path";
import { test as base, chromium, expect, type Page } from "@playwright/test";
import { browserTest } from "./browser-fixtures";

function requiredNativeEnvironment(name: string): string {
  const value = process.env[name];
  if (!value) throw new Error(`Native qualification has no owned ${name}`);
  return value;
}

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
      requiredNativeEnvironment("CDP_ENDPOINT_URL"),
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
    const origin = requiredNativeEnvironment("KIKI_E2E_FRONTEND_URL");
    const page = context.pages()[0] ?? (await context.waitForEvent("page"));
    await page.waitForURL((url) => url.origin === origin);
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
