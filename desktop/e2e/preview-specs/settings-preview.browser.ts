import { expect, test } from "@playwright/test";

test("opens every visual state directly without native or network fallthrough", async ({
  page,
}) => {
  const errors: string[] = [];
  const scripts: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("request", (request) => {
    expect(new URL(request.url()).hostname).toBe("127.0.0.1");
    if (request.resourceType() === "script") scripts.push(request.url());
  });
  const scenarios = [
    "loading",
    "read-failure",
    "defaults",
    "ready",
    "edited",
    "pending-save",
    "stale-rejection",
    "unknown-save",
    "restart-required",
    "mixed-application",
  ];
  for (const scenario of scenarios) {
    await page.goto(`/?scenario=${scenario}`);
    await expect(
      page.getByRole("heading", { name: "Runtime settings", exact: true }),
    ).toBeVisible();
    const save = page.getByRole("button", { name: "Save Runtime settings" });
    if (
      [
        "loading",
        "read-failure",
        "pending-save",
        "stale-rejection",
        "unknown-save",
      ].includes(scenario)
    )
      await expect(save).toBeDisabled();
    else await expect(save).toBeEnabled();
    if (scenario === "read-failure")
      await expect(page.getByRole("alert")).toHaveText("Preview read failed");
    if (scenario === "defaults")
      await expect(
        page.getByText("Defaults — no saved configuration exists yet."),
      ).toBeVisible();
    if (scenario === "edited")
      await expect(
        page.getByLabel("audio.rio_volume", { exact: true }),
      ).toHaveValue("0.4");
    if (scenario === "stale-rejection")
      await expect(page.getByRole("alert")).toHaveText("stale_revision");
    if (scenario === "unknown-save")
      await expect(page.getByRole("alert")).toContainText(
        "Save outcome unknown",
      );
    if (scenario === "restart-required")
      await expect(page.getByRole("status")).toContainText("restart required");
    if (scenario === "mixed-application") {
      await expect(page.getByRole("status")).toContainText(
        "audio.rio_volume: applied",
      );
      await expect(page.getByRole("status")).toContainText(
        "vr.theme_preset: apply failed",
      );
    }
  }
  expect(errors).toEqual([]);
  expect(
    scripts.some((url) =>
      /SettingsModule|settingsHost|invoke|tauri|test-support/.test(url),
    ),
  ).toBe(false);
});

test("edits shared fields, resets scenario state and renders both host styles", async ({
  page,
}) => {
  await page.goto("/?scenario=ready");
  const volume = page.getByLabel("audio.rio_volume", { exact: true });
  await volume.fill("0.3");
  await page.getByRole("button", { name: "Save Runtime settings" }).click();
  await expect(page.getByRole("status")).toContainText("Saved.");
  await page.getByRole("button", { name: "Reset scenario" }).click();
  await expect(volume).toHaveValue("1");
  await expect(page.getByRole("status")).toHaveCount(0);
  await volume.fill("0.2");
  await page.getByLabel("Scenario", { exact: true }).selectOption("edited");
  await expect(volume).toHaveValue("0.4");
  await page.getByLabel("Scenario", { exact: true }).selectOption("ready");
  await expect(volume).toHaveValue("1");
  for (const host of ["frontend", "integration"]) {
    await volume.fill("0.6");
    await page.getByLabel("Host", { exact: true }).selectOption(host);
    await expect(volume).toHaveValue("1");
    const wrapper = page.locator(`[data-preview-host="${host}"]`);
    await expect(
      wrapper.getByRole("region", { name: "Runtime settings" }),
    ).toBeVisible();
    await expect(wrapper.locator(".panel")).toHaveCSS("border-radius", "8px");
    if (host === "frontend")
      await expect(wrapper).toHaveCSS("font-size", "14px");
  }
});
