import { expect, test } from "@playwright/test";

test("actual host admits Start before provider readiness and dispatches scoped PTT release", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/conversation-host.html");
  const start = page.getByRole("button", { name: "Start", exact: true });
  const ptt = page.getByRole("button", { name: "PTT", exact: true });
  await expect(start).toBeEnabled();
  await expect(ptt).toBeDisabled();
  await start.click();
  await expect(page.getByLabel("Transport log")).toHaveText(
    "reserve:start | begin:start",
  );
  await expect(page.locator(".client-status")).toContainText(
    "Provider unavailable",
  );
  await expect(ptt).toBeDisabled();
  await page.getByRole("button", { name: "Provider ready" }).click();
  await expect(ptt).toBeEnabled();
  await ptt.focus();
  await page.keyboard.down("Space");
  await expect(page.locator("ion-button.client-ptt")).toHaveText(
    "Transmitting…",
  );
  await page.keyboard.up("Space");
  await expect(page.locator("ion-button.client-ptt")).toHaveText(
    "Hold to talk",
  );
  await expect(page.getByLabel("Transport log")).toContainText(
    "reserve:press | begin:press | cleanup:press",
  );
  await ptt.hover();
  await page.mouse.down();
  await expect(page.locator("ion-button.client-ptt")).toHaveText(
    "Transmitting…",
  );
  await page.mouse.up();
  await expect(page.locator("ion-button.client-ptt")).toHaveText(
    "Hold to talk",
  );
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.getByRole("button", { name: "Done", exact: true }).click();
  await expect(page.getByRole("dialog")).not.toBeVisible();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).not.toBeVisible();
  await page.getByRole("button", { name: "End", exact: true }).click();
  await expect(start).toBeEnabled();
  await expect(page.getByLabel("Transport log")).toContainText("end");
  expect(errors).toEqual([]);
});
