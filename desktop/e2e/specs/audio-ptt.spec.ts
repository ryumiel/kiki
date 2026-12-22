import { expect, test } from "../fixtures";
import { checkPersistence, openSettings } from "../shared-settings";

test.describe("Integration - Audio & speech", () => {
  test.beforeEach(async ({ tauriPage }) => {
    await openSettings(tauriPage, "Audio & speech");
  });

  test("offers system defaults for both Integration devices", async ({
    tauriPage,
  }) => {
    await expect(
      tauriPage.getByRole("heading", {
        name: "Audio devices, volume and recognition",
      }),
    ).toBeVisible();
    for (const name of [
      "Integration input device",
      "Integration output device",
    ]) {
      const device = tauriPage.getByRole("combobox", { name });
      await expect(device).toBeEnabled();
      await expect(
        device.getByRole("option", { name: "System default" }),
      ).toHaveCount(1);
    }
  });

  test("offers five editable volume percentages", async ({ tauriPage }) => {
    const volumes = tauriPage.getByRole("group", { name: "Volume (%)" });
    for (const lane of ["Input", "Output", "Rio", "Effects", "System"]) {
      const field = volumes.getByLabel(`${lane} volume`);
      await expect(field).toBeEditable();
      await expect(field).toHaveAttribute("inputmode", "decimal");
    }
  });

  test("keeps microphone and sample tests idle until selections are made", async ({
    tauriPage,
  }) => {
    await expect(
      tauriPage.getByLabel("Test microphone", { exact: true }),
    ).toHaveValue("");
    await expect(
      tauriPage.getByRole("button", { name: "Start microphone test" }),
    ).toBeDisabled();
    const sample = tauriPage.getByRole("region", { name: "Sample playback" });
    await expect(sample.getByRole("combobox")).toHaveCount(2);
    await expect(
      sample.getByRole("button", { name: "Play sample" }),
    ).toBeDisabled();
  });

  test("persists input volume only after Save shared settings", async ({
    tauriPage,
  }) => {
    await checkPersistence(tauriPage, "Audio & speech", "Input volume", [
      "75",
      "50",
    ]);
  });
});

test.describe("Integration - Push-to-talk", () => {
  test.beforeEach(async ({ tauriPage }) => {
    await openSettings(tauriPage, "Push-to-talk");
  });

  test("separates global and aircraft TX slot assignments", async ({
    tauriPage,
  }) => {
    await expect(tauriPage.getByLabel("PTT enabled")).toBeVisible();
    for (const context of ["Global", "Aircraft"]) {
      for (const slot of ["TX1", "TX2", "TX3", "TX4"]) {
        await expect(
          tauriPage.getByLabel(`${context} ${slot} assigned`),
        ).toBeVisible();
      }
    }
    await expect(
      tauriPage.getByRole("button", { name: "Save Aircraft PTT bindings" }),
    ).toBeVisible();
  });

  test("requires controller selection before listening for an aircraft binding", async ({
    tauriPage,
  }) => {
    const capture = tauriPage.getByRole("group", {
      name: "Capture a PTT binding",
    });
    await expect(
      capture.getByRole("combobox", { name: "Controller" }),
    ).toHaveValue("");
    await expect(
      capture.getByRole("combobox", { name: "PTT slot" }).locator("option"),
    ).toHaveText(["TX1", "TX2", "TX3", "TX4"]);
    await expect(
      capture.getByRole("button", { name: "Listen for binding" }),
    ).toBeDisabled();
    await expect(
      capture.getByText(/Press a button on the selected controller/),
    ).toBeVisible();
  });
});
