import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mockLogger = {
  info: vi.fn(),
  warn: vi.fn(),
  error: vi.fn(),
  debug: vi.fn(),
  fatal: vi.fn(),
};
vi.mock("../logging", () => ({
  createLogger: () => mockLogger,
}));

describe("resolveBindHost", () => {
  const originalEnv = process.env.CORE_BIND_ADDR;

  beforeEach(() => {
    vi.clearAllMocks();
    delete process.env.CORE_BIND_ADDR;
    vi.resetModules();
  });

  afterEach(() => {
    if (originalEnv !== undefined) {
      process.env.CORE_BIND_ADDR = originalEnv;
    } else {
      delete process.env.CORE_BIND_ADDR;
    }
  });

  it('returns "127.0.0.1" when CORE_BIND_ADDR is unset', async () => {
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("127.0.0.1");
  });

  it("returns env var value when set", async () => {
    process.env.CORE_BIND_ADDR = "0.0.0.0";
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("0.0.0.0");
  });

  it("logs warning for non-loopback address", async () => {
    process.env.CORE_BIND_ADDR = "0.0.0.0";
    const { resolveBindHost } = await import("./bind");
    resolveBindHost();
    expect(mockLogger.warn).toHaveBeenCalledWith(
      { host: "0.0.0.0" },
      expect.stringContaining("non-loopback address 0.0.0.0"),
    );
  });

  it('does not warn for "127.0.0.1"', async () => {
    process.env.CORE_BIND_ADDR = "127.0.0.1";
    const { resolveBindHost } = await import("./bind");
    resolveBindHost();
    expect(mockLogger.warn).not.toHaveBeenCalled();
  });

  it('does not warn for "::1"', async () => {
    process.env.CORE_BIND_ADDR = "::1";
    const { resolveBindHost } = await import("./bind");
    resolveBindHost();
    expect(mockLogger.warn).not.toHaveBeenCalled();
  });

  it('normalizes "localhost" to "127.0.0.1" and does not warn', async () => {
    process.env.CORE_BIND_ADDR = "localhost";
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("127.0.0.1");
    expect(mockLogger.warn).not.toHaveBeenCalled();
  });

  it('does not warn for expanded IPv6 loopback "0:0:0:0:0:0:0:1"', async () => {
    process.env.CORE_BIND_ADDR = "0:0:0:0:0:0:0:1";
    const { resolveBindHost } = await import("./bind");
    resolveBindHost();
    expect(mockLogger.warn).not.toHaveBeenCalled();
  });

  it('does not warn for fully-padded IPv6 loopback "0000:0000:0000:0000:0000:0000:0000:0001"', async () => {
    process.env.CORE_BIND_ADDR = "0000:0000:0000:0000:0000:0000:0000:0001";
    const { resolveBindHost } = await import("./bind");
    resolveBindHost();
    expect(mockLogger.warn).not.toHaveBeenCalled();
  });
});
