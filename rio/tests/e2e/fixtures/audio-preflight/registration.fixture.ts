import { describe, expect, it } from "vitest";
import { skipIfAudioPipelineUnavailable } from "../../utils/preflight";

const url = process.env.AUDIO_PREFLIGHT_URL ?? "ws://127.0.0.1:1";
const mode = process.env.AUDIO_PREFLIGHT_MODE;

if (mode === "direct-promise") {
  const registration = skipIfAudioPipelineUnavailable(url, 100);
  describe("audio preflight direct-Promise contract", () => {
    it("returns a Promise that callers must await before collection", async () => {
      expect(registration).toBeInstanceOf(Promise);
      expect(typeof (await registration)).toBe("function");
    });
  });
} else {
  const register = await skipIfAudioPipelineUnavailable(url, 100);
  register(`audio preflight ${mode}`, () => {
    it(`body executes only for the available ${mode} fixture`, () => {
      expect(mode).toBe("available");
    });
  });
}
