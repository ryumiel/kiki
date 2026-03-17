/**
 * Scenario loader for e2e tests.
 * Loads JSON scenario files from tests/e2e/scenarios/.
 * Named yaml-loader for API compatibility — uses JSON since
 * js-yaml is not in project dependencies.
 */
import * as fs from "node:fs";
import * as path from "node:path";
import type { TestCase, TestMode, TestScenario } from "../types";

const SCENARIOS_DIR = path.resolve(__dirname, "..", "scenarios");

export function loadScenario(filename: string): TestScenario {
  const filePath = path.join(SCENARIOS_DIR, filename);
  const raw = fs.readFileSync(filePath, "utf8");
  return JSON.parse(raw) as TestScenario;
}

export function loadAllScenarios(): TestScenario[] {
  if (!fs.existsSync(SCENARIOS_DIR)) return [];

  return fs
    .readdirSync(SCENARIOS_DIR)
    .filter((f) => f.endsWith(".json"))
    .map((f) => loadScenario(f));
}

export function filterByMode(
  scenario: TestScenario,
  mode: TestMode,
): TestCase[] {
  return scenario.test_cases.filter((tc) => {
    if (tc.skip_reason) {
      console.log(`[scenario] Skipping "${tc.name}": ${tc.skip_reason}`);
      return false;
    }
    return tc.modes.includes(mode);
  });
}

export function getActiveTestCases(
  scenario: TestScenario,
  mode: TestMode,
): TestCase[] {
  return filterByMode(scenario, mode);
}
