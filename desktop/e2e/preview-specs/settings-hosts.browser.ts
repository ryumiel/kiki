import { release } from "node:os";
import { expect, type Page, test } from "@playwright/test";
import type { SettingsHostFixture } from "../../preview/hostsTransport";

test("section navigation retains drafts and saves only the named resource", async ({
  page,
}) => {
  await page.goto("/hosts.html?host=integration&scenario=binding-capture");
  const nav = page.locator(".sidebar-nav");
  await nav
    .getByRole("button", { name: "Audio & speech", exact: true })
    .click();
  await page.getByLabel("Rio volume", { exact: true }).fill("37.5");
  await nav.getByRole("button", { name: "Push-to-talk", exact: true }).click();
  await page.getByLabel("PTT enabled", { exact: true }).click();
  await expect(
    page.getByText(
      "Save will commit: Audio & speech — Rio volume, Push-to-talk — PTT enabled.",
    ),
  ).toBeVisible();
  const aircraft = page.getByRole("region", { name: "Aircraft PTT bindings" });
  await aircraft
    .getByRole("combobox", { name: "Controller", exact: true })
    .selectOption("throttle");
  await aircraft
    .getByRole("combobox", { name: "PTT slot", exact: true })
    .selectOption("TX2");
  await aircraft.getByRole("button", { name: "Listen for binding" }).click();
  await aircraft.getByRole("button", { name: "Accept binding" }).click();
  await expect(
    aircraft.getByText("Save will commit to F-14: Aircraft TX2 binding."),
  ).toBeVisible();
  await nav.getByRole("button", { name: "DCS World", exact: true }).click();
  await page.getByRole("button", { name: "Save shared settings" }).click();
  await expect(
    page.getByText("No pending shared settings changes."),
  ).toBeVisible();
  await nav.getByRole("button", { name: "Push-to-talk", exact: true }).click();
  await expect(
    aircraft.getByText("Save will commit to F-14: Aircraft TX2 binding."),
  ).toBeVisible();
  await aircraft
    .getByRole("button", { name: "Save Aircraft PTT bindings" })
    .click();
  await expect(aircraft.getByText("Saved. not applicable")).toBeVisible();
  await nav
    .getByRole("button", { name: "Audio & speech", exact: true })
    .click();
  await expect(page.getByLabel("Rio volume", { exact: true })).toHaveValue(
    "37.5",
  );
});

test("Windows Integration preserves prompt drafts and reopens saved prompts", async ({
  page,
}) => {
  await page.goto("/hosts.html?host=integration&scenario=healthy");
  const nav = page.locator(".sidebar-nav");
  const provider = nav.getByRole("button", {
    name: "AI provider",
    exact: true,
  });
  await provider.click();
  const general = page.getByRole("group", { name: "General Conversation" });
  const profile = general.getByLabel("User Profile");
  await expect(profile).toHaveValue("");
  await profile.fill("Synthetic unsaved profile");
  await nav
    .getByRole("button", { name: "Audio & speech", exact: true })
    .click();
  await expect(profile).not.toBeVisible();
  await provider.click();
  await expect(profile).toHaveValue("Synthetic unsaved profile");
  await page.getByRole("button", { name: "Save prompts" }).click();
  await expect(page.getByText("Prompts saved.")).toBeVisible();
  await nav
    .getByRole("button", { name: "Comms & Transcripts", exact: true })
    .click();
  await expect(profile).toHaveCount(0);
  await provider.click();
  await expect(profile).toHaveValue("Synthetic unsaved profile");
});

