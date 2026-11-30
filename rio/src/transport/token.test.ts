import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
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

  it("loads token from file when KIKI_DATA_DIR is set", async () => {
    delete process.env.KIKI_IPC_TOKEN;
    const tmpDir = mkdtempSync(join(tmpdir(), "kiki-token-test-"));
    try {
      writeFileSync(join(tmpDir, "ipc-token"), "file-based-token");
      process.env.KIKI_DATA_DIR = tmpDir;
      const { loadIpcToken } = await import("./token");
      expect(loadIpcToken()).toBe("file-based-token");
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("trims whitespace from file token", async () => {
    delete process.env.KIKI_IPC_TOKEN;
    const tmpDir = mkdtempSync(join(tmpdir(), "kiki-token-test-"));
    try {
      writeFileSync(
        join(tmpDir, "ipc-token"),
        "  file-token-with-whitespace\n",
      );
      process.env.KIKI_DATA_DIR = tmpDir;
      const { loadIpcToken } = await import("./token");
      expect(loadIpcToken()).toBe("file-token-with-whitespace");
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("returns null when token file is missing", async () => {
    delete process.env.KIKI_IPC_TOKEN;
    const tmpDir = mkdtempSync(join(tmpdir(), "kiki-token-test-"));
    try {
      // No ipc-token file written
      process.env.KIKI_DATA_DIR = tmpDir;
      const { loadIpcToken } = await import("./token");
      expect(loadIpcToken()).toBeNull();
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it("rejects traversal before reading the normalized neighbor token", async () => {
    delete process.env.KIKI_IPC_TOKEN;
    const tmpDir = mkdtempSync(join(tmpdir(), "kiki-token-path-test-"));
    try {
      writeFileSync(join(tmpDir, "ipc-token"), "wrong-neighbor-token");
      process.env.KIKI_DATA_DIR = tmpDir + "/missing/..";
      const { loadIpcToken, reloadIpcToken } = await import("./token");
      expect(loadIpcToken).toThrow(/KIKI_DATA_DIR/);
      expect(reloadIpcToken).toThrow(/KIKI_DATA_DIR/);
      process.env.KIKI_IPC_TOKEN = "explicit-token";
      expect(loadIpcToken()).toBe("explicit-token");
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });

  it.skipIf(process.platform === "win32")(
    "preserves a trailing space in the Unix token directory",
    async () => {
      delete process.env.KIKI_IPC_TOKEN;
      const tmpDir = mkdtempSync(join(tmpdir(), "kiki-token-space-test-"));
      try {
        const real = join(tmpDir, "protected ");
        const neighbor = join(tmpDir, "protected");
        mkdirSync(real);
        mkdirSync(neighbor);
        writeFileSync(join(real, "ipc-token"), "correct-token");
        writeFileSync(join(neighbor, "ipc-token"), "wrong-neighbor-token");
        process.env.KIKI_DATA_DIR = real;
        const { loadIpcToken, reloadIpcToken } = await import("./token");
        expect(loadIpcToken()).toBe("correct-token");
        expect(reloadIpcToken()).toBe("correct-token");
      } finally {
        rmSync(tmpDir, { recursive: true, force: true });
      }
    },
  );

  it("env var takes precedence over file", async () => {
    process.env.KIKI_IPC_TOKEN = "env-wins";
    const tmpDir = mkdtempSync(join(tmpdir(), "kiki-token-test-"));
    try {
      writeFileSync(join(tmpDir, "ipc-token"), "file-token");
      process.env.KIKI_DATA_DIR = tmpDir;
      const { loadIpcToken } = await import("./token");
      expect(loadIpcToken()).toBe("env-wins");
    } finally {
      rmSync(tmpDir, { recursive: true, force: true });
    }
  });
});
