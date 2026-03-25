import type { PttSmokeResult } from "../../src/core/pttApi";
import { expect, test } from "../fixtures";

async function invokeRunPttSmoke(
  tauriPage: import("@playwright/test").Page,
  holdMs: number,
): Promise<PttSmokeResult> {
  return tauriPage.evaluate(async (hold) => {
    const win = window as unknown as {
      __TAURI_INTERNALS__?: {
        invoke?: (
          cmd: string,
          args?: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };

    if (!win.__TAURI_INTERNALS__?.invoke) {
      throw new Error("Tauri invoke bridge is unavailable");
    }

    return await win.__TAURI_INTERNALS__.invoke("run_ptt_smoke", {
      channel: "TX3",
      hold_ms: hold,
    });
  }, holdMs) as Promise<PttSmokeResult>;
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
