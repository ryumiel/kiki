import type { ConsoleMessage } from "@playwright/test";
import { expect, test } from "../fixtures";

test.describe("Content Security Policy", () => {
  test("should render UI with no CSP violations", async ({ tauriPage }) => {
    const violations: string[] = [];

    const onConsole = (msg: ConsoleMessage) => {
      const text = msg.text();
      if (
        msg.type() === "error" &&
        (text.includes("Content-Security-Policy") ||
          text.includes("Content Security Policy"))
      ) {
        violations.push(text);
      }
    };

    tauriPage.on("console", onConsole);

    try {
      // Navigate to a tab to trigger rendering and IPC
      const launchTab = tauriPage.locator(".sidebar-nav button", {
        hasText: "Launch Readiness",
      });
      await launchTab.click();
      await expect(launchTab).toHaveClass(/active/);

      // Navigate to another tab to exercise more of the app
      const settingsButton = tauriPage.getByRole("button", {
        name: "Audio & speech",
        exact: true,
      });
      await settingsButton.click();
      await expect(
        tauriPage.locator("h2", { hasText: "Audio & speech" }),
      ).toBeVisible();

      expect(violations).toEqual([]);
    } finally {
      tauriPage.off("console", onConsole);
    }
  });
});
