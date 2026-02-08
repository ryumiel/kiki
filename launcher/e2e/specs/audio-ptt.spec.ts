import { test, expect } from '../fixtures';

test.describe('Jarvis Launcher - Audio & PTT', () => {
  test.beforeEach(async ({ tauriPage }) => {
    const audioButton = tauriPage.getByRole('button', { name: 'Audio & PTT' });
    await audioButton.click();
  });

  test('should display input device selector', async ({ tauriPage }) => {
    const inputSection = tauriPage.locator('.form-group', { hasText: 'Input Device' });
    const deviceSelector = inputSection.locator('select');
    
    await expect(deviceSelector).toBeVisible();

    const options = deviceSelector.locator('option');
    const count = await options.count();
    if (count > 0) {
      await expect(options.first()).not.toBeEmpty();
    }
  });

  test('should display output device selector', async ({ tauriPage }) => {
    const outputSection = tauriPage.locator('.form-group', { hasText: 'Output Device' });
    const deviceSelector = outputSection.locator('select');
    
    await expect(deviceSelector).toBeVisible();

    const options = deviceSelector.locator('option');
    await expect(deviceSelector).toBeVisible();
  });

  test('should display audio capture controls', async ({ tauriPage }) => {
    const startButton = tauriPage.locator('.control-btn.start', { hasText: 'Start Capture' });
    const stopButton = tauriPage.locator('.control-btn.stop', { hasText: 'Stop Capture' });

    await expect(startButton).toBeVisible();
    await expect(stopButton).toBeVisible();
  });

  test('should display PTT binding status', async ({ tauriPage }) => {
    const bindingLabel = tauriPage.locator('.label', { hasText: 'Current Binding' });
    await expect(bindingLabel).toBeVisible();

    const pttPressedLabel = tauriPage.locator('.label', { hasText: 'PTT Pressed' });
    await expect(pttPressedLabel).toBeVisible();
  });

  test('should display PTT control buttons', async ({ tauriPage }) => {
    const setPttButton = tauriPage.locator('.control-btn.start', { hasText: 'Set PTT Key' });
    const clearButton = tauriPage.locator('.control-btn.stop', { hasText: 'Clear Binding' });

    await expect(setPttButton).toBeVisible();
    await expect(clearButton).toBeVisible();
  });

  test('should show listening prompt when Set PTT Key is clicked', async ({ tauriPage }) => {
    const setPttButton = tauriPage.locator('.control-btn.start', { hasText: 'Set PTT Key' });
    const isDisabled = await setPttButton.isDisabled();

    if (!isDisabled) {
      await setPttButton.click();

      const listeningPrompt = tauriPage.getByText('Press any key or mouse button');
      await expect(listeningPrompt).toBeVisible({ timeout: 5000 });
    }
  });
});
