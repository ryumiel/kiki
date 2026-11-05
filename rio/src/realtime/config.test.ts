import { beforeEach, describe, expect, it, vi } from "vitest";
import { loadXaiConfig } from "./config";

describe("loadXaiConfig", () => {
  beforeEach(() => {
    vi.unstubAllEnvs();
    delete process.env.XAI_API_KEY;
    delete process.env.XAI_MODEL;
    delete process.env.XAI_VOICE;
  });

  it("returns null when XAI_API_KEY missing", () => {
    const cfg = loadXaiConfig({ model: "grok-2-realtime", voice: "Ara" });
    expect(cfg).toBeNull();
  });

  it("merges settings overrides for model/voice", () => {
    process.env.XAI_API_KEY = "sk-test";

    const cfg = loadXaiConfig({ model: "grok-2-realtime", voice: "Ara" });
    expect(cfg).not.toBeNull();
    expect(cfg?.apiKey).toBe("sk-test");
    expect(cfg?.model).toBe("grok-2-realtime");
    expect(cfg?.voice).toBe("Ara");
  });

  it("ignores XAI_MODEL/XAI_VOICE env vars (model/voice come from settings.json)", () => {
    process.env.XAI_API_KEY = "sk-test";
    process.env.XAI_MODEL = "grok-override";
    process.env.XAI_VOICE = "Sal";

    const cfg = loadXaiConfig({ model: "grok-2-realtime", voice: "Ara" });
    expect(cfg?.model).toBe("grok-2-realtime");
    expect(cfg?.voice).toBe("Ara");
  });
  it("passes the persisted reasoning preference to the provider", () => {
    process.env.XAI_API_KEY = "fixture-only";
    expect(loadXaiConfig({ reasoningEffort: "none" })?.reasoningEffort).toBe(
      "none",
    );
  });
});
