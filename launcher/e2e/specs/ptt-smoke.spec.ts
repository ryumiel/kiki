import { test, expect } from '../fixtures';

type PttSmokeResult = {
  channel: 'Radio1' | 'Radio2' | 'Ics' | 'JarvisDirect' | 'ReservedMp';
  hold_ms: number;
  elapsed_ms: number;
  session_active_after_release: boolean;
};

async function invokeRunPttSmoke(
  tauriPage: import('@playwright/test').Page,
  holdMs: number,
): Promise<PttSmokeResult> {
  return tauriPage.evaluate(async (hold) => {
    const win = window as unknown as {
      __TAURI_INTERNALS__?: {
        invoke?: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
      };
    };

    if (!win.__TAURI_INTERNALS__?.invoke) {
      throw new Error('Tauri invoke bridge is unavailable');
    }

    return await win.__TAURI_INTERNALS__.invoke('run_ptt_smoke', {
      channel: 'Ics',
      holdMs: hold,
    });
  }, holdMs) as Promise<PttSmokeResult>;
}

test.describe('Jarvis Launcher - Non-interactive PTT smoke', () => {
  test('run_ptt_smoke returns successful ICS release state', async ({ tauriPage }) => {
    const result = await invokeRunPttSmoke(tauriPage, 1200);

    expect(result.channel).toBe('Ics');
    expect(result.hold_ms).toBe(1200);
    expect(result.elapsed_ms).toBeGreaterThanOrEqual(1200);
    expect(result.session_active_after_release).toBe(false);
  });

  test('run_ptt_smoke can execute repeatedly without stuck session', async ({ tauriPage }) => {
    const runs: PttSmokeResult[] = [];

    for (let index = 0; index < 3; index += 1) {
      runs.push(await invokeRunPttSmoke(tauriPage, 600));
    }

    for (const run of runs) {
      expect(run.channel).toBe('Ics');
      expect(run.session_active_after_release).toBe(false);
      expect(run.elapsed_ms).toBeGreaterThanOrEqual(600);
    }
  });
});
