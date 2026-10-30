import { expect, type Page } from "@playwright/test";

export async function expectDevBadge(page: Page): Promise<void> {
  const appMode = await page.evaluate(async () => {
    const win = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (command: string) => Promise<unknown> };
    };
    return win.__TAURI_INTERNALS__.invoke("get_app_mode");
  });
  expect(["dev", "custom", "installed"], "Unsupported app mode").toContain(
    appMode,
  );
  const isDev = appMode === "dev";
  const devBadge = page.locator(".dev-badge");
  await expect(devBadge).toHaveText(isDev ? ["DEV"] : []);
  await expect(devBadge).toBeVisible({ visible: isDev });
}
