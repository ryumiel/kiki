import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const inventory = JSON.parse(
  readFileSync(join(root, "desktop/e2e/scenarios.json"), "utf8"),
);
const key = (s) => `${s.file} :: ${s.title}`;
const discovered = [];
const result = spawnSync(
  process.execPath,
  [
    join(root, "desktop/node_modules/playwright/cli.js"),
    "test",
    "--config",
    "e2e/playwright.config.ts",
    "--list",
    "--reporter=json",
  ],
  { cwd: join(root, "desktop"), encoding: "utf8" },
);
if (result.status !== 0)
  throw new Error(`E2E discovery failed: ${result.stderr}`);
const report = JSON.parse(result.stdout);
if (report.errors?.length) throw new Error("E2E discovery reported errors");
function walk(suite) {
  for (const spec of suite.specs ?? [])
    discovered.push(
      key({ file: spec.file.split(/[\\/]/).at(-1), title: spec.title }),
    );
  for (const child of suite.suites ?? []) walk(child);
}
for (const suite of report.suites) walk(suite);
const expected = inventory.scenarios.map(key);
if (
  inventory.version !== 1 ||
  !expected.length ||
  new Set(expected).size !== expected.length
)
  throw new Error("Invalid or duplicate E2E inventory");
if (
  JSON.stringify([...discovered].sort()) !==
  JSON.stringify([...expected].sort())
)
  throw new Error("E2E inventory differs from actual discovered scenarios");
for (const s of inventory.scenarios) {
  if (
    !["native", "mixed", "portable-candidate"].includes(s.classification) ||
    s.execution_owner !== "windows-native" ||
    !s.fixture_owner ||
    !s.fixture ||
    !s.advisory_followup ||
    s.exclusion !== null ||
    typeof s.browser_qualification !== "boolean"
  )
    throw new Error(`Invalid scenario ownership: ${key(s)}`);
}
console.log(
  `E2E inventory covers ${expected.length} scenarios; native ownership retained during browser qualification.`,
);

const browser = spawnSync(
  process.execPath,
  [
    join(root, "desktop/node_modules/playwright/cli.js"),
    "test",
    "--config",
    "e2e/browser.config.ts",
    "--list",
    "--reporter=json",
  ],
  { cwd: join(root, "desktop"), encoding: "utf8" },
);
if (browser.status !== 0) throw new Error("Browser scenario discovery failed");
const browserReport = JSON.parse(browser.stdout);
if (browserReport.errors?.length)
  throw new Error("Browser discovery reported errors");
discovered.length = 0;
for (const suite of browserReport.suites) walk(suite);
const selected = inventory.scenarios
  .filter((scenario) => scenario.browser_qualification)
  .map(key);
if (
  !selected.length ||
  JSON.stringify([...discovered].sort()) !==
    JSON.stringify([...selected].sort())
)
  throw new Error(
    "Browser selection differs from the declared qualification subset",
  );
