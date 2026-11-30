interface SidebarScenarioWindow extends Window {
  __KIKI_SIDEBAR_SCENARIO__: {
    hydrationReads: Set<string>;
    releaseHydration: () => void;
    updateHealth: () => Promise<void>;
    updateWorld: () => Promise<void>;
  };
}

import { expectDevBadge } from "../dev-badge";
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
    if (process.env.KIKI_E2E_BROWSER === "1") {
      await tauriPage.goto("/?sidebar-hydration=1");
      await tauriPage.evaluate(() =>
        (
          window as unknown as SidebarScenarioWindow
        ).__KIKI_SIDEBAR_SCENARIO__.releaseHydration(),
      );
    }
    await expect(tauriPage.locator(".header-status-pills")).toContainText(
      "Core: OK",
    );
    await tauriPage
      .getByRole("button", { name: "Launch Readiness", exact: true })
      .click();
    await tauriPage
      .getByRole("button", { name: "Open microphone test in Settings" })
      .click();
    const target = tauriPage.locator("#settings-microphone-test");
    await expect(target).toBeInViewport();
    await expect(target).toBeFocused();
    await tauriPage.keyboard.press("Tab");
    await expect(target.locator(":focus")).toBeEnabled();
    await expect(
      target.getByRole("heading", { name: "Microphone test" }),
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
      name: "Audio & speech",
      exact: true,
    });
    await settingsButton.click();

    const settingsHeader = tauriPage.locator("h2", {
      hasText: "Audio & speech",
    });
    await expect(settingsHeader).toBeVisible();

    await expect(settingsButton).toHaveClass(/active/);
    if (process.env.KIKI_E2E_BROWSER === "1") {
      const provider = tauriPage.getByRole("button", {
        name: "AI provider",
        exact: true,
      });
      await provider.click();
      const profile = tauriPage
        .getByRole("group", { name: "General Conversation" })
        .getByLabel("User Profile");
      await expect(profile).toHaveValue("");
      await profile.fill("Synthetic portable profile");
      await tauriPage.getByRole("button", { name: "Save prompts" }).click();
      await expect(tauriPage.getByText("Prompts saved.")).toBeVisible();
      await tauriPage
        .getByRole("button", { name: "Comms & Transcripts", exact: true })
        .click();
      await expect(profile).toHaveCount(0);
      await provider.click();
      await expect(profile).toHaveValue("Synthetic portable profile");
    }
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

