import { expect, test } from "../fixtures";

test.describe("Debug Overlay Dashboard", () => {
  test.beforeEach(async ({ tauriPage }) => {
    // Navigate to Comms & Transcripts tab
    await tauriPage
      .getByRole("button", { name: "Comms & Transcripts" })
      .click();
  });

  test("should verify Kiki Message Log is present", async ({ tauriPage }) => {
    // 1. Kiki Message Log
    await expect(
      tauriPage.getByRole("heading", { name: "Kiki Message Log" }),
    ).toBeVisible();
  });

  test("should verify Dev Controls are moved to Comms tab", async ({
    tauriPage,
  }) => {
    // Check they ARE in Comms tab
    await tauriPage
      .getByRole("button", { name: "Show Dev PTT Controls" })
      .click();
    await expect(
      tauriPage.getByRole("heading", { name: "Dev PTT Controls" }),
    ).toBeVisible();
    await expect(
      tauriPage.getByRole("button", { name: "Press TX4" }),
    ).toBeVisible();

    // Check they are NOT in Settings tab
    await tauriPage.getByRole("button", { name: "Audio & speech" }).click();
    await expect(
      tauriPage.getByRole("heading", { name: "Dev PTT Controls" }),
    ).not.toBeVisible();
    await expect(
      tauriPage.getByRole("button", { name: "Press TX4" }),
    ).not.toBeVisible();
  });
});
