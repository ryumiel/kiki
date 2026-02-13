import { test, expect } from '../fixtures';

test.describe('Jarvis Launcher - Settings Config Panel', () => {
  test('should load config panel with all keys visible', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const settingsHeader = tauriPage.locator('h2', { hasText: 'Settings' });
    await expect(settingsHeader).toBeVisible();

    const keyRows = tauriPage.locator('.settings-tab > .panel > div > div > div:has-text("xai.")');
    const rowCount = await tauriPage.locator('.settings-tab .panel').locator('div').filter({ hasText: /^[a-z]+\.[a-z-]+$/ }).count();
    expect(rowCount).toBeGreaterThanOrEqual(14);

    const xaiApiKeyRow = tauriPage.locator('div', { hasText: 'xai.api-key' });
    await expect(xaiApiKeyRow).toBeVisible();

    const dcsAutoDetectRow = tauriPage.locator('div', { hasText: 'dcs.auto-detect' });
    await expect(dcsAutoDetectRow).toBeVisible();

    const servicesStartOnBootRow = tauriPage.locator('div', { hasText: 'services.start-on-boot' });
    await expect(servicesStartOnBootRow).toBeVisible();
  });

  test('should display category headers', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const apiKeysHeader = tauriPage.locator('h3', { hasText: /API Keys & Secrets/i });
    await expect(apiKeysHeader).toBeVisible();

    const voiceModelHeader = tauriPage.locator('h3', { hasText: /Voice & Model/i });
    await expect(voiceModelHeader).toBeVisible();

    const dcsHeader = tauriPage.locator('h3', { hasText: /DCS Paths/i });
    await expect(dcsHeader).toBeVisible();

    const servicesHeader = tauriPage.locator('h3', { hasText: /Services/i });
    await expect(servicesHeader).toBeVisible();
  });

  test('should edit non-secret key and save changes', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const xaiModelRow = tauriPage.locator('div').filter({ hasText: /xai\.model/ }).first();
    const valueDisplay = xaiModelRow.locator('div').filter({ hasText: /^[^xai]/ }).nth(1);
    await valueDisplay.click();

    const inputField = xaiModelRow.locator('input[type="text"]');
    await expect(inputField).toBeVisible();

    await inputField.fill('grok-3');

    const saveButton = xaiModelRow.locator('button', { hasText: 'Save' });
    await saveButton.click();

    await expect(inputField).not.toBeVisible();

    const updatedValue = xaiModelRow.locator('div').filter({ hasText: 'grok-3' });
    await expect(updatedValue).toBeVisible();
  });

  test('should cancel edit and preserve original value', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const xaiVoiceRow = tauriPage.locator('div').filter({ hasText: /xai\.voice/ }).first();
    const valueDisplay = xaiVoiceRow.locator('div').nth(1);

    const originalValueText = await valueDisplay.textContent();

    await valueDisplay.click();

    const selectField = xaiVoiceRow.locator('select');
    await expect(selectField).toBeVisible();

    const cancelButton = xaiVoiceRow.locator('button', { hasText: 'Cancel' });
    await cancelButton.click();

    await expect(selectField).not.toBeVisible();

    const restoredValue = xaiVoiceRow.locator('div').nth(1);
    const restoredValueText = await restoredValue.textContent();
    expect(restoredValueText).toBe(originalValueText);
  });

  test('should mask secret keys and not display full values', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const apiKeysSection = tauriPage.locator('h3', { hasText: /API Keys & Secrets/i });
    await expect(apiKeysSection).toBeVisible();

    const pageText = await tauriPage.textContent('body');
    const fullKeyPattern = /sk-[a-zA-Z0-9]{10,}/;
    expect(pageText).not.toMatch(fullKeyPattern);

    const xaiApiKeyRow = tauriPage.locator('div').filter({ hasText: /xai\.api-key/ }).first();
    const valueDisplay = xaiApiKeyRow.locator('div').nth(1);
    const valueText = await valueDisplay.textContent();

    expect(valueText).toMatch(/not set|^\*+$|masked/i);
  });

  test('should handle boolean key editing with dropdown', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const boolKeyRow = tauriPage.locator('div').filter({ hasText: /services\.start-on-boot/ }).first();
    const valueDisplay = boolKeyRow.locator('div').nth(1);
    await valueDisplay.click();

    const selectField = boolKeyRow.locator('select');
    await expect(selectField).toBeVisible();

    const options = selectField.locator('option');
    const optionCount = await options.count();
    expect(optionCount).toBeGreaterThanOrEqual(2);

    const cancelButton = boolKeyRow.locator('button', { hasText: 'Cancel' });
    await cancelButton.click();

    await expect(selectField).not.toBeVisible();
  });

  test('should display instruction text', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const instructionText = tauriPage.locator('p', { hasText: /Click any value to edit/ });
    await expect(instructionText).toBeVisible();
  });

  test('should display default values for env keys with known defaults', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    // Check agent.ws-port shows default value
    const wsPortRow = tauriPage.locator('div').filter({ hasText: /agent\.ws-port/ }).first();
    const wsPortValue = wsPortRow.locator('div').nth(1);
    const wsPortText = await wsPortValue.textContent();
    expect(wsPortText).toContain('7210');
    expect(wsPortText).toContain('(default)');

    // Check agent.audio-port shows default value
    const audioPortRow = tauriPage.locator('div').filter({ hasText: /agent\.audio-port/ }).first();
    const audioPortValue = audioPortRow.locator('div').nth(1);
    const audioPortText = await audioPortValue.textContent();
    expect(audioPortText).toContain('8080');
    expect(audioPortText).toContain('(default)');

    // Check core.ws-url shows default value
    const wsUrlRow = tauriPage.locator('div').filter({ hasText: /core\.ws-url/ }).first();
    const wsUrlValue = wsUrlRow.locator('div').nth(1);
    const wsUrlText = await wsUrlValue.textContent();
    expect(wsUrlText).toContain('ws://127.0.0.1:7200');
    expect(wsUrlText).toContain('(default)');
  });

  test('should still show "not set" for env keys without defaults', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    // Check xai.model shows "not set" (no default)
    const xaiModelRow = tauriPage.locator('div').filter({ hasText: /xai\.model/ }).first();
    const xaiModelValue = xaiModelRow.locator('div').nth(1);
    const xaiModelText = await xaiModelValue.textContent();
    expect(xaiModelText).toContain('not set');
  });

  test('should display voice dropdown for xai.voice key', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const xaiVoiceRow = tauriPage.locator('div').filter({ hasText: /xai\.voice/ }).first();
    await expect(xaiVoiceRow).toBeVisible();

    const valueDisplay = xaiVoiceRow.locator('div').nth(1);
    await valueDisplay.click();

    const selectField = xaiVoiceRow.locator('select');
    await expect(selectField).toBeVisible();

    const options = selectField.locator('option');
    const optionCount = await options.count();
    expect(optionCount).toBeGreaterThanOrEqual(5);

    const cancelButton = xaiVoiceRow.locator('button', { hasText: 'Cancel' });
    await cancelButton.click();

    await expect(selectField).not.toBeVisible();
  });

  test('should display DCS path rows with auto-detect button', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const dcsInstallPathRow = tauriPage.locator('div').filter({ hasText: /dcs\.install-path/ }).first();
    await expect(dcsInstallPathRow).toBeVisible();

    const dcsSavedGamesPathRow = tauriPage.locator('div').filter({ hasText: /dcs\.saved-games-path/ }).first();
    await expect(dcsSavedGamesPathRow).toBeVisible();

    const dcsAutoDetectRow = tauriPage.locator('div').filter({ hasText: /dcs\.auto-detect/ }).first();
    await expect(dcsAutoDetectRow).toBeVisible();
  });
});
