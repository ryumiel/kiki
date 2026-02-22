import * as fs from "fs";
import * as os from "os";
import * as path from "path";
import {
  resolveAppPaths,
  ensureDirs,
  loadApiKeyFromEnvFile,
  AppPaths,
} from "../paths";

describe("AppPaths resolution", () => {
  const originalEnv = { ...process.env };

  afterEach(() => {
    // Restore original env after each test
    process.env = { ...originalEnv };
  });

  it("Tier 1: JARVIS_DATA_DIR overrides all other detection", () => {
    const customRoot = path.join(os.tmpdir(), "jarvis-custom-test");
    process.env.JARVIS_DATA_DIR = customRoot;

    const paths = resolveAppPaths();

    expect(paths.root).toBe(customRoot);
    expect(paths.mode).toBe("custom");
    expect(paths.config).toBe(path.join(customRoot, "config"));
    expect(paths.logs).toBe(path.join(customRoot, "logs"));
    expect(paths.dcsBackups).toBe(path.join(customRoot, "dcs-backups"));
    expect(paths.runtime).toBe(path.join(customRoot, "runtime"));
  });

  it("Tier 2: JARVIS_DEV=1 walks up to find package.json and uses .jarvis-dev", () => {
    delete process.env.JARVIS_DATA_DIR;
    process.env.JARVIS_DEV = "1";

    const paths = resolveAppPaths();

    expect(paths.mode).toBe("dev");
    expect(paths.root).toContain(".jarvis-dev");
    // Should find repo root by walking up from __dirname
    expect(fs.existsSync(path.join(paths.root, "..", "package.json"))).toBe(true);
  });

  it("Tier 3: Fallback to platform-specific installed root (Windows)", () => {
    delete process.env.JARVIS_DATA_DIR;
    delete process.env.JARVIS_DEV;

    // Mock Windows platform
    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "win32" });

    const paths = resolveAppPaths();

    expect(paths.mode).toBe("installed");
    if (process.env.APPDATA) {
      expect(paths.root).toBe(path.join(process.env.APPDATA, "Jarvis"));
    }

    // Restore platform
    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("Tier 3: Fallback to XDG_DATA_HOME on Unix", () => {
    delete process.env.JARVIS_DATA_DIR;
    delete process.env.JARVIS_DEV;

    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "linux" });

    const xdgDataHome = path.join(os.tmpdir(), "xdg-data");
    process.env.XDG_DATA_HOME = xdgDataHome;

    const paths = resolveAppPaths();

    expect(paths.mode).toBe("installed");
    expect(paths.root).toBe(path.join(xdgDataHome, "jarvis"));

    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("Tier 3: Fallback to HOME/.local/share/jarvis on Unix when XDG_DATA_HOME not set", () => {
    delete process.env.JARVIS_DATA_DIR;
    delete process.env.JARVIS_DEV;
    delete process.env.XDG_DATA_HOME;

    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "linux" });

    const homeDir = process.env.HOME || os.homedir();
    const paths = resolveAppPaths();

    expect(paths.mode).toBe("installed");
    expect(paths.root).toBe(path.join(homeDir, ".local", "share", "jarvis"));

    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("ensureDirs creates all subdirectories", () => {
    const testRoot = path.join(os.tmpdir(), "jarvis-ensure-test-" + Date.now());
    const paths: AppPaths = {
      root: testRoot,
      config: path.join(testRoot, "config"),
      logs: path.join(testRoot, "logs"),
      dcsBackups: path.join(testRoot, "dcs-backups"),
      runtime: path.join(testRoot, "runtime"),
      mode: "custom",
    };

    ensureDirs(paths);

    expect(fs.existsSync(paths.root)).toBe(true);
    expect(fs.existsSync(paths.config)).toBe(true);
    expect(fs.existsSync(paths.logs)).toBe(true);
    expect(fs.existsSync(paths.dcsBackups)).toBe(true);
    expect(fs.existsSync(paths.runtime)).toBe(true);

    // Cleanup
    fs.rmSync(testRoot, { recursive: true, force: true });
  });

  it("loadApiKeyFromEnvFile loads only XAI_API_KEY from config/.env", () => {
    const testRoot = path.join(os.tmpdir(), "jarvis-env-test-" + Date.now());
    const configDir = path.join(testRoot, "config");
    fs.mkdirSync(configDir, { recursive: true });

    const envFilePath = path.join(configDir, ".env");
    fs.writeFileSync(
      envFilePath,
      "XAI_API_KEY=sk-from-file\nTEST_VAR_PATHS=should_not_load\n"
    );

    const paths: AppPaths = {
      root: testRoot,
      config: configDir,
      logs: path.join(testRoot, "logs"),
      dcsBackups: path.join(testRoot, "dcs-backups"),
      runtime: path.join(testRoot, "runtime"),
      mode: "custom",
    };

    delete process.env.XAI_API_KEY;
    delete process.env.TEST_VAR_PATHS;

    loadApiKeyFromEnvFile(paths);

    expect(process.env.XAI_API_KEY).toBe("sk-from-file");
    expect(process.env.TEST_VAR_PATHS).toBeUndefined();

    // Cleanup
    fs.rmSync(testRoot, { recursive: true, force: true });
  });
});
