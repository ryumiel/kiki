import { expect, test } from "../fixtures";

/** Expand the Monitor & Debug sidebar section if it is collapsed. */
async function expandMonitorSection(
  tauriPage: import("@playwright/test").Page,
) {
  const monitorHeader = tauriPage.getByRole("button", {
    name: "Monitor & Debug",
  });
  if ((await monitorHeader.count()) > 0) {
    const isExpanded = await monitorHeader.getAttribute("aria-expanded");
    if (isExpanded === "false") {
      await monitorHeader.click();
      await tauriPage.waitForTimeout(100);
    }
  }
}

test.describe("Kiki Launcher - Services Control", () => {
  test.beforeEach(async ({ tauriPage }) => {
    await expandMonitorSection(tauriPage);
    const dashboardButton = tauriPage.getByRole("button", {
      name: "Dashboard",
    });
    await dashboardButton.click();
  });

  test("should display Core Service as in-process (no controls)", async ({
    tauriPage,
  }) => {
    const coreLabel = tauriPage.locator(".process-item .label", {
      hasText: "Core Service",
    });
    await expect(coreLabel).toBeVisible();

    const processItem = coreLabel.locator("..").locator("..");
    const infoText = processItem.locator(".info-text");

    await expect(infoText).toBeVisible();
    await expect(infoText).toHaveText("No controls (in-process)");
  });

  test("should display Rio with controls", async ({ tauriPage }) => {
    const rioLabel = tauriPage.locator(".process-item .label", {
      hasText: "Rio",
    });
    await expect(rioLabel).toBeVisible();

    const processItem = rioLabel.locator("..").locator("..");
    const startButton = processItem.locator(".control-btn.start");
    const stopButton = processItem.locator(".control-btn.stop");

    await expect(startButton).toBeVisible();
    await expect(stopButton).toBeVisible();
  });

  test("should have Start enabled and Stop disabled when Rio is stopped", async ({
    tauriPage,
  }) => {
    const rioLabel = tauriPage.locator(".process-item .label", {
      hasText: "Rio",
    });
    const processItem = rioLabel.locator("..").locator("..");
    const statusValue = processItem.locator(".value");
    const statusText = await statusValue.textContent();

    if (statusText === "Stopped") {
      const startButton = processItem.locator(".control-btn.start");
      const stopButton = processItem.locator(".control-btn.stop");

      await expect(startButton).not.toBeDisabled();
      await expect(stopButton).toBeDisabled();
    }
  });

  // Core service start/stop tests removed as it is now in-process
});