test("Windows Frontend saves its local prompts through its own Settings grant", async ({
  page,
}) => {
  await page.goto("/hosts.html?host=windows&scenario=healthy");
  const navigation = page.getByRole("navigation", { name: "Kiki surfaces" });
  const conversation = navigation.getByRole("button", {
    name: "Native conversation",
  });
  await conversation.click();
  const dcs = page.getByRole("group", { name: "DCS", exact: true });
  const settings = page.getByRole("button", { name: "Conversation prompts" });
  const openedGrants = () =>
    page.evaluate(
      () =>
        window.__KIKI_SETTINGS_HOST__.calls.filter(
          ({ command }) => command === "open_frontend_settings",
        ).length,
    );
  await expect(dcs).toHaveCount(0);
  expect(await openedGrants()).toBe(0);
  await settings.click();
  const persona = dcs.getByLabel("AI Persona");
  await persona.fill("Synthetic Frontend persona");
  await page.getByRole("button", { name: "Save prompts" }).click();
  await expect(page.getByText("Prompts saved.")).toBeVisible();
  expect(await openedGrants()).toBe(1);
  await page
    .getByRole("button", { name: "Close conversation prompts" })
    .click();
  await settings.click();
  await expect(persona).toHaveValue("Synthetic Frontend persona");
  expect(await openedGrants()).toBe(2);
  await navigation.getByRole("button", { name: "DCS observation" }).click();
  await conversation.click();
  await settings.click();
  await expect(persona).toHaveValue("Synthetic Frontend persona");
  await expectNoIntegrationEditor(page);
});

test("keyboard walkthrough retains cross-section drafts and retires the VR preview", async ({
  page,
}) => {
  await page.setViewportSize({ width: 640, height: 680 });
  await page.goto("/hosts.html?host=integration&scenario=temporary");
  const nav = page.locator(".sidebar-nav");
  const names = [
    "Audio & speech",
    "Push-to-talk",
    "AI provider",
    "DCS World",
    "VR overlay",
    "Services & startup",
  ];
  const buttons = names.map((name) =>
    nav.getByRole("button", { name, exact: true }),
  );
  await buttons[0].focus();
  for (const button of buttons) {
    await expect(button).toBeFocused();
    await page.keyboard.press("Tab");
  }
  async function visit(index: number) {
    await buttons[index].focus();
    await page.keyboard.press("Enter");
    await expect(buttons[index]).toHaveAttribute("aria-current", "page");
  }
  await visit(3);
  await page.getByLabel("DCS Saved Games folder").fill("D:/Saved Games");
  await visit(4);
  const width = page.getByLabel("Communications card width (metres)");
  const originalWidth = await width.inputValue();
  await width.fill("0");
  await visit(3);
  await expect(
    page.getByRole("button", { name: "Save shared settings" }),
  ).toBeDisabled();
  await expect(
    page
      .getByRole("alert")
      .filter({ hasText: "VR overlay — Communications card width (metres)" }),
  ).toBeVisible();
  await visit(4);
  await expect(width).toHaveValue("0");
  await width.fill(originalWidth);
  const font = page.getByLabel("Subtitle font size (pixels)");
  await font.fill("18");
  await expect(page.getByText(/^Save will commit:/)).toContainText(
    "VR overlay — Subtitle font size (pixels)",
  );
  await visit(0);
  const timeout = page.getByLabel("Speech session timeout (seconds)");
  await timeout.fill("2");
  await visit(4);
  await expect(
    page.getByRole("button", { name: "Save shared settings" }),
  ).toBeDisabled();
  await page.getByLabel("Overlay distance (metres)").fill("2.1");
  await page.getByRole("button", { name: "Open desktop preview" }).click();
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acceptAcquire());
  await visit(2);
  await expect(
    page.getByRole("combobox", { name: "AI provider", exact: true }),
  ).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.__KIKI_SETTINGS_HOST__.calls.filter(
            (c) =>
              c.command === "settings_action" &&
              (c.args as { action: { action: string } }).action.action ===
                "release",
          ).length,
      ),
    )
    .toBe(1);
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acknowledgeRelease());
  await visit(0);
  await expect(timeout).toHaveValue("2");
  await timeout.fill("35");
  await visit(5);
  await page.getByLabel("Start services on system boot").click();
  const summary = page
    .getByText(/^Save will commit:/)
    .filter({ visible: true });
  for (const change of [
    "DCS World — DCS Saved Games folder",
    "Audio & speech — Speech session timeout (seconds)",
    "VR overlay — Overlay distance (metres)",
    "Services & startup — Start services on system boot",
  ])
    await expect(summary).toContainText(change);
  await page.getByText("Advanced", { exact: true }).click();
  const environment = page.getByRole("region", { name: "Environment" });
  await environment.getByLabel("KIKI_SCENARIO_TARGET").fill("pending override");
  await environment.getByRole("button", { name: "Save Environment" }).click();
  await expect(environment.getByText("Saved. not applicable")).toBeVisible();
  await expect(summary).toContainText("DCS Saved Games folder");
  await page.getByRole("button", { name: "Save shared settings" }).click();
  await expect(
    page.getByText("No pending shared settings changes."),
  ).toBeVisible();
});

