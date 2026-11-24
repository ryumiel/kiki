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
      .getByRole("button", { name: "Services & startup", exact: true })
      .click();
  });
  test("renders resource sections and separates saved from applied", async ({
    tauriPage,
  }) => {
    await expect(
      tauriPage.getByRole("heading", {
        name: "Services & startup",
        exact: true,
      }),
    ).toBeVisible();
    const destination = (name: string) =>
      tauriPage.getByRole("button", { name, exact: true });
    await destination("DCS World").click();
    await expect(tauriPage.getByLabel("DCS Saved Games folder")).toBeVisible();
    await destination("VR overlay").click();
    await destination("Open desktop preview").click();
    await expect(
      tauriPage.getByText("Preview is open on Integration."),
    ).toBeVisible({ timeout: 15000 });
    await destination("AI provider").click();
    await expect(
      tauriPage.getByRole("combobox", { name: "AI provider", exact: true }),
    ).toBeFocused();
    await destination("VR overlay").click();
    await expect(tauriPage.getByText("Preview closed.")).toBeVisible({
      timeout: 15000,
    });
    await destination("Services & startup").click();
    const startup = tauriPage.getByLabel("Start services when Kiki opens");
    await startup.click();
    await expect(
      tauriPage.getByText(
        "Save will commit: Services & startup — Start services when Kiki opens.",
      ),
    ).toBeVisible();
    await startup.click();
    await expect(
      tauriPage.getByText("No pending shared settings changes."),
    ).toBeVisible();
    await tauriPage.getByText("Advanced", { exact: true }).click();
    for (const name of ["Runtime settings", "Environment"]) {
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
      .getByRole("button", { name: "Audio & speech", exact: true })
      .click();
    const input = tauriPage.getByLabel("Speech session timeout (seconds)", {
      exact: true,
    });
    await expect(input).toBeVisible();
    const original = await input.inputValue();
    const changed = original === "35" ? "36" : "35";
    await input.fill(changed);
    await tauriPage
      .getByRole("button", { name: "Save shared settings", exact: true })
      .click();
    await expect(
      tauriPage.getByText("speech_session_timeout_secs: restart required", {
        exact: true,
      }),
    ).toBeVisible();
    await expect(input).toHaveValue(changed);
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
      .getByRole("button", { name: "Audio & speech", exact: true })
      .click();
    const input = tauriPage.getByLabel("Speech session timeout (seconds)", {
      exact: true,
    });
    await expect(input).toBeVisible();
    const original = await input.inputValue();
    await input.fill(original === "36" ? "35" : "36");
    await tauriPage
      .getByRole("button", { name: "Reload Runtime settings", exact: true })
      .click();
    await expect(input).toHaveValue(original);
  });
  test("keeps credentials blank and temporary actions idle on section visits", async ({
    tauriPage,
  }) => {
    await tauriPage
      .getByRole("button", { name: "Dashboard", exact: true })
      .click();
    await tauriPage
      .getByRole("button", { name: "Configure AI provider" })
      .click();
    const selector = tauriPage.getByRole("combobox", {
      name: "AI provider",
      exact: true,
    });
    await expect(selector).toBeFocused();
    await selector.selectOption("grok");
    const credential = tauriPage.getByLabel("New Grok API key", {
      exact: true,
    });
    await expect(credential).toHaveValue("");
    expect(await tauriPage.textContent("body")).not.toMatch(
      /sk-[a-zA-Z0-9]{10,}/,
    );
    for (const [section, start, cancel] of [
      ["Audio & speech", "Start microphone test", "Stop microphone test"],
      ["Audio & speech", "Play sample", "Cancel sample"],
      ["Push-to-talk", "Listen for binding", "Cancel binding capture"],
      ["VR overlay", "Open desktop preview", "Cancel preview"],
      ["VR overlay", "Show demo in headset", "Cancel headset demo"],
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
