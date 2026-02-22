import { test, expect } from '../fixtures';

test.describe('Jarvis Launcher - Tab Navigation', () => {
  test('should display the Dashboard tab by default', async ({ tauriPage }) => {
    const dashboardTab = tauriPage.locator('.sidebar-nav button', { hasText: 'Dashboard' });
    await dashboardTab.click();

    const header = tauriPage.locator('h1');
    await expect(header).toHaveText('Jarvis');

    const systemStatusHeader = tauriPage.locator('h2', { hasText: 'System Status' });
    await expect(systemStatusHeader).toBeVisible();

    await expect(dashboardTab).toHaveClass(/active/);
  });

  test('should navigate to Settings tab', async ({ tauriPage }) => {
    const settingsButton = tauriPage.getByRole('button', { name: 'Settings', exact: true });
    await settingsButton.click();

    const settingsHeader = tauriPage.locator('h2', { hasText: 'Settings' });
    await expect(settingsHeader).toBeVisible();

    await expect(settingsButton).toHaveClass(/active/);
  });

  test('should navigate to Comms & Transcripts tab', async ({ tauriPage }) => {
    const commsButton = tauriPage.getByRole('button', { name: 'Comms & Transcripts' });
    await commsButton.click();

    const logHeader = tauriPage.locator('h2', { hasText: 'Jarvis Message Log' });
    await expect(logHeader).toBeVisible();

    await expect(commsButton).toHaveClass(/active/);
  });

  test('should navigate to Telemetry tab', async ({ tauriPage }) => {
    const telemetryButton = tauriPage.getByRole('button', { name: 'Telemetry' });
    await telemetryButton.click();

    const stateHeader = tauriPage.locator('h2', { hasText: 'Core State Inspector' });
    await expect(stateHeader).toBeVisible();

    await expect(telemetryButton).toHaveClass(/active/);
  });

  test('should return to Dashboard tab', async ({ tauriPage }) => {
    const dashboardButton = tauriPage.getByRole('button', { name: 'Dashboard' });
    await dashboardButton.click();

    const systemStatusHeader = tauriPage.locator('h2', { hasText: 'System Status' });
    await expect(systemStatusHeader).toBeVisible();

    await expect(dashboardButton).toHaveClass(/active/);
  });

  test('should display version tag', async ({ tauriPage }) => {
    const versionTag = tauriPage.locator('.version-tag');
    await expect(versionTag).toBeVisible();

    const versionText = await versionTag.textContent();
    expect(versionText).toMatch(/v\d+\.\d+\.\d+/);
  });

  test('should display DEV badge in dev mode', async ({ tauriPage }) => {
    const devBadge = tauriPage.locator('.dev-badge');
    await expect(devBadge).toBeVisible();

    const badgeText = await devBadge.textContent();
    expect(badgeText).toContain('DEV');
  });
});