test("malformed VR colors block shared save across sections and preview acquisition", async ({
  page,
}) => {
  await page.goto("/hosts.html?host=integration&scenario=temporary");
  const nav = page.locator(".sidebar-nav");
  const vr = nav.getByRole("button", { name: "VR overlay", exact: true });
  const save = page.getByRole("button", { name: "Save shared settings" });
  const preview = page.getByRole("button", { name: "Open desktop preview" });
  const headset = page.getByRole("button", { name: "Show demo in headset" });
  await vr.click();
  await expect(preview).toBeEnabled();
  await expect(headset).toBeEnabled();
  for (const [field, valid] of [
    ["background color", "#aB2"],
    ["text color", "Ab12EF"],
    ["border color", "#000000CC"],
  ]) {
    const label = `Appearance overrides ${field}`;
    const color = page.getByLabel(label, { exact: true });
    await color.fill("#zzzzzz");
    await expect(preview).toBeDisabled();
    await expect(headset).toBeDisabled();
    await nav.getByRole("button", { name: "DCS World", exact: true }).click();
    await expect(save).toBeDisabled();
    await expect(
      page.getByRole("alert").filter({ hasText: `VR overlay — ${label}` }),
    ).toBeVisible();
    await vr.click();
    await color.fill(valid);
    await expect(save).toBeEnabled();
  }
  expect(await countHostAction(page, "acquire")).toBe(0);
  await preview.click();
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acceptAcquire());
  await page.getByLabel("Communications card width (metres)").fill("0");
  await expect(headset).toBeDisabled();
  await page.getByRole("button", { name: "Cancel preview" }).click();
  await expect.poll(() => countHostAction(page, "release")).toBe(1);
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acknowledgeRelease());
});

async function countHostAction(page: Page, action: string) {
  return page.evaluate(
    (name) =>
      window.__KIKI_SETTINGS_HOST__.calls.filter(
        (call) =>
          call.command === "settings_action" &&
          (call.args as { action: { action: string } }).action.action === name,
      ).length,
    action,
  );
}

test("unchanged legacy VR color survives an unrelated shared save", async ({
  page,
}) => {
  await page.goto("/hosts.html?host=integration&scenario=legacy-color");
  const nav = page.locator(".sidebar-nav");
  const vr = nav.getByRole("button", { name: "VR overlay", exact: true });
  const save = page.getByRole("button", { name: "Save shared settings" });
  await vr.click();
  const color = page.getByLabel("Appearance overrides background color", {
    exact: true,
  });
  await expect(color).toHaveValue("legacy");
  await color.fill("new malformed color");
  await expect(save).toBeDisabled();
  await color.fill("legacy");
  await expect(
    page.getByRole("button", { name: "Open desktop preview" }),
  ).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Show demo in headset" }),
  ).toBeDisabled();
  await nav.getByRole("button", { name: "DCS World", exact: true }).click();
  await page.getByLabel("DCS Saved Games folder").fill("D:/Saved Games");
  await save.click();
  await expect(
    page.getByText("No pending shared settings changes."),
  ).toBeVisible();
  await vr.click();
  await page.getByRole("button", { name: "Reload Runtime settings" }).click();
  await expect(color).toHaveValue("legacy");
  await color.fill("");
  await expect(save).toBeEnabled();
  await expect(
    page.getByRole("button", { name: "Show demo in headset" }),
  ).toBeEnabled();
});

