import { describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";
import {
  CommandError,
  invokeCommand,
  normalizeCommandError,
} from "../core/invoke";

describe("normalizeCommandError", () => {
  it("preserves structured tauri payloads", () => {
    const error = normalizeCommandError({
      kind: "runtime",
      code: "audio_hardware",
      message: "Failed to start audio capture: device missing",
    });

    expect(error).toBeInstanceOf(CommandError);
    expect(error.kind).toBe("runtime");
    expect(error.code).toBe("audio_hardware");
    expect(error.message).toBe("Failed to start audio capture: device missing");
    expect(String(error)).toBe("Failed to start audio capture: device missing");
  });

  it("falls back safely when object serialization throws", () => {
    const circular: Record<string, unknown> = {
      kind: "runtime",
      code: "circular_error",
    };
    circular.self = circular;

    const error = normalizeCommandError(circular);

    expect(error).toBeInstanceOf(CommandError);
    expect(error.kind).toBe("runtime");
    expect(error.code).toBe("circular_error");
    expect(error.message).toBe("[object Object]");
  });
});

describe("invokeCommand", () => {
  it("throws a normalized CommandError", async () => {
    vi.mocked(invoke).mockRejectedValueOnce({
      kind: "validation",
      code: "invalid_voice_id",
      message: "Invalid voice ID: 'bad'",
    });

    await expect(
      invokeCommand("play_voice_sample", { voiceId: "bad" }),
    ).rejects.toMatchObject({
      name: "CommandError",
      kind: "validation",
      code: "invalid_voice_id",
      message: "Invalid voice ID: 'bad'",
    });
  });
});
