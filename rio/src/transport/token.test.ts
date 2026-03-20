import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

describe("verifyToken", () => {
  it("accepts matching tokens", async () => {
    const { verifyToken } = await import("./token");
    expect(verifyToken("abc123", "abc123")).toBe(true);
  });

  it("rejects mismatched tokens", async () => {
    const { verifyToken } = await import("./token");
    expect(verifyToken("abc123", "xyz789")).toBe(false);
  });

  it("rejects different length tokens", async () => {
    const { verifyToken } = await import("./token");
    expect(verifyToken("short", "longer-token")).toBe(false);
  });

  it("rejects empty provided token", async () => {
    const { verifyToken } = await import("./token");
    expect(verifyToken("abc123", "")).toBe(false);
  });
});

describe("loadIpcToken", () => {
  const originalEnv = process.env;

  beforeEach(() => {
    vi.resetModules();
    process.env = { ...originalEnv };
  });

  afterEach(() => {
    process.env = originalEnv;
  });

  it("returns env var token when set", async () => {
    process.env.KIKI_IPC_TOKEN = "test-token-from-env";
    const { loadIpcToken } = await import("./token");
    expect(loadIpcToken()).toBe("test-token-from-env");
  });

  it("returns null when no token source available", async () => {
    delete process.env.KIKI_IPC_TOKEN;
    delete process.env.KIKI_DATA_DIR;
    const { loadIpcToken } = await import("./token");
    expect(loadIpcToken()).toBeNull();
  });

  it("trims whitespace from env token", async () => {
    process.env.KIKI_IPC_TOKEN = "  trimmed-token  ";
    const { loadIpcToken } = await import("./token");
    expect(loadIpcToken()).toBe("trimmed-token");
  });
});