test("a partial VR override stays invalid until corrected or explicitly cleared", async ({
  page,
}) => {
  await page.goto("/hosts.html?host=integration&scenario=healthy");
  const nav = page.locator(".sidebar-nav");
  const vr = nav.getByRole("button", { name: "VR overlay", exact: true });
  const folders = nav.getByRole("button", { name: "DCS World", exact: true });
  const save = page.getByRole("button", { name: "Save shared settings" });
  await vr.click();
  const opacity = page.getByLabel("Appearance overrides opacity (0–1)", {
    exact: true,
  });
  await opacity.fill("0.5");
  await save.click();
  await expect(
    page.getByText("No pending shared settings changes."),
  ).toBeVisible();
  await opacity.press("ControlOrMeta+a");
  await opacity.press("-");
  await folders.click();
  await expect(save).toBeDisabled();
  await expect(
    page.getByRole("alert").filter({ hasText: "Appearance overrides opacity" }),
  ).toBeVisible();
  await vr.click();
  await expect(opacity).toHaveValue("-");
  await opacity.fill("");
  await expect(save).toBeEnabled();
  await expect(page.getByText(/^Save will commit:/)).toContainText(
    "VR overlay — Appearance overrides opacity",
  );
  await save.click();
  await expect(
    page.getByText("No pending shared settings changes."),
  ).toBeVisible();
  await page.getByRole("button", { name: "Reload Runtime settings" }).click();
  await expect(opacity).toHaveValue("");
});

test("switching sections cancels a pending sample without losing its lease", async ({
  page,
}) => {
  await page.goto("/hosts.html?host=integration&scenario=temporary");
  const nav = page.locator(".sidebar-nav");
  await nav
    .getByRole("button", { name: "Audio & speech", exact: true })
    .click();
  await chooseSample(page);
  await nav.getByRole("button", { name: "DCS World", exact: true }).click();
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acceptAcquire());
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.__KIKI_SETTINGS_HOST__.calls.filter(
            (c) =>
              c.command === "settings_action" &&
              (c.args as { action: { action: string } }).action.action ===
                "release",
          ).length,
      ),
    )
    .toBe(1);
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acknowledgeRelease());
});

test("saves a mapped device and a fractional volume in one runtime update", async ({
  page,
}) => {
  await open(page, "integration", "healthy");
  await expect(
    page.getByRole("checkbox", { name: "PTT enabled" }),
  ).toBeVisible();
  await expect(
    page.getByRole("checkbox", { name: "Global TX1 assigned" }),
  ).toBeVisible();
  await page
    .getByLabel("Integration input device", { exact: true })
    .selectOption("choice:device-2");
  await page.getByLabel("Rio volume", { exact: true }).fill("37.5");
  const shortcuts = page.getByRole("navigation", {
    name: "Settings shortcuts",
  });
  await shortcuts.getByRole("button", { name: "Aircraft PTT" }).click();
  await expect(page.locator("#settings-ptt")).toBeFocused();
  await shortcuts.getByRole("button", { name: "Global PTT" }).click();
  await expect(page.locator("#settings-global-ptt")).toBeFocused();
  await expect(page.getByLabel("Rio volume", { exact: true })).toHaveValue(
    "37.5",
  );
  await page.getByText("Other runtime settings", { exact: true }).click();
  await page.getByLabel("dcs.auto_detect", { exact: true }).uncheck();
  await page.getByRole("button", { name: "Save Runtime settings" }).click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          window.__KIKI_SETTINGS_HOST__.calls.filter(
            (c) =>
              c.command === "settings_action" &&
              (c.args as { action: { action: string } }).action.action ===
                "update",
          ).length,
      ),
    )
    .toBe(1);
  const update = await page.evaluate(
    () =>
      window.__KIKI_SETTINGS_HOST__.calls.find(
        (c) =>
          c.command === "settings_action" &&
          (c.args as { action: { action: string } }).action.action === "update",
      )?.args,
  );
  expect(JSON.stringify(update)).toContain('"input_device":"Native headset B"');
  expect(JSON.stringify(update)).toContain('"rio_volume":0.375');
  expect(JSON.stringify(update)).toContain('"auto_detect":false');
});

