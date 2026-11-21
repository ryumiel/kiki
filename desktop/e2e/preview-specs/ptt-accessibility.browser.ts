import { expect, test } from "@playwright/test";
import type { pttHarness } from "../ptt-accessibility-host";

declare global {
  interface Window {
    __KIKI_PTT_HARNESS__: typeof pttHarness;
    __KIKI_PTT_BUTTON__: HTMLButtonElement;
    __KIKI_PTT_HOST__: Element;
  }
}

test("native Ionic pressed state follows admission without replacing focus or replaying gestures", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.addInitScript(() => {
    Object.assign(window, { __KIKI_PTT_TEST__: true });
  });
  await page.route("**/src/main.tsx*", (route) =>
    route.fulfill({
      contentType: "application/javascript",
      body: 'import { mountPttHost } from "/e2e/ptt-accessibility-host.tsx"; mountPttHost();',
    }),
  );
  await page.goto("/");
  const host = page.locator("ion-button.client-ptt");
  const native = host.locator("button");
  await expect(native).toHaveAttribute("aria-pressed", "false");
  await expect(native).toBeDisabled();
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.locator(".client-status")).toContainText(
    "Provider unavailable",
  );
  await page.evaluate(() => window.__KIKI_PTT_HARNESS__.providerReady(true));
  await expect(native).toBeEnabled();
  await native.focus();
  await host.evaluate((element) => {
    window.__KIKI_PTT_HOST__ = element;
    window.__KIKI_PTT_BUTTON__ = element.shadowRoot?.querySelector(
      "button",
    ) as HTMLButtonElement;
  });
  const stable = async () => {
    expect(
      await host.evaluate(
        (element) =>
          element === window.__KIKI_PTT_HOST__ &&
          element.shadowRoot?.querySelector("button") ===
            window.__KIKI_PTT_BUTTON__,
      ),
    ).toBe(true);
  };
  const pressCalls = () =>
    page.evaluate(() =>
      window.__KIKI_PTT_HARNESS__.calls.filter((call) =>
        call.endsWith(":press"),
      ),
    );

  await page.keyboard.down("Space");
  await expect(host).toHaveText("Requesting…");
  await expect(native).toHaveAttribute("aria-pressed", "false");
  await expect.poll(pressCalls).toEqual(["reserve:press", "begin:press"]);
  await page.evaluate(() => window.__KIKI_PTT_HARNESS__.settlePress(true));
  await expect(host).toHaveText("Transmitting…");
  await expect(native).toHaveAttribute("aria-pressed", "true");
  await expect(native).toBeFocused();
  await stable();
  // Repeated and nonmatching keyboard gestures must not replay or release it.
  await page.keyboard.down("Space");
  await page.keyboard.up("Enter");
  await expect(native).toHaveAttribute("aria-pressed", "true");
  expect(await pressCalls()).toEqual(["reserve:press", "begin:press"]);
  await page.keyboard.up("Space");
  await expect(native).toHaveAttribute("aria-pressed", "false");
  await expect(host).toHaveText("Hold to talk");
  await expect(native).toBeFocused();
  await stable();

  // A rejected request never acquires accepted pressed feedback.
  await page.keyboard.down("Enter");
  await expect(host).toHaveText("Requesting…");
  await expect.poll(pressCalls).toHaveLength(5);
  await page.evaluate(() => window.__KIKI_PTT_HARNESS__.settlePress(false));
  await expect(host).toHaveText("Hold to talk");
  await expect(native).toHaveAttribute("aria-pressed", "false");
  await page.keyboard.up("Enter");
  await expect(native).toBeFocused();
  await stable();

  // Exercise an actual pointer gesture, including a mismatched release ID.
  await native.hover();
  await page.mouse.down();
  await expect(host).toHaveText("Requesting…");
  await expect.poll(pressCalls).toHaveLength(8);
  await page.evaluate(() => window.__KIKI_PTT_HARNESS__.settlePress(true));
  await expect(native).toHaveAttribute("aria-pressed", "true");
  await host.dispatchEvent("pointerup", { pointerId: 999 });
  await expect(native).toHaveAttribute("aria-pressed", "true");
  await page.mouse.up();
  await expect(native).toHaveAttribute("aria-pressed", "false");
  await expect(native).toBeFocused();
  await stable();

  await page.keyboard.down("Space");
  await expect(host).toHaveText("Requesting…");
  await expect.poll(pressCalls).toHaveLength(11);
  await page.evaluate(() => window.__KIKI_PTT_HARNESS__.settlePress(true));
  await expect(native).toHaveAttribute("aria-pressed", "true");
  await page.evaluate(() => window.__KIKI_PTT_HARNESS__.providerReady(false));
  await expect(native).toBeDisabled();
  await expect(native).toHaveAttribute("aria-pressed", "false");
  await page.keyboard.up("Space");
  await stable();
  await expect
    .poll(pressCalls)
    .toEqual(
      Array.from({ length: 4 }, () => [
        "reserve:press",
        "begin:press",
        "cleanup:press",
      ]).flat(),
    );
  expect(
    await page.evaluate(() =>
      window.__KIKI_PTT_HARNESS__.calls.filter((call) =>
        call.endsWith(":start"),
      ),
    ),
  ).toEqual(["reserve:start", "begin:start"]);
  expect(
    await page.evaluate(() => window.__KIKI_PTT_HARNESS__.unexpected),
  ).toEqual([]);
  expect(errors).toEqual([]);
});