test.describe("Manual Monitor & Debug collapse", () => {
  test("state inspector confines keyboard focus and reopens with the latest observation", async ({
    tauriPage,
  }) => {
    test.skip(
      process.env.KIKI_E2E_BROWSER !== "1",
      "Browser fixture controls observations",
    );
    await tauriPage.goto("/?sidebar-hydration=1");
    await tauriPage.evaluate(() =>
      (
        window as unknown as SidebarScenarioWindow
      ).__KIKI_SIDEBAR_SCENARIO__.releaseHydration(),
    );
    await tauriPage
      .getByRole("button", { name: "Telemetry", exact: true })
      .click();
    const opener = tauriPage.getByRole("button", { name: "View State" });
    await opener.click();
    const dialog = tauriPage.getByRole("dialog", {
      name: "Core State Inspector",
    });
    await expect(dialog).toBeFocused();
    const close = dialog.getByRole("button", { name: "Close state viewer" });
    await expect(
      dialog.getByRole("button", { name: "Snapshot" }),
    ).toBeVisible();
    const buttons = dialog.getByRole("button");
    const last = buttons.last();
    await tauriPage.keyboard.press("Shift+Tab");
    await expect(last).toBeFocused();
    await tauriPage.keyboard.press("Tab");
    await expect(close).toBeFocused();
    await tauriPage.keyboard.press("Shift+Tab");
    await expect(last).toBeFocused();
    const snapshot = dialog.getByRole("button", { name: "Snapshot" });
    await expect(snapshot).toHaveAttribute("aria-expanded", "true");
    await expect(dialog).toContainText("Startup");
    await snapshot.click();
    await expect(snapshot).toHaveAttribute("aria-expanded", "false");
    await snapshot.click();
    await expect(snapshot).toHaveAttribute("aria-expanded", "true");
    await close.click();
    await expect(opener).toBeFocused();
    await tauriPage.evaluate(() =>
      (
        window as unknown as SidebarScenarioWindow
      ).__KIKI_SIDEBAR_SCENARIO__.updateWorld(),
    );
    await opener.click();
    await expect(dialog).toContainText("Flight");
    await tauriPage.keyboard.press("Escape");
    await expect(dialog).toHaveCount(0);
    await expect(opener).toBeFocused();
  });
  test("keeps the selected view and current item through pointer and keyboard toggles", async ({
    tauriPage,
  }) => {
    await expandMonitorSection(tauriPage);
    const telemetry = tauriPage.getByRole("button", {
      name: "Telemetry",
      exact: true,
    });
    await telemetry.click();
    const view = await tauriPage.locator(".status-tab").elementHandle();
    const toggle = tauriPage.getByRole("button", { name: "Monitor & Debug" });
    for (const gesture of ["click", "Enter", "Space"]) {
      await toggle.focus();
      if (gesture === "click") await toggle.click();
      else await toggle.press(gesture);
      await expect(toggle).toHaveAttribute("aria-expanded", "false");
      await expect(toggle).toBeFocused();
      await expect(telemetry).toHaveCount(1);
      await expect(telemetry).toHaveAttribute("aria-current", "page");
      await expect(telemetry).toHaveClass("active");
      await expect(
        tauriPage.getByRole("button", { name: "Dashboard", exact: true }),
      ).toHaveCount(0);
      expect(await view?.evaluate((node) => node.isConnected)).toBe(true);
      if (gesture === "click") await toggle.click();
      else await toggle.press(gesture);
      await expect(toggle).toHaveAttribute("aria-expanded", "true");
      await expect(toggle).toBeFocused();
    }
    await toggle.click();
    await tauriPage.keyboard.press("Control+9");
    const feed = tauriPage.getByRole("button", {
      name: "Action Feed",
      exact: true,
    });
    await expect(feed).toHaveAttribute("aria-current", "page");
    await expect(telemetry).toHaveCount(0);
    await tauriPage.keyboard.press("Control+h");
    await expect(
      tauriPage.getByRole("button", { name: "Launch Readiness", exact: true }),
    ).toHaveAttribute("aria-current", "page");
    await expect(feed).toHaveCount(0);
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
  });

  // Browser qualification holds the reads until after selection; the native
  // fixture provides an already hydrated, owned runtime for these checks.
  for (const collapsed of [false, true]) {
    test(`preserves collapsed=${collapsed} through successful multi-read hydration and health`, async ({
      tauriPage,
    }) => {
      const browserFixture = process.env.KIKI_E2E_BROWSER === "1";
      if (browserFixture) await tauriPage.goto("/?sidebar-hydration=1");
      const telemetry = tauriPage.getByRole("button", {
        name: "Telemetry",
        exact: true,
      });
      await telemetry.click();
      const toggle = tauriPage.getByRole("button", { name: "Monitor & Debug" });
      if (collapsed) await toggle.click();
      const view = await tauriPage.locator(".status-tab").elementHandle();
      if (browserFixture) {
        await expect
          .poll(() =>
            tauriPage.evaluate(
              () =>
                (window as unknown as SidebarScenarioWindow)
                  .__KIKI_SIDEBAR_SCENARIO__.hydrationReads.size,
            ),
          )
          .toBe(6);
        await tauriPage.evaluate(() =>
          (
            window as unknown as SidebarScenarioWindow
          ).__KIKI_SIDEBAR_SCENARIO__.releaseHydration(),
        );
      }
      await expect(tauriPage.locator(".header-status-pills")).toContainText(
        "Core: OK",
      );
      await expect(
        tauriPage.locator(".state-row").filter({ hasText: "DCS:" }),
      ).toContainText("Disconnected");
      const viewState = tauriPage.getByRole("button", {
        name: "View State",
        exact: true,
      });
      await expect(viewState).toBeVisible();
      await expect(
        tauriPage.getByRole("button", { name: "Copy JSON", exact: true }),
      ).toBeVisible();
      if (browserFixture) {
        await tauriPage.evaluate(() =>
          (
            window as unknown as SidebarScenarioWindow
          ).__KIKI_SIDEBAR_SCENARIO__.updateHealth(),
        );
        await expect(tauriPage.locator(".header-status-pills")).toContainText(
          "Rio: OK",
        );
      }
      await expect(toggle).toHaveAttribute("aria-expanded", String(!collapsed));
      await expect(telemetry).toHaveCount(1);
      await expect(telemetry).toHaveAttribute("aria-current", "page");
      expect(await view?.evaluate((node) => node.isConnected)).toBe(true);
      await toggle.click();
      await expect(viewState).toBeVisible();
      expect(await view?.evaluate((node) => node.isConnected)).toBe(true);
    });
  }

  test("preserves an unsaved Settings draft while folding and reopening", async ({
    tauriPage,
  }) => {
    if (process.env.KIKI_E2E_BROWSER === "1") {
      await tauriPage.goto("/?sidebar-hydration=1");
    }
    await tauriPage
      .getByRole("button", { name: "Audio & speech", exact: true })
      .click();
    const input = tauriPage.getByLabel("Input volume", { exact: true });
    await input.fill("0.42");
    const field = await input.elementHandle();
    const toggle = tauriPage.getByRole("button", { name: "Monitor & Debug" });
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(input).toHaveValue("0.42");
    await toggle.click();
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    await expect(input).toHaveValue("0.42");
    expect(await field?.evaluate((node) => node.isConnected)).toBe(true);
    await expect(
      tauriPage.getByRole("button", { name: "Audio & speech", exact: true }),
    ).toHaveAttribute("aria-current", "page");
  });
});

