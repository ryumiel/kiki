import { expect, test } from "../fixtures";

test.describe("Kiki Launcher - Settings Config Panel", () => {
  test("should load config panel with all keys visible", async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const settingsHeader = tauriPage.locator("h2", { hasText: "Settings" });
    await expect(settingsHeader).toBeVisible();

    const _keyRows = tauriPage.locator(
      '.settings-tab > .panel > div > div > div:has-text("xai.")',
    );
    const rowCount = await tauriPage
      .locator(".settings-tab .panel")
      .locator("div")
      .filter({ hasText: /^[a-z]+\.[a-z-]+$/ })
      .count();
    expect(rowCount).toBeGreaterThanOrEqual(14);

    const xaiApiKeyRow = tauriPage.locator(
      '[data-testid="config-row-xai.api-key"]',
    );
    await expect(xaiApiKeyRow).toBeVisible();

    const dcsAutoDetectRow = tauriPage.locator(
      '[data-testid="config-row-dcs.auto-detect"]',
    );
    await expect(dcsAutoDetectRow).toBeVisible();

    const servicesStartOnBootRow = tauriPage.locator(
      '[data-testid="config-row-services.start-on-boot"]',
    );
    await expect(servicesStartOnBootRow).toBeVisible();
  });

  test("should display category headers", async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const apiKeysHeader = tauriPage.locator("h3", {
      hasText: /API Keys & Secrets/i,
    });
    await expect(apiKeysHeader).toBeVisible();

    const voiceModelHeader = tauriPage.locator("h3", {
      hasText: /Voice & Model/i,
    });
    await expect(voiceModelHeader).toBeVisible();

    const dcsHeader = tauriPage.locator("h3", { hasText: /DCS Paths/i });
    await expect(dcsHeader).toBeVisible();

    const servicesHeader = tauriPage.locator("h3", { hasText: /Services/i });
    await expect(servicesHeader).toBeVisible();
  });

  test("should edit non-secret key and save changes", async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const xaiModelRow = tauriPage.locator(
      '[data-testid="config-row-xai.model"]',
    );
    const valueDisplay = tauriPage.locator(
      '[data-testid="config-value-xai.model"]',
    );
    await valueDisplay.click();

    const inputField = xaiModelRow.locator('input[type="text"]');
    await expect(inputField).toBeVisible();

    await inputField.fill("grok-3");

    const saveButton = xaiModelRow.locator("button", { hasText: "Save" });
    await saveButton.click();

    await expect(inputField).not.toBeVisible();

    const updatedValue = tauriPage.locator(
      '[data-testid="config-value-xai.model"]',
    );
    await expect(updatedValue).toBeVisible();

    // Cleanup: restore original value
    const editedValue = tauriPage.locator(
      '[data-testid="config-value-xai.model"]',
    );
    await editedValue.click();
    const cleanupInput = tauriPage
      .locator('[data-testid="config-row-xai.model"]')
      .locator('input[type="text"]');
    await cleanupInput.fill("");
    const cleanupSave = tauriPage
      .locator('[data-testid="config-row-xai.model"]')
      .locator("button", { hasText: "Save" });
    await cleanupSave.click();
  });

  test("should cancel edit and preserve original value", async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const xaiVoiceRow = tauriPage.locator(
      '[data-testid="config-row-xai.voice"]',
    );
    const valueDisplay = tauriPage.locator(
      '[data-testid="config-value-xai.voice"]',
    );

    const originalValueText = await valueDisplay.textContent();

    await valueDisplay.click();

    const selectField = xaiVoiceRow.locator("select");
    await expect(selectField).toBeVisible();

    const cancelButton = xaiVoiceRow.locator("button", { hasText: "Cancel" });
    await cancelButton.click();

    await expect(selectField).not.toBeVisible();

    const restoredValue = tauriPage.locator(
      '[data-testid="config-value-xai.voice"]',
    );
    const restoredValueText = await restoredValue.textContent();
    expect(restoredValueText).toBe(originalValueText);
  });

  test("should mask secret keys and not display full values", async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const apiKeysSection = tauriPage.locator("h3", {
      hasText: /API Keys & Secrets/i,
    });
    await expect(apiKeysSection).toBeVisible();

    const pageText = await tauriPage.textContent("body");
    const fullKeyPattern = /sk-[a-zA-Z0-9]{10,}/;
    expect(pageText).not.toMatch(fullKeyPattern);

    const _xaiApiKeyRow = tauriPage.locator(
      '[data-testid="config-row-xai.api-key"]',
    );
    const valueDisplay = tauriPage.locator(
      '[data-testid="config-value-xai.api-key"]',
    );
    const valueText = await valueDisplay.textContent();

    expect(valueText).toMatch(/not set|\*{3}|masked/i);
  });

  test("should handle boolean key editing with dropdown", async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const boolKeyRow = tauriPage.locator(
      '[data-testid="config-row-dcs.auto-detect"]',
    );
    const valueDisplay = tauriPage.locator(
      '[data-testid="config-value-dcs.auto-detect"]',
    );

    await valueDisplay.click();

    const selectField = boolKeyRow.locator("select");
    await expect(selectField).toBeVisible();

    const options = selectField.locator("option");
    const optionCount = await options.count();
    expect(optionCount).toBeGreaterThanOrEqual(2);

    await selectField.press("Escape");

    await expect(selectField).not.toBeVisible();
  });

  test("should display instruction text", async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const instructionText = tauriPage.locator("p", {
      hasText: /Click any value to edit/,
    });
    await expect(instructionText).toBeVisible();
  });

  test("should display default values for env keys with known defaults", async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    // Check agent.ws-port shows default value
    const _wsPortRow = tauriPage.locator(
      '[data-testid="config-row-agent.ws-port"]',
    );
    const wsPortValue = tauriPage.locator(
      '[data-testid="config-value-agent.ws-port"]',
    );
    const wsPortText = await wsPortValue.textContent();
    expect(wsPortText).toContain("7210");
    expect(wsPortText).toContain("(default)");

    // Check agent.audio-port shows default value
    const _audioPortRow = tauriPage.locator(
      '[data-testid="config-row-agent.audio-port"]',
    );
    const audioPortValue = tauriPage.locator(
      '[data-testid="config-value-agent.audio-port"]',
    );
    const audioPortText = await audioPortValue.textContent();
    expect(audioPortText).toContain("8080");
    expect(audioPortText).toContain("(default)");

    // Check core.ws-url shows default value
    const _wsUrlRow = tauriPage.locator(
      '[data-testid="config-row-core.ws-url"]',
    );
    const wsUrlValue = tauriPage.locator(
      '[data-testid="config-value-core.ws-url"]',
    );
    const wsUrlText = await wsUrlValue.textContent();
    expect(wsUrlText).toContain("ws://127.0.0.1:7200");
    expect(wsUrlText).toContain("(default)");
  });

  test('should still show "not set" for env keys without defaults', async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    // Check xai.model shows "not set" (no default)
    const _xaiModelRow = tauriPage.locator(
      '[data-testid="config-row-xai.model"]',
    );
    const xaiModelValue = tauriPage.locator(
      '[data-testid="config-value-xai.model"]',
    );
    const xaiModelText = await xaiModelValue.textContent();
    expect(xaiModelText).toContain("not set");
  });

  test("should display voice dropdown for xai.voice key", async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const xaiVoiceRow = tauriPage.locator(
      '[data-testid="config-row-xai.voice"]',
    );
    await expect(xaiVoiceRow).toBeVisible();

    const valueDisplay = tauriPage.locator(
      '[data-testid="config-value-xai.voice"]',
    );
    await valueDisplay.click();

    const selectField = xaiVoiceRow.locator("select");
    await expect(selectField).toBeVisible();

    const options = selectField.locator("option");
    const optionCount = await options.count();
    expect(optionCount).toBeGreaterThanOrEqual(5);

    const cancelButton = xaiVoiceRow.locator("button", { hasText: "Cancel" });
    await cancelButton.click();

    await expect(selectField).not.toBeVisible();
  });

  test("should display DCS path rows with auto-detect button", async ({
    tauriPage,
  }) => {
    const settingsButton = tauriPage.getByRole("button", {
      name: "Settings",
      exact: true,
    });
    await settingsButton.click();

    const dcsInstallPathRow = tauriPage.locator(
      '[data-testid="config-row-dcs.install-path"]',
    );
    await expect(dcsInstallPathRow).toBeVisible();

    const dcsSavedGamesPathRow = tauriPage.locator(
      '[data-testid="config-row-dcs.saved-games-path"]',
    );
    await expect(dcsSavedGamesPathRow).toBeVisible();

    const dcsAutoDetectRow = tauriPage.locator(
      '[data-testid="config-row-dcs.auto-detect"]',
    );
    await expect(dcsAutoDetectRow).toBeVisible();
  });
});
