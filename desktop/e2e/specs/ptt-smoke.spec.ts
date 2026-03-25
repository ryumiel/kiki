import { type PttSmokeResult, runPttSmoke } from "../../src/core/pttApi";
import { expect, test } from "../fixtures";

async function invokeRunPttSmoke(
  _tauriPage: import("@playwright/test").Page,
  holdMs: number,
): Promise<PttSmokeResult> {
  return runPttSmoke("TX3", holdMs);
}

test.describe("Kiki Launcher - Non-interactive PTT smoke", () => {
  test("run_ptt_smoke returns successful ICS release state", async ({
    tauriPage,
  }) => {
    const result = await invokeRunPttSmoke(tauriPage, 1200);

    expect(result.channel).toBe("TX3");
    expect(result.hold_ms).toBe(1200);
    expect(result.elapsed_ms).toBeGreaterThanOrEqual(1200);
    expect(result.session_active_after_release).toBe(false);
  });

  test("run_ptt_smoke can execute repeatedly without stuck session", async ({
    tauriPage,
  }) => {
    const runs: PttSmokeResult[] = [];

    for (let index = 0; index < 3; index += 1) {
      runs.push(await invokeRunPttSmoke(tauriPage, 600));
    }

    for (const run of runs) {
      expect(run.channel).toBe("TX3");
      expect(run.session_active_after_release).toBe(false);
      expect(run.elapsed_ms).toBeGreaterThanOrEqual(600);
    }
  });
});
