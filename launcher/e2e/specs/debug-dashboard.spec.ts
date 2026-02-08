import { test, expect } from '../fixtures';

test.describe('Debug Overlay Dashboard', () => {
  test.beforeEach(async ({ tauriPage }) => {
    // Navigate to Debug Overlay tab
    await tauriPage.getByRole('button', { name: 'Debug Overlay' }).click();
  });

  test('should verify all 5 panels are present', async ({ tauriPage }) => {
    // 1. Jarvis Message Log
    await expect(tauriPage.getByRole('heading', { name: 'Jarvis Message Log' })).toBeVisible();
    
    // 2. PTT & Audio Status
    await expect(tauriPage.getByRole('heading', { name: 'PTT & Audio Status' })).toBeVisible();
    
    // 3. Dev Controls
    await expect(tauriPage.getByRole('heading', { name: 'Dev Controls' })).toBeVisible();
    
    // 4. Core State Inspector
    await expect(tauriPage.getByRole('heading', { name: 'Core State' })).toBeVisible();
    
    // 5. Agent Service Status
    await expect(tauriPage.getByRole('heading', { name: 'Agent Status' })).toBeVisible();
  });

  test('should verify Dev Controls are moved from Audio tab', async ({ tauriPage }) => {
    // Check they ARE in Debug tab
    await expect(tauriPage.getByRole('heading', { name: 'Dev Controls' })).toBeVisible();
    await expect(tauriPage.getByRole('button', { name: 'Press JarvisDirect' })).toBeVisible();

    // Check they are NOT in Audio tab
    await tauriPage.getByRole('button', { name: 'Audio & PTT' }).click();
    await expect(tauriPage.getByRole('heading', { name: 'Dev Controls' })).not.toBeVisible();
    await expect(tauriPage.getByRole('button', { name: 'Press JarvisDirect' })).not.toBeVisible();
  });

  test('should verify PTT & Audio Status panel content', async ({ tauriPage }) => {
    // Check for status items
    const panel = tauriPage.locator('.panel', { hasText: 'PTT & Audio Status' });
    await expect(panel.getByText('Capture Status')).toBeVisible();
    await expect(panel.getByText('PTT Active')).toBeVisible();
    await expect(panel.getByText('Active Channel')).toBeVisible();
  });
});
