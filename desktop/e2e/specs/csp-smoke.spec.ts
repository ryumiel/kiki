import { expect, test } from "../fixtures";

test.describe("Content Security Policy", () => {
  test("should render UI with no CSP violations", async ({ tauriPage }) => {
    const violations: string[] = [];

    tauriPage.on("console", (msg) => {
      if (
        msg.type() === "error" &&
        msg.text().includes("Content-Security-Policy")
      ) {
        violations.push(msg.text());
      }
    });

    // Navigate to a tab to trigger rendering and IPC
    const launchTab = tauriPage.locator(".sidebar-nav button", {
      hasText: "Launch Readiness",
    });
    await launchTab.click();
    await expect(launchTab).toHaveClass(/active/);

    // Navigate to another tab to exercise more of the app
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();
    await expect(
      tauriPage.locator("h2", { hasText: "Settings" }),
    ).toBeVisible();

    expect(violations).toEqual([]);
  });
});
