import { expect, test } from "@playwright/test";

test("actual host admits Start before provider readiness and dispatches scoped PTT release", async ({
  page,
  viewport,
}) => {
  if (viewport?.width === 390) {
    await page.setViewportSize({ width: 390, height: 844 });
  }
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/conversation-host.html");
  const start = page.getByRole("button", { name: "Start", exact: true });
  const ptt = page.getByRole("button", { name: "PTT", exact: true });
  const end = page.getByRole("button", { name: "End", exact: true });
  const log = page.getByLabel("Transport log");
  const hint = page.locator(".client-control-hint");
  const startHint = "Start a session to use push-to-talk";
  const holdHint = "Hold the button while speaking";
  const startCalls = "reserve:start | begin:start";
  const pressCalls = "reserve:press | begin:press | cleanup:press";
  async function expectHint(text: string) {
    await expect(hint).toHaveText(text);
    await expect(hint).toBeInViewport({ ratio: 1 });
  }

  await expect(start).toBeEnabled();
  await expect(ptt).toBeDisabled();
  await expectHint(startHint);
  await start.click();
  await expect(log).toHaveText(startCalls);
  await expect(page.locator(".client-status")).toContainText(
    "Provider unavailable",
  );
  await expect(start).toBeDisabled();
  await expect(ptt).toBeDisabled();
  await expect(end).toBeEnabled();
  await expectHint("Session active. Voice provider unavailable.");
  await page.getByRole("button", { name: "Provider ready" }).click();
  await expect(ptt).toBeEnabled();
  await expect(start).toBeDisabled();
  await expectHint(holdHint);
  await expect(log).toHaveText(startCalls);
  await ptt.focus();
  await page.keyboard.down("Space");
  await expect(page.locator("ion-button.client-ptt")).toHaveText(
    "Transmitting…",
  );
  await expectHint("Release to stop transmitting");
  await expect(log).toHaveText(`${startCalls} | reserve:press | begin:press`);
  await page.keyboard.up("Space");
  await expect(page.locator("ion-button.client-ptt")).toHaveText(
    "Hold to talk",
  );
  await expectHint(holdHint);
  await expect(log).toHaveText(`${startCalls} | ${pressCalls}`);
  await ptt.hover();
  await page.mouse.down();
  await expect(page.locator("ion-button.client-ptt")).toHaveText(
    "Transmitting…",
  );
  await expectHint("Release to stop transmitting");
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
  await expect(log).toHaveText(`${startCalls} | ${pressCalls} | ${pressCalls}`);
  await end.click();
  await expect(start).toBeEnabled();
  await expect(ptt).toBeDisabled();
  await expectHint(startHint);
  await expect(log).toContainText("end");
  expect(errors).toEqual([]);
});
