import { test, expect } from '../fixtures';

test.describe('Jarvis Launcher - Services Control', () => {
  test.beforeEach(async ({ tauriPage }) => {
    const statusButton = tauriPage.getByRole('button', { name: 'Status' });
    await statusButton.click();
  });

  test('should display Core Service with controls', async ({ tauriPage }) => {
    const coreLabel = tauriPage.locator('.process-item .label', { hasText: 'Core Service' });
    await expect(coreLabel).toBeVisible();

    const processItem = coreLabel.locator('..').locator('..');
    const startButton = processItem.locator('.control-btn.start');
    const stopButton = processItem.locator('.control-btn.stop');

    await expect(startButton).toBeVisible();
    await expect(stopButton).toBeVisible();
  });

  test('should display Agent Service with controls', async ({ tauriPage }) => {
    const agentLabel = tauriPage.locator('.process-item .label', { hasText: 'Agent Service' });
    await expect(agentLabel).toBeVisible();

    const processItem = agentLabel.locator('..').locator('..');
    const startButton = processItem.locator('.control-btn.start');
    const stopButton = processItem.locator('.control-btn.stop');

    await expect(startButton).toBeVisible();
    await expect(stopButton).toBeVisible();
  });

  test('should have Start enabled and Stop disabled when service is stopped', async ({ tauriPage }) => {
    const processItems = tauriPage.locator('.process-item');
    const count = await processItems.count();

    for (let i = 0; i < count; i++) {
      const item = processItems.nth(i);
      const statusValue = item.locator('.value');
      const statusText = await statusValue.textContent();

      if (statusText === 'Stopped') {
        const startButton = item.locator('.control-btn.start');
        const stopButton = item.locator('.control-btn.stop');

        await expect(startButton).not.toBeDisabled();
        await expect(stopButton).toBeDisabled();
      }
    }
  });

  test('should attempt to start Core Service when Start button is clicked', async ({ tauriPage }) => {
    const coreLabel = tauriPage.locator('.process-item .label', { hasText: 'Core Service' });
    const processItem = coreLabel.locator('..').locator('..');
    const startButton = processItem.locator('.control-btn.start');

    const isDisabled = await startButton.isDisabled();
    if (!isDisabled) {
      await startButton.click();
      
      await tauriPage.waitForTimeout(2000);
      
      const statusValue = processItem.locator('.value');
      const text = await statusValue.textContent();
      expect(['Running', 'Starting', 'Stopped', 'Failed'].some(s => text?.includes(s))).toBeTruthy();
    }
  });

  test('should stop Core Service when Stop button is clicked', async ({ tauriPage }) => {
    const coreLabel = tauriPage.locator('.process-item .label', { hasText: 'Core Service' });
    const processItem = coreLabel.locator('..').locator('..');
    const stopButton = processItem.locator('.control-btn.stop');

    const isDisabled = await stopButton.isDisabled();
    if (!isDisabled) {
      await stopButton.click();

      await expect(async () => {
        const statusValue = processItem.locator('.value');
        const text = await statusValue.textContent();
        expect(text === 'Stopped' || text === 'Stopping').toBeTruthy();
      }).toPass({ timeout: 10000 });
    }
  });
});