test("reviews and saves a captured TX2 binding in Integration", async ({
  page,
}) => {
  await open(page, "integration", "binding-capture");
  const shortcuts = page.getByRole("navigation", {
    name: "Settings shortcuts",
  });
  const jump = shortcuts.getByRole("button", { name: "Aircraft PTT" });
  await jump.focus();
  await jump.press("Enter");
  const aircraft = page.getByRole("region", {
    name: "Aircraft PTT bindings",
  });
  await expect(aircraft).toBeFocused();
  await aircraft
    .getByRole("combobox", { name: "Controller", exact: true })
    .selectOption("throttle");
  await aircraft
    .getByRole("combobox", { name: "PTT slot", exact: true })
    .selectOption("TX2");
  await aircraft.getByRole("button", { name: "Listen for binding" }).click();
  await expect(
    aircraft.getByText("Demo throttle, Button 18 for F-14 TX2"),
  ).toBeVisible();
  await aircraft.getByRole("button", { name: "Accept binding" }).click();
  await expect(
    aircraft.getByText("Added Demo throttle, Button 18 to the F-14 TX2 draft."),
  ).toBeVisible();
  await shortcuts.getByRole("button", { name: "Microphone test" }).click();
  await jump.click();
  await expect(aircraft.getByLabel("Aircraft TX2 button code")).toHaveValue(
    "18",
  );
  await aircraft
    .getByRole("button", { name: "Save Aircraft PTT bindings" })
    .click();
  await expect(
    aircraft.getByText("bindings.TX2: not applicable"),
  ).toBeVisible();
});

test("validates and saves an aircraft binding through the actual host", async ({
  page,
}) => {
  await open(page, "integration", "healthy");
  const aircraft = page.getByRole("region", { name: "Aircraft PTT bindings" });
  await aircraft.getByLabel("Aircraft TX1 assigned", { exact: true }).check();
  const save = aircraft.getByRole("button", {
    name: "Save Aircraft PTT bindings",
  });
  await expect(save).toBeDisabled();
  await aircraft
    .getByLabel("Aircraft TX1 device name", { exact: true })
    .fill("Stick");
  const button = aircraft.getByLabel("Aircraft TX1 button code", {
    exact: true,
  });
  await button.fill("1e");
  await expect(button).toHaveAttribute("aria-invalid", "true");
  await expect(save).toBeDisabled();
  await button.fill("4294967295");
  await aircraft
    .getByLabel("Aircraft TX1 backend identity present", { exact: true })
    .check();
  await save.click();
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          window.__KIKI_SETTINGS_HOST__.calls.filter(
            (c) =>
              c.command === "settings_action" &&
              (c.args as { action: { action: string } }).action.action ===
                "update",
          ).length,
      ),
    )
    .toBe(1);
  const update = await page.evaluate(
    () =>
      window.__KIKI_SETTINGS_HOST__.calls.find(
        (c) =>
          c.command === "settings_action" &&
          (c.args as { action: { action: string } }).action.action === "update",
      )?.args,
  );
  expect(JSON.stringify(update)).toContain('"device_uuid":""');
  expect(JSON.stringify(update)).toContain('"button_code":4294967295');
  expect(JSON.stringify(update)).toContain('"resource_key":"F-14"');
  await expect(aircraft.getByText("Aircraft TX1 binding")).toBeVisible();
  await expect(
    aircraft.getByText("bindings.TX1: not applicable"),
  ).toBeVisible();
  await expect(aircraft).not.toContainText("audio.rio_volume");
  await expect(aircraft).not.toContainText("dcs.auto_detect");
});

declare global {
  interface Window {
    __KIKI_SETTINGS_HOST__: SettingsHostFixture;
  }
}

test.beforeEach(async ({ page }) => {
  const denied: string[] = [];
  const crashes: string[] = [];
  page.on("pageerror", (error) => crashes.push(error.message));
  await page.route("**/*", (route) => {
    const url = new URL(route.request().url());
    if (url.origin === "http://127.0.0.1:1436") return route.continue();
    denied.push(url.origin);
    return route.abort();
  });
  Object.assign(page, { settingsDiagnostics: { denied, crashes } });
});

test.afterEach(async ({ page }, info) => {
  const diagnostics = await page.evaluate(() => ({
    unexpected: window.__KIKI_SETTINGS_HOST__.verify(),
    calls: window.__KIKI_SETTINGS_HOST__.calls,
  }));
  await info.attach("actual-host-IPC", {
    body: JSON.stringify(diagnostics, null, 2),
    contentType: "application/json",
  });
  expect(diagnostics.unexpected).toEqual([]);
  expect(
    (page as Page & { settingsDiagnostics: unknown }).settingsDiagnostics,
  ).toEqual({ denied: [], crashes: [] });
});

