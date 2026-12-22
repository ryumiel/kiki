import { expect, test } from "../fixtures";
import { checkPersistence, openSettings } from "../shared-settings";

async function getVrHealth(tauriPage: import("@playwright/test").Page) {
  return tauriPage.evaluate(async () => {
    const win = window as unknown as {
      __TAURI_INTERNALS__?: {
        invoke?: (cmd: string) => Promise<unknown>;
      };
    };
    if (!win.__TAURI_INTERNALS__?.invoke) {
      throw new Error("Tauri invoke bridge is unavailable");
    }
    return await win.__TAURI_INTERNALS__.invoke("get_vr_health");
  });
}

test.describe("Integration - VR overlay", () => {
  test.beforeEach(async ({ tauriPage }) => {
    await openSettings(tauriPage, "VR overlay");
  });

  test("offers overlay placement and widget controls", async ({
    tauriPage,
  }) => {
    await expect(
      tauriPage.getByRole("heading", { name: "Overlay preferences" }),
    ).toBeVisible();
    for (const label of [
      "Horizontal safe zone (degrees)",
      "Overlay distance (metres)",
      "Overlay vertical offset (metres)",
    ]) {
      await expect(tauriPage.getByLabel(label, { exact: true })).toBeEditable();
    }
    for (const widget of ["subtitle", "Communications card", "checklist"]) {
      await expect(
        tauriPage.getByLabel(`${widget} enabled`, { exact: true }),
      ).toBeVisible();
      await expect(
        tauriPage.getByLabel(`${widget} anchor`, { exact: true }),
      ).toBeEditable();
    }
  });

  test("persists the overlay theme only after Save shared settings", async ({
    tauriPage,
  }) => {
    await checkPersistence(tauriPage, "VR overlay", "Overlay theme", [
      "cockpit",
      "dark",
    ]);
  });

  test("offers desktop preview and headset demo without launching either", async ({
    tauriPage,
  }) => {
    for (const name of ["Open desktop preview", "Show demo in headset"]) {
      await expect(
        tauriPage.getByRole("button", { name, exact: true }),
      ).toBeVisible();
    }
  });

  test("reports VR observations as explicit diagnostics", async ({
    tauriPage,
  }) => {
    const health = (await getVrHealth(tauriPage)) as Record<string, unknown>;
    expect(typeof health.producer_available).toBe("boolean");
    expect(typeof health.producer_alive).toBe("boolean");
    for (const key of [
      "snapshot_age_ms",
      "last_payload_age_ms",
      "last_publication_age_ms",
    ]) {
      expect(health[key] === null || typeof health[key] === "number").toBe(
        true,
      );
    }

    await tauriPage
      .getByRole("button", { name: "System Health", exact: true })
      .click();
    await tauriPage.locator("summary", { hasText: "Advisories" }).click();
    const consumer = tauriPage.locator(".system-health-check-item", {
      hasText: "VR Consumer Observation",
    });
    await expect(consumer).toBeVisible();
    await expect(consumer).toContainText("Unknown in Protocol v4");
  });
});
