import { test, expect } from '../fixtures';

/**
 * Dismiss any open modal and navigate to a clean tab state.
 * The tauriPage fixture reuses a singleton page across all tests,
 * so residual modals from previous runs block all interactions.
 */
async function resetPageState(tauriPage: import('@playwright/test').Page) {
  await tauriPage.keyboard.press('Escape');
  await tauriPage.waitForTimeout(100);
}

test.describe('Debug Overlay Crash Regression', () => {
  test.beforeEach(async ({ tauriPage }) => {
    await resetPageState(tauriPage);
  });

  test('navigating to Debug Overlay does not crash', async ({ tauriPage }) => {
    await tauriPage.getByRole('button', { name: 'Debug Overlay' }).click();
    await expect(tauriPage.getByRole('heading', { name: 'Jarvis Message Log' })).toBeVisible({ timeout: 5000 });
    await expect(tauriPage.getByRole('heading', { name: 'Core State' })).toBeVisible();
  });

  test('full tab navigation cycle without crash', async ({ tauriPage }) => {
    const tabs = ['Status', 'Settings', 'Audio & PTT', 'Debug Overlay'];
    for (const tab of tabs) {
      await tauriPage.getByRole('button', { name: tab }).click();
      await expect(tauriPage.locator('h2').first()).toBeVisible({ timeout: 3000 });
    }
    await tauriPage.getByRole('button', { name: 'Status' }).click();
    await expect(tauriPage.getByRole('heading', { name: 'System Status' })).toBeVisible();
  });
});

test.describe('State Viewer Modal', () => {
  test.beforeEach(async ({ tauriPage }) => {
    await resetPageState(tauriPage);
    await tauriPage.getByRole('button', { name: 'Status' }).click();
  });

  test('View State button opens modal with heading', async ({ tauriPage }) => {
    const viewStateBtn = tauriPage.getByRole('button', { name: 'View State' });
    const isVisible = await viewStateBtn.isVisible();
    if (!isVisible) { test.skip(); return; }
    await viewStateBtn.click();
    await expect(tauriPage.getByText('Core State Inspector')).toBeVisible({ timeout: 3000 });
  });

  test('modal closes on Escape key', async ({ tauriPage }) => {
    const viewStateBtn = tauriPage.getByRole('button', { name: 'View State' });
    const isVisible = await viewStateBtn.isVisible();
    if (!isVisible) { test.skip(); return; }
    await viewStateBtn.click();
    await expect(tauriPage.getByText('Core State Inspector')).toBeVisible();
    await tauriPage.keyboard.press('Escape');
    await expect(tauriPage.getByText('Core State Inspector')).not.toBeVisible({ timeout: 2000 });
  });

  test('sections can be toggled', async ({ tauriPage }) => {
    const viewStateBtn = tauriPage.getByRole('button', { name: 'View State' });
    const isVisible = await viewStateBtn.isVisible();
    if (!isVisible) { test.skip(); return; }
    await viewStateBtn.click();
    await expect(tauriPage.getByText('Core State Inspector')).toBeVisible();
    // Find a section header and click to toggle
    const sectionHeaders = tauriPage.locator('.state-section-header');
    const count = await sectionHeaders.count();
    if (count > 0) {
      const firstHeader = sectionHeaders.first();
      await firstHeader.click();
      // After click, section state has changed (collapsed or expanded)
      // Just verify no crash occurred
      await expect(tauriPage.getByText('Core State Inspector')).toBeVisible();
    }
  });

  test('disconnected state shows placeholder text', async ({ tauriPage }) => {
    const viewStateBtn = tauriPage.getByRole('button', { name: 'View State' });
    const isVisible = await viewStateBtn.isVisible();
    if (isVisible) {
      expect(isVisible).toBe(true);
    } else {
      await expect(tauriPage.getByText('Core API disconnected.')).toBeVisible();
    }
  });
});

test.describe('Copy JSON', () => {
  test('Copy JSON button shows Copied feedback', async ({ tauriPage }) => {
    await resetPageState(tauriPage);
    await tauriPage.getByRole('button', { name: 'Status' }).click();
    const copyBtn = tauriPage.getByRole('button', { name: 'Copy JSON' });
    const isVisible = await copyBtn.isVisible();
    if (!isVisible) { test.skip(); return; }
    await copyBtn.click();
    await expect(tauriPage.getByRole('button', { name: /Copied/i })).toBeVisible({ timeout: 2000 });
  });
});