async function open(page: Page, host = "integration", scenario = "healthy") {
  if (page.url().includes("/hosts.html")) {
    expect(
      await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.verify()),
    ).toEqual([]);
  }
  await page.goto(
    `/hosts.html?host=${host}&scenario=${scenario}&layout=shortcuts`,
  );
  if (host === "integration") {
    await page
      .locator(".sidebar-nav")
      .getByRole("button", { name: "Settings", exact: true })
      .click();
    await expect(
      page.getByRole("button", { name: "Save Runtime settings", exact: true }),
    ).toBeVisible();
    return;
  }
  await page
    .getByRole("button", {
      name: host === "windows" ? "Change observation source" : "Settings",
      exact: true,
    })
    .click();
  await expect(
    page.getByRole("button", { name: "Select local Integration" }),
  ).toBeEnabled();
}

async function chooseSample(page: Page) {
  await page
    .getByLabel("Sample output", { exact: true })
    .selectOption("device-1");
  await page
    .getByLabel("Voice sample", { exact: true })
    .selectOption("sample-1");
  await page.getByRole("button", { name: "Play sample", exact: true }).click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.__KIKI_SETTINGS_HOST__.calls.filter(
            (c) =>
              c.command === "settings_action" &&
              (c.args as { action: { action: string } }).action.action ===
                "acquire",
          ).length,
      ),
    )
    .toBe(1);
}

test("Integration actual tab retains independent resources, labels, keyboard and overflow", async ({
  page,
}) => {
  await open(page, "integration", "partial");
  await expect(
    page.getByRole("region", { name: "Environment", exact: true }),
  ).toContainText("unavailable");
  await expect(
    page.getByRole("button", { name: "Save Environment", exact: true }),
  ).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Save Runtime settings", exact: true }),
  ).toBeEnabled();
  await expect(
    page.getByRole("region", { name: "Outputs", exact: true }),
  ).toContainText("Scenario headset (1)");
  await expect(
    page.getByRole("region", { name: "Outputs", exact: true }),
  ).toContainText("Scenario headset (2) · In use");
  await expect(
    page.getByRole("region", { name: "Outputs", exact: true }),
  ).toContainText("Unplugged device · Unavailable");
  await expect(
    page
      .getByLabel("Sample output", { exact: true })
      .locator('option[value="device-2"]'),
  ).toHaveJSProperty("disabled", true);
  await expect(
    page
      .getByLabel("Sample output", { exact: true })
      .locator('option[value="device-3"]'),
  ).toHaveJSProperty("disabled", true);
  const field = page.getByLabel("Rio volume", { exact: true });
  const inputVolume = await page
    .getByLabel("Input volume", { exact: true })
    .boundingBox();
  const outputVolume = await page
    .getByLabel("Output volume", { exact: true })
    .boundingBox();
  expect(
    inputVolume &&
      outputVolume &&
      outputVolume.y >= inputVolume.y + inputVolume.height,
  ).toBe(true);
  await field.focus();
  await expect(field).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(field).not.toBeFocused();
  await page
    .getByRole("button", { name: "Refresh sample choices" })
    .scrollIntoViewIfNeeded();
  await expect(
    page.getByRole("button", { name: "Refresh sample choices" }),
  ).toBeInViewport();
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  expect(
    await page
      .locator(".app-content")
      .evaluate((el) => el.scrollWidth <= el.clientWidth),
  ).toBe(true);
});

test("Integration tab hide/reopen retires and never replays a temporary action", async ({
  page,
}) => {
  await open(page, "integration", "temporary");
  await chooseSample(page);
  await page
    .locator(".sidebar-nav")
    .getByRole("button", { name: "Telemetry", exact: true })
    .click();
  await expect
    .poll(() =>
      page.evaluate(() => window.__KIKI_SETTINGS_HOST__.retired.length),
    )
    .toBeGreaterThan(0);
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acceptAcquire());
  await page
    .locator(".sidebar-nav")
    .getByRole("button", { name: "Settings", exact: true })
    .click();
  await expect(
    page.getByRole("button", { name: "Play sample", exact: true }),
  ).toBeDisabled();
  expect(
    await page.evaluate(
      () =>
        window.__KIKI_SETTINGS_HOST__.calls.filter(
          (c) =>
            c.command === "settings_action" &&
            (c.args as { action: { action: string } }).action.action ===
              "acquire",
        ).length,
    ),
  ).toBe(1);
  await expect(
    page.getByText("Starting sample…", { exact: false }),
  ).toHaveCount(0);
});

