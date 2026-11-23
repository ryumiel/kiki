import { expect, test } from "../fixtures";

test.describe("Integration-owned shared settings", () => {
  test.beforeEach(async ({ tauriPage }) => {
    // Integration starts in the tray. Opening its window establishes a visible
    // presentation before Settings can acquire a session.
    await tauriPage.evaluate(async () => {
      const { invoke } = (
        window as unknown as {
          __TAURI_INTERNALS__: { invoke: (command: string) => Promise<void> };
        }
      ).__TAURI_INTERNALS__;
      await invoke("show_window");
    });
    await tauriPage
      .getByRole("button", { name: "Runtime", exact: true })
      .click();
  });
  test("renders resource sections and separates saved from applied", async ({
    tauriPage,
  }) => {
    await expect(
      tauriPage.getByRole("heading", { name: "Runtime", exact: true }),
    ).toBeVisible();
    for (const name of [
      "Runtime settings",
      "Environment",
      "Legacy runtime credential",
    ]) {
      await expect(
        tauriPage.getByRole("region", { name, exact: true }),
      ).toBeVisible();
    }
    await tauriPage
      .getByRole("button", { name: "Push-to-talk", exact: true })
      .click();
    await expect(
      tauriPage.getByRole("region", { name: "Aircraft PTT bindings" }),
    ).toBeVisible();
    await expect(
      tauriPage.getByText(
        "Saving configuration and applying it to the runtime are separate operations.",
      ),
    ).toBeVisible();
  });
  test("saves a restart-required preference and restores its original value", async ({
    tauriPage,
  }) => {
    await tauriPage
      .getByText("Other runtime settings", { exact: true })
      .click();
    const input = tauriPage.getByLabel("xai.model", { exact: true });
    await expect(input).toBeVisible();
    const original = await input.inputValue();
    await input.fill("grok-3");
    await tauriPage
      .getByRole("button", { name: "Save shared settings", exact: true })
      .click();
    await expect(
      tauriPage.getByText("xai.model: restart required", { exact: true }),
    ).toBeVisible();
    await expect(input).toHaveValue("grok-3");
    await input.fill(original);
    await tauriPage
      .getByRole("button", { name: "Save shared settings", exact: true })
      .click();
    await expect(input).toHaveValue(original);
  });
  test("reload discards an unsaved draft without persisting it", async ({
    tauriPage,
  }) => {
    await tauriPage
      .getByText("Other runtime settings", { exact: true })
      .click();
    const input = tauriPage.getByLabel("xai.voice", { exact: true });
    await expect(input).toBeVisible();
    const original = await input.inputValue();
    await input.fill("Eve");
    await tauriPage
      .getByRole("button", { name: "Reload Runtime settings", exact: true })
      .click();
    await expect(input).toHaveValue(original);
  });
  test("keeps credentials blank and temporary actions idle on section visits", async ({
    tauriPage,
  }) => {
    const credential = tauriPage.getByLabel("New legacy runtime credential", {
      exact: true,
    });
    await expect(credential).toHaveValue("");
    expect(await tauriPage.textContent("body")).not.toMatch(
      /sk-[a-zA-Z0-9]{10,}/,
    );
    for (const [section, start, cancel] of [
      ["Audio", "Start microphone test", "Stop microphone test"],
      ["Audio", "Play sample", "Cancel sample"],
      ["Push-to-talk", "Listen for binding", "Cancel binding capture"],
      ["Runtime", "Open desktop preview", "Cancel preview"],
      ["Runtime", "Show demo in headset", "Cancel headset demo"],
    ]) {
      await tauriPage
        .getByRole("button", { name: section, exact: true })
        .click();
      await expect(
        tauriPage.getByRole("button", { name: start, exact: true }),
      ).toBeVisible();
      await expect(
        tauriPage.getByRole("button", { name: cancel, exact: true }),
      ).toHaveCount(0);
    }
  });
});
