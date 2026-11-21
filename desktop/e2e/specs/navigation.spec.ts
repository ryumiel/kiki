import { expectDevBadge } from "../dev-badge";
import { expect, test } from "../fixtures";

/** Expand the Monitor & Debug sidebar section if it is collapsed. */
async function expandMonitorSection(
  tauriPage: import("@playwright/test").Page,
) {
  const monitorHeader = tauriPage.locator(".sidebar-section-collapsible");
  if ((await monitorHeader.count()) > 0) {
    const isExpanded = await monitorHeader.getAttribute("aria-expanded");
    if (isExpanded === "false") {
      await monitorHeader.click();
      await tauriPage.waitForTimeout(100);
    }
  }
}

test.describe("Kiki Launcher - Tab Navigation", () => {
  test("should navigate to Launch Readiness tab", async ({ tauriPage }) => {
    const launchTab = tauriPage.locator(".sidebar-nav button", {
      hasText: "Launch Readiness",
    });
    await launchTab.click();
    await expect(launchTab).toHaveClass(/active/);
  });

  test("opens the scoped microphone Settings action without starting capture", async ({
    tauriPage,
  }) => {
    await tauriPage
      .getByRole("button", { name: "Launch Readiness", exact: true })
      .click();
    await tauriPage
      .getByRole("button", { name: "Open microphone test in Settings" })
      .click();
    const target = tauriPage.locator("#settings-microphone-test");
    await expect(target).toBeInViewport();
    await expect(
      target.getByRole("heading", { name: "Temporary settings actions" }),
    ).toBeVisible();
    await expect(
      target.getByRole("button", {
        name: "Start microphone test",
        exact: true,
      }),
    ).toBeDisabled();
    await expect(
      tauriPage.getByText("Recording... (3s)", { exact: true }),
    ).toHaveCount(0);
  });

  test("should navigate to Dashboard tab (Monitor section)", async ({
    tauriPage,
  }) => {
    await expandMonitorSection(tauriPage);
    const dashboardTab = tauriPage.locator(".sidebar-nav button", {
      hasText: "Dashboard",
    });
    await dashboardTab.click();

    const systemStatusHeader = tauriPage.locator("h2", {
      hasText: "System Status",
    });
    await expect(systemStatusHeader).toBeVisible();

    await expect(dashboardTab).toHaveClass(/active/);
  });

  test("should navigate to Settings tab", async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const settingsHeader = tauriPage.locator("h2", { hasText: "Settings" });
    await expect(settingsHeader).toBeVisible();

    await expect(settingsButton).toHaveClass(/active/);
  });

  test("should navigate to Comms & Transcripts tab", async ({ tauriPage }) => {
    const commsButton = tauriPage.getByRole("button", {
      name: "Comms & Transcripts",
    });
    await commsButton.click();

    const logHeader = tauriPage.locator("h2", { hasText: "Kiki Message Log" });
    await expect(logHeader).toBeVisible();

    await expect(commsButton).toHaveClass(/active/);
  });

  test("should navigate to Telemetry tab", async ({ tauriPage }) => {
    await expandMonitorSection(tauriPage);
    const telemetryButton = tauriPage.getByRole("button", {
      name: "Telemetry",
    });
    await telemetryButton.click();

    const stateHeader = tauriPage.locator("h2", {
      hasText: "Core State Inspector",
    });
    await expect(stateHeader).toBeVisible();

    await expect(telemetryButton).toHaveClass(/active/);
  });

  test("should return to Launch Readiness tab", async ({ tauriPage }) => {
    const launchButton = tauriPage.getByRole("button", {
      name: "Launch Readiness",
    });
    await launchButton.click();

    await expect(launchButton).toHaveClass(/active/);
  });

  test("should display version tag", async ({ tauriPage }) => {
    const versionTag = tauriPage.locator(".version-tag");
    await expect(versionTag).toBeVisible();

    const versionText = await versionTag.textContent();
    expect(versionText).toMatch(/v\d+\.\d+\.\d+/);
  });

  test("should display DEV badge in dev mode", async ({ tauriPage }) => {
    await expectDevBadge(tauriPage);
  });
});