test("real Ionic Frontend modal opens, Done dismisses, Escape dismisses, native hide retires", async ({
  page,
}) => {
  await open(page, "frontend");
  const modal = page.locator("ion-modal");
  await expect(
    page.getByRole("dialog", { name: "Conversation settings" }),
  ).toBeVisible();
  await expect
    .poll(() =>
      page
        .locator("ion-modal")
        .evaluate(
          (el) =>
            el === document.activeElement ||
            el.contains(document.activeElement),
        ),
    )
    .toBeTruthy();
  await modal.getByRole("button", { name: "Done", exact: true }).click();
  await expect(modal).not.toBeVisible();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(modal).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(modal).not.toBeVisible();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const select = modal.getByRole("button", {
    name: "Select local Integration",
  });
  await expect(select).toBeEnabled();
  const old = await page.evaluate(
    () => window.__KIKI_SETTINGS_HOST__.retired.length,
  );
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.visibility(false));
  await expect
    .poll(() =>
      page.evaluate(() => window.__KIKI_SETTINGS_HOST__.retired.length),
    )
    .toBeGreaterThan(old);
  await expect(select).toBeDisabled();
  await expectNoIntegrationEditor(page);
});

for (const viewport of [
  { width: 800, height: 600 },
  { width: 390, height: 700 },
])
  test(`production modal content and scroll at ${viewport.width}x${viewport.height}`, async ({
    page,
    browser,
  }, info) => {
    await page.setViewportSize(viewport);
    await open(page, "frontend", "mixed");
    const modal = page.locator("ion-modal");
    await expect(
      page.getByRole("dialog", { name: "Conversation settings" }),
    ).toBeVisible();
    await expect(
      modal.getByRole("button", { name: /^Input device/ }),
    ).toBeVisible();
    await expect(
      modal.getByRole("button", { name: /^Output device/ }),
    ).toBeVisible();
    const select = modal.getByRole("button", {
      name: "Select local Integration",
    });
    await select.focus();
    await expect(select).toBeFocused();
    await expectNoIntegrationEditor(page);
    const content = modal.locator("ion-content");
    const overflowsHorizontally = await content.evaluate(async (el) => {
      const scroll = await (
        el as HTMLElement & { getScrollElement(): Promise<HTMLElement> }
      ).getScrollElement();
      return scroll.scrollWidth > scroll.clientWidth;
    });
    expect(overflowsHorizontally).toBe(false);
    await info.attach("render-environment", {
      body: JSON.stringify({
        browser: browser.version(),
        os: `Windows ${release()}`,
        viewport,
        font: await page.evaluate(
          () => getComputedStyle(document.body).fontFamily,
        ),
        fontReady: await page.evaluate(() =>
          document.fonts.ready.then(() => document.fonts.status),
        ),
      }),
      contentType: "application/json",
    });
    await page.screenshot({
      path: info.outputPath(`modal-${viewport.width}x${viewport.height}.png`),
      animations: "disabled",
    });
    await select.scrollIntoViewIfNeeded();
    await expect(select).toBeInViewport();
    await modal.getByRole("button", { name: "Done", exact: true }).click();
    await expect(modal).not.toBeVisible();
  });

test("scenario switch disposes pending work and actual Integration screenshot is bounded at 800x600", async ({
  page,
  browser,
}, info) => {
  await open(page, "integration", "temporary");
  await chooseSample(page);
  await open(page, "integration", "healthy");
  const calls = await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.calls);
  expect(
    calls.filter(
      (c) =>
        c.command === "settings_action" &&
        (c.args as { action: { action: string } }).action.action === "acquire",
    ),
  ).toHaveLength(0);
  await page.getByLabel("Rio volume", { exact: true }).focus();
  await expect(page.getByLabel("Rio volume", { exact: true })).toHaveValue(
    "100",
  );
  await info.attach("render-environment", {
    body: JSON.stringify({
      browser: browser.version(),
      os: `Windows ${release()}`,
      viewport: page.viewportSize(),
      font: await page.evaluate(
        () => getComputedStyle(document.body).fontFamily,
      ),
    }),
    contentType: "application/json",
  });
  await page.screenshot({
    path: info.outputPath("integration-800x600.png"),
    animations: "disabled",
  });
});

