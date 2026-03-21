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

/**
 * Contract test: the exact JSON shape produced by Rust's DesktopCommandError
 * (see crates/kiki-desktop/src/error.rs — serialization_produces_exact_contract_shape).
 * If either side changes, these tests break before the drift reaches production.
 */
describe("error payload contract", () => {
  it("normalizes the exact 3-key shape Rust serializes", () => {
    // This mirrors the Rust test `serialization_produces_exact_contract_shape`
    const rustPayload = {
      kind: "runtime",
      code: "agent_already_running",
      message: "agent already running",
    };

    const error = normalizeCommandError(rustPayload);

    expect(error).toBeInstanceOf(CommandError);
    expect(error.kind).toBe("runtime");
    expect(error.code).toBe("agent_already_running");
    expect(error.message).toBe("agent already running");
    expect(Object.keys(rustPayload)).toEqual(["kind", "code", "message"]);
  });

  it("normalizes all DesktopErrorKind variants", () => {
    for (const kind of ["runtime", "validation", "platform", "io", "state"]) {
      const error = normalizeCommandError({
        kind,
        code: "test_code",
        message: "test message",
      });
      expect(error.kind).toBe(kind);
    }
  });
});
