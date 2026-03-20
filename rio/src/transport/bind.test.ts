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

  it('returns "127.0.0.1" for whitespace-only CORE_BIND_ADDR', async () => {
    process.env.CORE_BIND_ADDR = "   ";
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

  it('does not warn for "127.0.0.2" (any 127.x loopback)', async () => {
    process.env.CORE_BIND_ADDR = "127.0.0.2";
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

  it('normalizes "LOCALHOST" (case-insensitive) to "127.0.0.1"', async () => {
    process.env.CORE_BIND_ADDR = "LOCALHOST";
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("127.0.0.1");
    expect(mockLogger.warn).not.toHaveBeenCalled();
  });

  it('rejects IPv6 "::1" and falls back to 127.0.0.1 with warning', async () => {
    process.env.CORE_BIND_ADDR = "::1";
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("127.0.0.1");
    expect(mockLogger.warn).toHaveBeenCalledWith(
      { value: "::1" },
      expect.stringContaining("not a valid IPv4 address"),
    );
  });

  it("rejects expanded IPv6 and falls back to 127.0.0.1 with warning", async () => {
    process.env.CORE_BIND_ADDR = "0:0:0:0:0:0:0:1";
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("127.0.0.1");
    expect(mockLogger.warn).toHaveBeenCalledWith(
      { value: "0:0:0:0:0:0:0:1" },
      expect.stringContaining("not a valid IPv4 address"),
    );
  });

  it("rejects hostname and falls back to 127.0.0.1 with warning", async () => {
    process.env.CORE_BIND_ADDR = "my-host";
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("127.0.0.1");
    expect(mockLogger.warn).toHaveBeenCalledWith(
      { value: "my-host" },
      expect.stringContaining("not a valid IPv4 address"),
    );
  });

  it("rejects host:port format and falls back to 127.0.0.1 with warning", async () => {
    process.env.CORE_BIND_ADDR = "127.0.0.1:7200";
    const { resolveBindHost } = await import("./bind");
    expect(resolveBindHost()).toBe("127.0.0.1");
    expect(mockLogger.warn).toHaveBeenCalledWith(
      { value: "127.0.0.1:7200" },
      expect.stringContaining("not a valid IPv4 address"),
    );
  });
});
