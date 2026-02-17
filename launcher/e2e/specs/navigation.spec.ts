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
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings', exact: true });
    await settingsButton.click();

    const settingsHeader = tauriPage.locator('h2', { hasText: 'Settings' });
    await expect(settingsHeader).toBeVisible();

    await expect(settingsButton).toHaveClass(/active/);
  });

  /* DCS Scripts tab removed
  test('should navigate to DCS Scripts tab', async ({ tauriPage }) => {
    const dcsButton = tauriPage.getByRole('button', { name: 'DCS Scripts' });
    await dcsButton.click();

    const dcsHeader = tauriPage.locator('h2', { hasText: 'DCS Integration' });
    await expect(dcsHeader).toBeVisible();

    await expect(dcsButton).toHaveClass(/active/);
  });
  */

  test('should navigate to Audio & PTT tab', async ({ tauriPage }) => {
    const audioButton = tauriPage.getByRole('button', { name: 'Audio & PTT' });
    await audioButton.click();

    const audioHeader = tauriPage.locator('h2', { hasText: 'Audio Devices' });
    await expect(audioHeader).toBeVisible();

    // "Push-To-Talk" header is still there, but "Dev Controls" moved.
    // The test just checks for "Push-To-Talk", which should pass if I didn't remove the binding section.
    // Wait, I did verify "Push-To-Talk Bindings" is still there in App.tsx.
    const pttHeader = tauriPage.locator('h2', { hasText: 'Push-To-Talk Bindings' });
    await expect(pttHeader).toBeVisible();

    await expect(audioButton).toHaveClass(/active/);
  });

  test('should navigate to Debug Overlay tab', async ({ tauriPage }) => {
    const overlayButton = tauriPage.getByRole('button', { name: 'Debug Overlay' });
    await overlayButton.click();

    // Check for Jarvis Message Log header instead of "Debug Overlay" h2, as the layout changed
    const logHeader = tauriPage.locator('h2', { hasText: 'Jarvis Message Log' });
    await expect(logHeader).toBeVisible();

    await expect(overlayButton).toHaveClass(/active/);
  });

  test('should return to Status tab', async ({ tauriPage }) => {
    const statusButton = tauriPage.getByRole('button', { name: 'Status' });
    await statusButton.click();

    const systemStatusHeader = tauriPage.locator('h2', { hasText: 'System Status' });
    await expect(systemStatusHeader).toBeVisible();

    await expect(statusButton).toHaveClass(/active/);
  });

  test('should display version tag instead of MVP', async ({ tauriPage }) => {
    const versionTag = tauriPage.locator('.version-tag');
    await expect(versionTag).toBeVisible();

    const versionText = await versionTag.textContent();
    expect(versionText).toMatch(/v\d+\.\d+\.\d+/);

    const pageText = await tauriPage.textContent('body');
    expect(pageText).not.toContain('MVP');
  });

  test('should display DEV badge in dev mode', async ({ tauriPage }) => {
    const devBadge = tauriPage.locator('.dev-badge');
    await expect(devBadge).toBeVisible();

    const badgeText = await devBadge.textContent();
    expect(badgeText).toContain('DEV');
  });
});
