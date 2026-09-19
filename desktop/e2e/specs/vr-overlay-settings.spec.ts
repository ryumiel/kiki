import { expect, test } from "../fixtures";

async function getVrHealth(tauriPage: import("@playwright/test").Page) {
  return tauriPage.evaluate(async () => {
    const win = window as unknown as {
      __TAURI_INTERNALS__?: {
        invoke?: (cmd: string) => Promise<unknown>;
      };
    };
    if (!win.__TAURI_INTERNALS__?.invoke) {
      throw new Error("Tauri invoke bridge is unavailable");
    }
    return await win.__TAURI_INTERNALS__.invoke("get_vr_health");
  });
}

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
    // Phase 1B: Save button removed — VrOverlaySettings now uses auto-save with debounce.
    // We wait on the "Settings saved" toast as positive confirmation that the
    // save cycle actually completed. Checking `Saving...` visibility alone is
    // a weak assertion: if the save is dropped (see #107), the spinner never
    // appears and the not-visible check passes trivially, masking the bug.
    const themeSelect = tauriPage
      .locator("select")
      .filter({ has: tauriPage.locator('option[value="dark"]') });
    const savedToast = tauriPage
      .locator(".toast-message", { hasText: "Settings saved" })
      .first();

    await themeSelect.selectOption("cockpit");
    // Debounce is 500ms; give the toast up to 5s to appear under runner load.
    await expect(savedToast).toBeVisible({ timeout: 5000 });

    // Reload: General -> VR Overlay
    const generalTab = tauriPage.getByRole("button", { name: "General" });
    await generalTab.click();

    const vrOverlayTab = tauriPage.getByRole("button", { name: "VR Overlay" });
    await vrOverlayTab.click();

    const themeSelectAfter = tauriPage
      .locator("select")
      .filter({ has: tauriPage.locator('option[value="dark"]') });
    await expect(themeSelectAfter).toHaveValue("cockpit", { timeout: 5000 });

    // Cleanup: restore default. Wait for the first toast to dismiss (3s
    // duration) before the cleanup save so we can positively observe a
    // second toast from the new save.
    await expect(savedToast).not.toBeVisible({ timeout: 5000 });
    await themeSelectAfter.selectOption("dark");
    await expect(savedToast).toBeVisible({ timeout: 5000 });
  });

  test("should display Launch Preview button", async ({ tauriPage }) => {
    const launchButton = tauriPage.getByRole("button", {
      name: "Launch Preview",
    });
    await expect(launchButton).toBeVisible();
    // Safety: DO NOT CLICK - spawns external process
  });

  test("reports VR observations as explicit diagnostics", async ({
    tauriPage,
  }) => {
    const health = (await getVrHealth(tauriPage)) as Record<string, unknown>;
    expect(typeof health.producer_available).toBe("boolean");
    expect(typeof health.producer_alive).toBe("boolean");
    for (const key of [
      "snapshot_age_ms",
      "last_payload_age_ms",
      "last_publication_age_ms",
    ]) {
      expect(health[key] === null || typeof health[key] === "number").toBe(
        true,
      );
    }

    await tauriPage
      .getByRole("button", { name: "System Health", exact: true })
      .click();
    await expect(tauriPage.getByText("VR Consumer Observation")).toBeVisible();
    await expect(tauriPage.getByText("Unknown in Protocol v4")).toBeVisible();
  });
});
