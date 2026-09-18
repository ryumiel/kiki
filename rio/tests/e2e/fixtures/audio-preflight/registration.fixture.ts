import { describe, expect, it } from "vitest";
import { skipIfAudioPipelineUnavailable } from "../../utils/preflight";

const url = process.env.AUDIO_PREFLIGHT_URL ?? "ws://127.0.0.1:1";
const mode = process.env.AUDIO_PREFLIGHT_MODE;

if (mode === "direct-promise") {
  describe.skipIf(Promise.resolve(false) as never)(
    "audio preflight direct-Promise counterexample",
    () => {
      it("body is skipped because the unresolved false Promise is truthy", () => {
        throw new Error(
          "The direct Promise registration body must not execute",
        );
      });
    },
  );
  const register = await skipIfAudioPipelineUnavailable(url, 100);
  register("audio preflight awaited false", () => {
    it("body executes after awaiting availability", () => {
      expect(mode).toBe("direct-promise");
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
