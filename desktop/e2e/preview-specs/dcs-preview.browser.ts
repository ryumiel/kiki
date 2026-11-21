import { expect, test } from "@playwright/test";
import { dcsScenarioIds } from "../../preview/dcs-scenarios";

test("all accepted DCS scenarios render without live/native import or effect fallthrough", async ({
  page,
}) => {
  const errors: string[] = [];
  const scripts: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("request", (request) => {
    expect(new URL(request.url()).hostname).toBe("127.0.0.1");
    if (request.resourceType() === "script") scripts.push(request.url());
  });
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText() {
          throw new Error("Live clipboard effect");
        },
      },
    });
  });
  for (const id of dcsScenarioIds) {
    await page.goto(`/dcs.html?scenario=${id}`);
    await expect(
      page.getByRole("navigation", { name: "DCS views" }),
    ).toBeVisible();
    if (["no-target", "stale", "disconnected"].includes(id)) {
      await page.getByRole("button", { name: "Retry observation" }).click();
      await expect(page.getByLabel("Preview intent")).toHaveText(
        "Preview retry requested; no observation started.",
      );
    }
    await page
      .getByRole("button", { name: "Conversation and history" })
      .click();
    if (
      ![
        "no-target",
        "hydrating",
        "stale",
        "disconnected",
        "runtime-unavailable",
      ].includes(id)
    ) {
      await page.getByRole("button", { name: "Copy visible history" }).click();
      await expect(
        page.getByText("Preview history copy requested; clipboard unchanged."),
      ).toBeVisible();
    }
    if (id === "truncated-history")
      await expect(
        page.getByText("Only recent retained radio entries are shown."),
      ).toBeVisible();
    if (id === "unknown-history")
      await expect(
        page.getByText(
          "Retained radio entries shown. History coverage is unknown.",
        ),
      ).toBeVisible();
  }
  expect(errors).toEqual([]);
  expect(
    scripts.filter((url) =>
      /DcsObservationView|RadioPanelView|CallabilityView|\/stores\/|\/core\/|tauri|test-support/.test(
        url,
      ),
    ),
  ).toEqual([]);
});

test("populated radio, filtered copy, capability filters and remount resets share passive presentation", async ({
  page,
}) => {
  await page.goto("/dcs.html?scenario=current");
  await expect(page.getByText("AN/ARC-159")).toBeVisible();
  await page.screenshot({
    path: "../.ephemeral/627-dcs-current.png",
    fullPage: true,
  });
  await expect(page.getByText("251.125 MHz")).toHaveCount(2);
  await page.getByRole("button", { name: "Conversation and history" }).click();
  await page.getByLabel("History category").selectOption("conversation");
  await page.getByLabel("Search history").fill("received");
  await expect(
    page.getByText("Kiki · Departure request received"),
  ).toBeVisible();
  await expect(
    page.getByText("Pilot · Request departure", { exact: true }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Copy visible history" }).click();
  await expect(
    page.getByText("Preview history copy requested; clipboard unchanged."),
  ).toBeVisible();
  await page.getByRole("button", { name: "Diagnostics" }).click();
  await page.getByLabel("Filter by recipient class").selectOption("ATC");
  await expect(page.getByText("AWACS.BOGEY_DOPE")).toHaveCount(0);
  await expect(page.getByText("Radio source unavailable")).toBeVisible();
  await page.getByLabel("Search commands").fill("missing");
  await expect(page.getByText("No commands match your search.")).toBeVisible();
  await page.getByRole("button", { name: "Reset scenario" }).click();
  await expect(page.getByRole("region", { name: "DCS status" })).toBeVisible();
  for (const host of ["integration", "frontend"]) {
    await page
      .getByRole("button", { name: "Conversation and history" })
      .click();
    await expect(page.getByLabel("Search history")).toHaveValue("");
    await page.getByLabel("Search history").fill("temporary");
    await page.getByLabel("Host", { exact: true }).selectOption(host);
    await expect(
      page
        .locator(`[data-preview-host="${host}"]`)
        .getByRole("region", { name: "DCS status" }),
    ).toBeVisible();
  }
  await page
    .getByLabel("Scenario", { exact: true })
    .selectOption("empty-history");
  await page.getByRole("button", { name: "Conversation and history" }).click();
  await expect(page.getByLabel("Search history")).toHaveValue("");
  await expect(page.getByText("Radio history loaded.")).toBeVisible();
  await expect(page.getByText("Tower: cleared for takeoff")).toHaveCount(0);
});

test("long observed text and diagnostics wrap on a narrow screen", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/dcs.html?scenario=long-text");
  for (const tab of ["Status", "Conversation and history", "Diagnostics"]) {
    await page.getByRole("button", { name: tab, exact: true }).click();
    if (tab === "Diagnostics")
      await page.getByText("Inspect telemetry", { exact: true }).click();
    if (tab === "Diagnostics")
      await page.screenshot({
        path: "../.ephemeral/627-dcs-narrow.png",
        fullPage: true,
      });
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
  }
});
