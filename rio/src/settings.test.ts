import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, expect, it } from "vitest";
import type { AppPaths } from "./paths";
import { loadXaiSettingsFromSettingsJson } from "./settings";

const dirs: string[] = [];
afterEach(() => {
  for (const dir of dirs.splice(0))
    rmSync(dir, { recursive: true, force: true });
});
function load(xai: unknown) {
  const config = mkdtempSync(join(tmpdir(), "kiki-xai-settings-"));
  dirs.push(config);
  writeFileSync(join(config, "settings.json"), JSON.stringify({ xai }));
  return loadXaiSettingsFromSettingsJson({ config } as AppPaths);
}
it.each([
  "high",
  "none",
])("loads the persisted %s reasoning preference", (effort) => {
  expect(load({ reasoning_effort: effort }).reasoningEffort).toBe(effort);
});
it("keeps old settings compatible and rejects invalid reasoning", () => {
  expect(load({ voice: "Ara" }).reasoningEffort).toBeUndefined();
  expect(() => load({ reasoning_effort: "low" })).toThrow(
    "expected high or none",
  );
});
