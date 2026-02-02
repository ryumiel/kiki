import { test, expect } from '../fixtures';

test.describe('Jarvis Launcher - Tab Navigation', () => {
  test('should display the Status tab by default', async ({ tauriPage }) => {
    const statusTab = tauriPage.locator('.tab-nav button', { hasText: 'Status' });
    await statusTab.click();

    const header = tauriPage.locator('h1');
    await expect(header).toHaveText('Jarvis Launcher');

    const systemStatusHeader = tauriPage.locator('h2', { hasText: 'System Status' });
    await expect(systemStatusHeader).toBeVisible();

    await expect(statusTab).toHaveClass(/active/);
  });

  test('should navigate to Settings tab', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings' });
    await settingsButton.click();

    const settingsHeader = tauriPage.locator('h2', { hasText: 'Settings' });
    await expect(settingsHeader).toBeVisible();

    await expect(settingsButton).toHaveClass(/active/);
  });

  test('should navigate to DCS Scripts tab', async ({ tauriPage }) => {
    const dcsButton = tauriPage.getByRole('button', { name: 'DCS Scripts' });
    await dcsButton.click();

    const dcsHeader = tauriPage.locator('h2', { hasText: 'DCS Integration' });
    await expect(dcsHeader).toBeVisible();

    await expect(dcsButton).toHaveClass(/active/);
  });

  test('should navigate to Audio & PTT tab', async ({ tauriPage }) => {
    const audioButton = tauriPage.getByRole('button', { name: 'Audio & PTT' });
    await audioButton.click();

    const audioHeader = tauriPage.locator('h2', { hasText: 'Audio Input' });
    await expect(audioHeader).toBeVisible();

    const pttHeader = tauriPage.locator('h2', { hasText: 'Push-To-Talk' });
    await expect(pttHeader).toBeVisible();

    await expect(audioButton).toHaveClass(/active/);
  });

  test('should navigate to Debug Overlay tab', async ({ tauriPage }) => {
    const overlayButton = tauriPage.getByRole('button', { name: 'Debug Overlay' });
    await overlayButton.click();

    const overlayHeader = tauriPage.locator('h2', { hasText: 'Debug Overlay' });
    await expect(overlayHeader).toBeVisible();

    await expect(overlayButton).toHaveClass(/active/);
  });

  test('should return to Status tab', async ({ tauriPage }) => {
    const statusButton = tauriPage.getByRole('button', { name: 'Status' });
    await statusButton.click();

    const systemStatusHeader = tauriPage.locator('h2', { hasText: 'System Status' });
    await expect(systemStatusHeader).toBeVisible();

    await expect(statusButton).toHaveClass(/active/);
  });
});
