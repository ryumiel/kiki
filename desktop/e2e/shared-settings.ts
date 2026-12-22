import type { Page } from "@playwright/test";
import { expect } from "./fixtures";

export async function openSettings(page: Page, destination: string) {
  // Integration starts in the tray; a visible window can acquire a session.
  await page.evaluate(async () => {
    const win = window as unknown as {
      __TAURI_INTERNALS__: { invoke: (command: string) => Promise<void> };
    };
    await win.__TAURI_INTERNALS__.invoke("show_window");
  });
  await page.getByRole("button", { name: destination, exact: true }).click();
}

export async function checkPersistence(
  page: Page,
  destination: string,
  label: string,
  alternatives: [string, string],
) {
  const panel = page.getByRole("region", { name: "Runtime settings" });
  const input = panel.getByLabel(label, { exact: true });
  const reload = panel.getByRole("button", { name: "Reload Runtime settings" });
  const save = panel.getByRole("button", { name: "Save shared settings" });
  const clean = panel.getByText("No pending shared settings changes.");
  const dirty = panel.getByText(`Save will commit: ${destination} — ${label}.`);
  const revision = panel.getByText(/^Saved revision: \S+/);
  await expect(input).toBeEditable();
  const original = await input.inputValue();
  const changed =
    original === alternatives[0] ? alternatives[1] : alternatives[0];

  let attemptedSave = false;
  try {
    await input.fill(changed);
    await expect(dirty).toBeVisible();
    await reload.click();
    await expect(input).toHaveValue(original);
    await expect(clean).toBeVisible();

    await input.fill(changed);
    await expect(dirty).toBeVisible();
    attemptedSave = true;
    await save.click();
    await expect(clean).toBeVisible();
    await expect(revision).toBeVisible();
    await expect(input).toHaveValue(changed);

    // Make reload observable even if the committed draft is still mounted.
    await input.fill(original);
    await expect(dirty).toBeVisible();
    await reload.click();
    await expect(input).toHaveValue(changed);
    await expect(clean).toBeVisible();
  } finally {
    // Reconcile even if the save succeeded but its confirmation failed.
    await reload.click();
    await expect(reload).toBeEnabled();
    if (attemptedSave || (await input.inputValue()) !== original) {
      await input.fill(original);
      await save.click();
      await expect(clean).toBeVisible();
      await expect(revision).toBeVisible();
      await page.reload();
      await openSettings(page, destination);
    }
    await expect(input).toHaveValue(original);
  }
}
