import { test as base, expect } from "@playwright/test";

export const browserTest = base.extend<{
  tauriPage: import("@playwright/test").Page;
}>({
  tauriPage: async ({ page }, use, testInfo) => {
    const errors: string[] = [];
    page.on("pageerror", (error) => errors.push(error.message));
    await page.route("**/src/main.tsx*", async (route) => {
      const response = await route.fetch();
      const body = await response.text();
      await route.fulfill({
        response,
        body:
          'import { installBrowserState } from "/e2e/browser-state.ts"; installBrowserState();\n' +
          body,
      });
    });
    try {
      await page.goto("/");
      await expect(page.locator(".sidebar-nav")).toBeVisible();
      if (process.env.KIKI_E2E_INJECT_FAILURE === "unknown-command") {
        await page.evaluate(async () => {
          const win = window as unknown as {
            __TAURI_INTERNALS__: { invoke: (cmd: string) => Promise<unknown> };
          };
          await win.__TAURI_INTERNALS__
            .invoke("unmodeled_qualification_command")
            .catch(() => undefined);
        });
      }
      await use(page);
      if (process.env.KIKI_E2E_INJECT_FAILURE === "teardown")
        throw new Error("Intentional browser fixture teardown failure");
    } finally {
      const unexpected = await page
        .evaluate(
          () =>
            (
              window as unknown as {
                __KIKI_E2E_UNEXPECTED_COMMANDS__?: string[];
              }
            ).__KIKI_E2E_UNEXPECTED_COMMANDS__ ?? ["fixture not installed"],
        )
        .catch(() => ["page unavailable for fixture verification"]);
      await testInfo.attach("browser-fixture-diagnostics", {
        body: JSON.stringify({ unexpected, pageErrors: errors }),
        contentType: "application/json",
      });
      expect(
        unexpected,
        "Every fixture command must be explicitly modeled",
      ).toEqual([]);
      expect(errors, "Browser page must not crash").toEqual([]);
    }
  },
});
