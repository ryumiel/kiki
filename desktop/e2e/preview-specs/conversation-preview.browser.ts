import { expect, test } from "@playwright/test";

test("refuses an actual-host entry before importing owners when IPC aliases are absent", async ({
  page,
}) => {
  const scripts: string[] = [];
  page.on("request", (request) => {
    if (request.resourceType() === "script") scripts.push(request.url());
  });
  await page.addInitScript(() => {
    Object.defineProperty(window, "__TAURI_INTERNALS__", {
      get() {
        throw new Error("Native IPC must not be reached");
      },
    });
  });
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.goto("/conversation-host.html");
  await expect(
    page.getByText(
      "Conversation host harness requires its mocked transport configuration.",
    ),
  ).toBeVisible();
  expect(
    scripts.filter((url) =>
      /nativeStateObservation|\/ClientView\.tsx/.test(url),
    ),
  ).toEqual([]);
  expect(errors).toEqual([]);
});

test("renders typed states without native imports and resets local intents", async ({
  page,
}) => {
  const errors: string[] = [],
    scripts: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("request", (request) => {
    expect(new URL(request.url()).hostname).toBe("127.0.0.1");
    if (request.resourceType() === "script") scripts.push(request.url());
  });
  for (const [scenario, status] of [
    ["idle", "Ready to start"],
    ["starting", "Ready to start"],
    ["active", "Session active"],
    ["requesting", "Session active"],
    ["transmitting", "Transmitting"],
    ["devices-unavailable", "Check devices"],
    ["service-unavailable", "Disconnected"],
    ["provider-unavailable", "Provider unavailable"],
    ["paused", "Disconnected"],
    ["recovery", "Ready to start"],
    ["cleanup-fault", "Ready to start"],
  ]) {
    await page.goto(`/conversation.html?scenario=${scenario}`);
    await expect(page.locator(".client-status")).toContainText(status);
    if (scenario === "starting")
      await expect(
        page.getByRole("button", { name: "Starting…", exact: true }),
      ).toBeDisabled();
    if (scenario === "requesting")
      await expect(page.locator("ion-button.client-ptt")).toHaveText(
        "Requesting…",
      );
    if (scenario === "cleanup-fault")
      await expect(page.getByRole("alert")).toContainText("Cleanup failed");
  }
  await page.goto("/conversation.html?scenario=idle");
  await page.getByRole("button", { name: "Start", exact: true }).click();
  await expect(page.getByLabel("Intent log")).toContainText("start");
  await page.getByRole("button", { name: "Reset scenario" }).click();
  await expect(page.getByLabel("Intent log")).toBeEmpty();
  expect(errors).toEqual([]);
  expect(
    scripts.filter((url) =>
      /\/core\/|tauri|test-support|\/ClientView\.tsx|SettingsModule/.test(url),
    ),
  ).toEqual([]);
});

test("uses real Ionic modal dismissal, focus and PTT pointer/keyboard release", async ({
  page,
}) => {
  await page.goto("/conversation.html?scenario=active");
  const ptt = page.getByRole("button", { name: "PTT", exact: true });
  const pttLabel = page.locator("ion-button.client-ptt");
  await ptt.dispatchEvent("pointerdown", { pointerId: 7 });
  await expect(pttLabel).toHaveText("Requesting…");
  await ptt.dispatchEvent("pointercancel", { pointerId: 7 });
  await expect(pttLabel).toHaveText("Hold to talk");
  await ptt.focus();
  await page.keyboard.down("Space");
  await expect(pttLabel).toHaveText("Requesting…");
  await page.keyboard.up("Space");
  await expect(pttLabel).toHaveText("Hold to talk");
  const settings = page.getByRole("button", { name: "Settings", exact: true });
  await settings.click();
  const modal = page.getByRole("dialog");
  await expect(modal).toBeVisible();
  await page.getByRole("button", { name: "Done", exact: true }).click();
  await expect(modal).not.toBeVisible();
  await expect(page.getByLabel("Intent log")).toContainText("did-dismiss");
  await settings.click();
  await expect(modal).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(modal).not.toBeVisible();
  await expect(page.getByLabel("Intent log")).toContainText("will-dismiss");
  await settings.focus();
  await expect(settings).toBeFocused();
});

test("replaces streaming content and preserves reading position with retention feedback", async ({
  page,
}) => {
  await page.goto("/conversation.html?scenario=long-transcript");
  const transcript = page.getByRole("region", {
    name: "Conversation transcript",
  });
  await expect(transcript).toBeVisible();
  await transcript.focus();
  await page.keyboard.press("Home");
  await expect(
    page.getByRole("button", { name: "Jump to latest" }),
  ).toBeVisible();
  const first = page.locator('[data-entry-id="line-0"]');
  const before = await first.boundingBox();
  await page.getByRole("button", { name: "Stream replacement" }).click();
  await expect(page.locator('[data-entry-id="line-39"]')).toContainText(
    "Streaming replacement.",
  );
  await expect(page.locator('[data-entry-id="line-39"]')).toHaveCount(1);
  const after = await first.boundingBox();
  expect(Math.abs((after?.y ?? 0) - (before?.y ?? 0))).toBeLessThan(2);
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  await page.getByRole("button", { name: "Retain latest two" }).click();
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Earlier messages are no longer retained." }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Jump to latest" }).click();
  await expect(
    page.getByRole("button", { name: "Jump to latest" }),
  ).toHaveCount(0);
});
