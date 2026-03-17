import { expect, test } from "../fixtures";

test.describe("Kiki Launcher - VR Overlay Settings", () => {
  test.beforeEach(async ({ tauriPage }) => {
    // Navigation: Settings -> VR Overlay
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const vrOverlayTab = tauriPage.getByRole("button", { name: "VR Overlay" });
    await vrOverlayTab.click();
  });

  test("should load VR overlay settings panel", async ({ tauriPage }) => {
    const header = tauriPage.locator("h2", { hasText: "VR Overlay Config" });
    await expect(header).toBeVisible();
  });

  test("should display widget zone controls", async ({ tauriPage }) => {
    const widgets = ["Subtitle", "Comms Card", "Checklist"];

    for (const widget of widgets) {
      const widgetHeader = tauriPage
        .locator("div", { hasText: widget })
        .first();
      await expect(widgetHeader).toBeVisible();

      const _enabledCheckbox = tauriPage
        .getByLabel("Enabled")
        .filter({
          has: tauriPage.locator(
            `xpath=..//preceding-sibling::div[text()="${widget}"]`,
          ),
        })
        .first();
    }

    const enabledCheckboxes = tauriPage.getByLabel("Enabled");
    expect(await enabledCheckboxes.count()).toBeGreaterThanOrEqual(3);
  });

  test("should display 3x3 grid visualizer", async ({ tauriPage }) => {
    const visualizerHeader = tauriPage.getByText(
      "ZONE VISUALIZER (Pilot View)",
      { exact: true },
    );
    await expect(visualizerHeader).toBeVisible();

    const warningText = tauriPage
      .locator("div", { hasText: '"Center" blocks HUD/sight' })
      .last();
    await expect(warningText).toBeVisible();
  });

  test("should display theme preset selector", async ({ tauriPage }) => {
    const themeLabel = tauriPage.locator("label", { hasText: "Theme Preset" });
    await expect(themeLabel).toBeVisible();

    const select = tauriPage
      .locator("select")
      .filter({ has: tauriPage.locator('option[value="dark"]') });
    await expect(select).toBeVisible();

    const options = await select.textContent();
    expect(options).toContain("Dark Mode");
    expect(options).toContain("Cockpit Green");
    expect(options).toContain("High Contrast");
  });

  test("should display global controls", async ({ tauriPage }) => {
    const controls = ["Safe Zone", "Cylinder Radius", "Vertical Offset"];

    for (const control of controls) {
      const label = tauriPage.locator("label", { hasText: control });
      await expect(label).toBeVisible();
    }

    const rangeInputs = tauriPage.locator('input[type="range"]');
    expect(await rangeInputs.count()).toBeGreaterThanOrEqual(3);
  });

  test("should auto-save and persist changes", async ({ tauriPage }) => {
    // Phase 1B: Save button removed — VrOverlaySettings now uses auto-save with debounce
    const themeSelect = tauriPage
      .locator("select")
      .filter({ has: tauriPage.locator('option[value="dark"]') });

    await themeSelect.selectOption("cockpit");

    // Wait for auto-save to complete: allow debounce (500ms) to fire, then wait
    // until 'Saving...' is no longer visible (save cycle finished).
    await tauriPage.waitForTimeout(600);
    await expect(
      tauriPage.locator("span", { hasText: "Saving..." }),
    ).not.toBeVisible({ timeout: 3000 });

    // Reload: General -> VR Overlay
    const generalTab = tauriPage.getByRole("button", { name: "General" });
    await generalTab.click();

    const vrOverlayTab = tauriPage.getByRole("button", { name: "VR Overlay" });
    await vrOverlayTab.click();

    const themeSelectAfter = tauriPage
      .locator("select")
      .filter({ has: tauriPage.locator('option[value="dark"]') });
    await expect(themeSelectAfter).toHaveValue("cockpit");

    // Cleanup
    await themeSelectAfter.selectOption("dark");
    await tauriPage.waitForTimeout(600);
    await expect(
      tauriPage.locator("span", { hasText: "Saving..." }),
    ).not.toBeVisible({ timeout: 3000 });
  });

  test("should display Launch Preview button", async ({ tauriPage }) => {
    const launchButton = tauriPage.getByRole("button", {
      name: "Launch Preview",
    });
    await expect(launchButton).toBeVisible();
    // Safety: DO NOT CLICK - spawns external process
  });
});