test("Windows observation source selection leaves all Integration settings commands idle", async ({
  page,
}) => {
  await open(page, "windows");
  const select = page.getByRole("button", {
    name: "Select local Integration",
    exact: true,
  });
  await expectNoIntegrationEditor(page);
  await page
    .getByRole("button", { name: "Close source selection", exact: true })
    .click();
  await expect(select).toHaveCount(0);
  const openSource = page.getByRole("button", {
    name: "Change observation source",
    exact: true,
  });
  await openSource.click();
  await select.click();
  await expect(page.getByText("Local Integration selected.")).toBeVisible();
  await openSource.click();
  await expect(select).toBeEnabled();
  const calls = await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.calls);
  expect(
    calls.findLast((call) => call.command === "select_local_integration_target")
      ?.args,
  ).toEqual({ session: expect.stringMatching(/^target-A-presentation-/) });
  await expectNoIntegrationEditor(page);
});

async function expectNoIntegrationEditor(page: Page) {
  await expect(
    page.getByRole("button", { name: "Save Runtime settings", exact: true }),
  ).toHaveCount(0);
  const calls = await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.calls);
  expect(
    calls.filter(
      ({ command }) =>
        command === "open_settings_session" || command === "settings_action",
    ),
  ).toEqual([]);
}

test("admission, operation, revocation and cleanup progress independently including late acquire after cancellation", async ({
  page,
}) => {
  await open(page, "integration", "temporary");
  await chooseSample(page);
  const playback = page.getByRole("region", {
    name: "Sample playback",
    exact: true,
  });
  await expect(playback).toContainText("Starting sample…");
  await page
    .getByRole("button", { name: "Cancel sample", exact: true })
    .click();
  await expect(playback).toContainText("Stopping sample…");
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acceptAcquire());
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.__KIKI_SETTINGS_HOST__.calls.filter(
            (c) =>
              c.command === "settings_action" &&
              (c.args as { action: { action: string } }).action.action ===
                "release",
          ).length,
      ),
    )
    .toBe(1);
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acknowledgeRelease());
  await expect(playback).toContainText("Stopping sample…");
  await expect(playback).not.toContainText("Cleanup confirmed");
  await page.evaluate(() =>
    window.__KIKI_SETTINGS_HOST__.setStatus({
      state: "retiring",
      cleanup: "pending",
    }),
  );
  await expect(playback).toContainText("Cleanup pending.");
  await page.evaluate(() =>
    window.__KIKI_SETTINGS_HOST__.setStatus({
      state: "retired",
      outcome: "cancelled",
      cleanup: "confirmed",
    }),
  );
  await expect(playback).toContainText("Sample cancelled. Cleanup confirmed.");
});

test("successful sample playback confirms cleanup", async ({ page }) => {
  await open(page, "integration", "temporary");
  await chooseSample(page);
  await page.evaluate(() => window.__KIKI_SETTINGS_HOST__.acceptAcquire());
  const playback = page.getByRole("region", {
    name: "Sample playback",
    exact: true,
  });
  await expect(playback).toContainText("Starting sample…");
  await page.evaluate(() =>
    window.__KIKI_SETTINGS_HOST__.setStatus({ state: "running" }),
  );
  await expect(playback).toContainText("Playing sample…");
  await page.evaluate(() =>
    window.__KIKI_SETTINGS_HOST__.setStatus({
      state: "retired",
      outcome: "succeeded",
      cleanup: "confirmed",
      result: { sample_id: "sample-1", output_id: "device-1" },
    }),
  );
  await expect(playback).toContainText("Sample played. Cleanup confirmed.");
});

test("unsupported capability and mixed saved application are visible", async ({
  page,
}) => {
  await open(page, "integration", "unsupported");
  await expect(
    page.getByText("Sample playback is unavailable on this Integration."),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Play sample", exact: true }),
  ).toBeDisabled();
  await open(page, "integration", "mixed");
  const runtime = page.getByRole("region", {
    name: "Runtime settings",
    exact: true,
  });
  await expect(runtime).toContainText("Saved. restart required");
  await expect(runtime).toContainText("audio.rio_volume: applied");
  await expect(runtime).toContainText("vr.theme_preset: apply failed");
});