test("Session Timeline category toggles work with the keyboard", async ({
  tauriPage,
}) => {
  await expandMonitorSection(tauriPage);
  await tauriPage
    .getByRole("button", { name: "Session Timeline", exact: true })
    .click();
  const voice = tauriPage.getByRole("button", { name: "voice", exact: true });
  await voice.focus();
  await expect(voice).toHaveAttribute("aria-pressed", "true");
  await tauriPage.keyboard.press("Space");
  await expect(voice).toHaveAttribute("aria-pressed", "false");
  await tauriPage.keyboard.press("Enter");
  await expect(voice).toHaveAttribute("aria-pressed", "true");
  await expect(
    tauriPage.getByRole("button", { name: "Export 0 visible events as JSON" }),
  ).toBeVisible();
});

test("runtime shortcuts follow the visible surface", async ({ tauriPage }) => {
  const dashboard = tauriPage.getByRole("button", {
    name: "Dashboard",
    exact: true,
  });
  await dashboard.click();
  await tauriPage
    .getByRole("button", { name: "DCS observation", exact: true })
    .click();
  await tauriPage.keyboard.press("Control+t");
  await tauriPage
    .getByRole("button", { name: "Runtime tools", exact: true })
    .click();
  await expect(dashboard).toHaveAttribute("aria-current", "page");
  await tauriPage.keyboard.press("Control+t");
  await expect(
    tauriPage.getByRole("button", { name: "Session Timeline", exact: true }),
  ).toHaveAttribute("aria-current", "page");
});

test("disconnected Comms exposes recovery before the log and keyboard disclosure after it", async ({
  tauriPage,
}) => {
  await tauriPage.getByRole("button", { name: "Comms & Transcripts" }).click();
  const status = tauriPage.getByText("Rio Disconnected", { exact: true });
  const recovery = tauriPage.getByRole("button", {
    name: "Dashboard Services",
  });
  const log = tauriPage.getByRole("heading", { name: "Kiki Message Log" });
  const disclosure = tauriPage.getByRole("button", {
    name: /(?:Show|Hide) Dev PTT Controls/,
  });
  await expect(status).toBeVisible();
  expect(
    await status.evaluate(
      (el, nodes) =>
        Boolean(
          el.compareDocumentPosition(nodes) & Node.DOCUMENT_POSITION_FOLLOWING,
        ),
      await recovery.elementHandle(),
    ),
  ).toBe(true);
  expect(
    await log.evaluate(
      (el, nodes) =>
        Boolean(
          el.compareDocumentPosition(nodes) & Node.DOCUMENT_POSITION_FOLLOWING,
        ),
      await disclosure.elementHandle(),
    ),
  ).toBe(true);
  await disclosure.focus();
  await disclosure.press("Enter");
  await expect(disclosure).toHaveAttribute("aria-expanded", "true");
  await disclosure.press("Space");
  await expect(disclosure).toHaveAttribute("aria-expanded", "false");
  await recovery.click();
  await expect(
    tauriPage.getByRole("heading", { name: "Services" }),
  ).toBeVisible();
});
