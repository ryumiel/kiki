import { execFileSync } from "node:child_process";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { configuredProvider } from "../conversation/config";
import {
  type AppPaths,
  loadApiKeyFromEnvFile,
  resolveAppPaths,
  resolveCustomDataRoot,
} from "../paths";

describe("AppPaths resolution", () => {
  const originalEnv = { ...process.env };

  afterEach(() => {
    // Restore original env after each test
    process.env = { ...originalEnv };
  });

  it("Tier 1: KIKI_DATA_DIR overrides all other detection", () => {
    const customRoot = path.join(os.tmpdir(), "kiki-custom-test");
    process.env.KIKI_DATA_DIR = customRoot;

    const paths = resolveAppPaths();

    expect(paths.root).toBe(customRoot);
    expect(paths.mode).toBe("custom");
    expect(paths.config).toBe(path.join(customRoot, "config"));
    expect(paths.logs).toBe(path.join(customRoot, "logs"));
    expect(paths.dcsBackups).toBe(path.join(customRoot, "dcs-backups"));
    expect(paths.runtime).toBe(path.join(customRoot, "runtime"));
  });

  it("Tier 2: KIKI_DEV=1 uses per-checkout data", () => {
    delete process.env.KIKI_DATA_DIR;
    process.env.KIKI_DEV = "1";

    const paths = resolveAppPaths();

    expect(paths.mode).toBe("dev");
    if (process.platform === "darwin") {
      expect(path.basename(paths.root)).toMatch(/^\.kd-[0-9a-f]{16}$/);
    } else {
      expect(path.basename(path.dirname(paths.root))).toBe("kiki-dev");
      expect(path.basename(paths.root)).toMatch(/^[0-9a-f]{16}$/);
    }
  });

  it("derives the development profile and backups from a Go-only checkout", () => {
    const checkout = fs.realpathSync.native(
      fs.mkdtempSync(path.join(os.tmpdir(), "kiki-go-checkout-")),
    );
    try {
      const member = path.join(checkout, "member");
      fs.mkdirSync(member);
      fs.mkdirSync(path.join(checkout, "kiki-rio"));
      fs.writeFileSync(path.join(checkout, "Cargo.toml"), "[workspace]\n");
      fs.writeFileSync(
        path.join(checkout, "kiki-rio/go.mod"),
        "module example.test/rio\n",
      );
      fs.writeFileSync(path.join(member, "Cargo.toml"), "[package]\n");
      // resolveAppPaths starts its search at the module's directory.
      for (const file of ["paths.ts", "logging.ts", "managed-output.ts"]) {
        fs.copyFileSync(
          path.resolve(__dirname, "..", file),
          path.join(member, file),
        );
      }
      const env: NodeJS.ProcessEnv = {
        ...process.env,
        KIKI_DEV: "1",
        APPDATA: checkout,
        XDG_DATA_HOME: checkout,
        NODE_PATH: path.resolve(__dirname, "../../node_modules"),
        TS_NODE_PROJECT: path.resolve(__dirname, "../../tsconfig.json"),
      };
      delete env.KIKI_DATA_DIR;
      const paths: AppPaths = JSON.parse(
        execFileSync(
          process.execPath,
          [
            "-r",
            require.resolve("ts-node/register/transpile-only"),
            "-e",
            "process.stdout.write(JSON.stringify(require('./paths.ts').resolveAppPaths()))",
          ],
          {
            cwd: member,
            env,
            encoding: "utf8",
            timeout: 4000,
            killSignal: "SIGKILL",
          },
        ),
      );
      const name =
        process.platform === "win32"
          ? checkout.replaceAll("\\", "/").toLowerCase()
          : checkout;
      let hash = 0xcbf29ce484222325n;
      for (const byte of Buffer.from(name)) {
        hash = BigInt.asUintN(64, (hash ^ BigInt(byte)) * 0x100000001b3n);
      }
      const fingerprint = hash.toString(16).padStart(16, "0");
      expect(paths.mode).toBe("dev");
      expect(paths.root).toBe(
        process.platform === "darwin"
          ? path.join(checkout, `.kd-${fingerprint}`)
          : path.join(checkout, "kiki-dev", fingerprint),
      );
      expect(paths.dcsBackups).toBe(
        path.join(checkout, ".kiki-dev", "dcs-backups"),
      );
    } finally {
      fs.rmSync(checkout, { recursive: true, force: true });
    }
  });

  it("fits macOS development management under a longer home directory", () => {
    delete process.env.KIKI_DATA_DIR;
    delete process.env.XDG_DATA_HOME;
    process.env.KIKI_DEV = "1";
    process.env.HOME = "/Users/developer-with-long-home-name";
    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "darwin" });
    try {
      const { root } = resolveAppPaths();
      expect(path.posix.dirname(root)).toBe(process.env.HOME);
      expect(path.posix.basename(root)).toMatch(/^\.kd-[0-9a-f]{16}$/);
      expect(
        Buffer.byteLength(`${root}/runtime/integration-admin/integration.sock`),
      ).toBeLessThan(104);
      process.env.HOME = "/missing/../fixture-home";
      expect(() => resolveAppPaths()).toThrow(/parent traversal/);
    } finally {
      Object.defineProperty(process, "platform", { value: originalPlatform });
    }
  });

  it("Tier 3: Fallback to platform-specific installed root (Windows)", () => {
    delete process.env.KIKI_DATA_DIR;
    delete process.env.KIKI_DEV;

    process.env.APPDATA = "C:/fixture-app-data";
    // Mock Windows platform
    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "win32" });

    const paths = resolveAppPaths();

    expect(paths.mode).toBe("installed");
    expect(paths.root).toBe(path.win32.join(process.env.APPDATA, "Kiki"));

    // Restore platform
    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("Tier 3: Fallback to XDG_DATA_HOME on Unix", () => {
    delete process.env.KIKI_DATA_DIR;
    delete process.env.KIKI_DEV;

    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "linux" });

    const xdgDataHome = "/fixture-xdg-data";
    process.env.XDG_DATA_HOME = xdgDataHome;

    const paths = resolveAppPaths();

    expect(paths.mode).toBe("installed");
    expect(paths.root).toBe(path.posix.join(xdgDataHome, "kiki"));

    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("Tier 3: Fallback to HOME/.local/share/kiki on Unix when XDG_DATA_HOME not set", () => {
    delete process.env.KIKI_DATA_DIR;
    delete process.env.KIKI_DEV;
    delete process.env.XDG_DATA_HOME;

    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "linux" });

    const homeDir = "/fixture-home";
    process.env.HOME = homeDir;
    const paths = resolveAppPaths();

    expect(paths.mode).toBe("installed");
    expect(paths.root).toBe(
      path.posix.join(homeDir, ".local", "share", "kiki"),
    );

    Object.defineProperty(process, "platform", { value: originalPlatform });
  });

  it("uses the same development root for the npm dev entry point", () => {
    delete process.env.KIKI_DATA_DIR;
    delete process.env.KIKI_DEV;
    process.env.npm_lifecycle_event = "dev";
    const dev = resolveAppPaths();
    process.env.npm_lifecycle_event = "start";
    expect(resolveAppPaths().root).not.toBe(dev.root);
    process.env.KIKI_DEV = "1";
    expect(resolveAppPaths().root).toBe(dev.root);
  });

  it("rejects custom paths with parent traversal", () => {
    process.env.KIKI_DATA_DIR = `${os.tmpdir()}${path.sep}missing${path.sep}..${path.sep}protected`;
    expect(() => resolveAppPaths()).toThrow(/parent traversal/);
  });

  it("requires a local Windows drive and an application directory", () => {
    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "win32" });
    try {
      for (const invalid of [
        "/fixture",
        "C:/",
        "C:fixture",
        "C:/folder/../fixture",
        "C:/fixture. ",
        "//server/share/fixture",
      ]) {
        process.env.KIKI_DATA_DIR = invalid;
        expect(() => resolveCustomDataRoot()).toThrow(/KIKI_DATA_DIR/);
      }
      for (const valid of ["C:/fixture", "\\\\?\\C:\\fixture"]) {
        process.env.KIKI_DATA_DIR = valid;
        expect(resolveCustomDataRoot()).toBe(valid);
      }
    } finally {
      Object.defineProperty(process, "platform", { value: originalPlatform });
    }
  });

  it("validates APPDATA before appending the Windows application name", () => {
    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "win32" });
    try {
      delete process.env.KIKI_DATA_DIR;
      delete process.env.KIKI_DEV;
      process.env.APPDATA = "C:";
      expect(() => resolveAppPaths()).toThrow(/Windows app data directory/);
      process.env.APPDATA = "C:\\";
      expect(resolveAppPaths().root).toBe("C:\\Kiki");
    } finally {
      Object.defineProperty(process, "platform", { value: originalPlatform });
    }
  });

  it("uses the same whitespace rule for a supplied override as Rust", () => {
    process.env.KIKI_DATA_DIR = "\u0085";
    expect(resolveCustomDataRoot()).toBeUndefined();
    process.env.KIKI_DATA_DIR = "\ufeff";
    expect(() => resolveCustomDataRoot()).toThrow(/KIKI_DATA_DIR/);
  });

  it("preserves meaningful Unix spaces and rejects the filesystem root", () => {
    const originalPlatform = process.platform;
    Object.defineProperty(process, "platform", { value: "linux" });
    try {
      process.env.KIKI_DATA_DIR = "/";
      expect(() => resolveCustomDataRoot()).toThrow(/KIKI_DATA_DIR/);
      process.env.KIKI_DATA_DIR = "/fixture with trailing space ";
      expect(resolveCustomDataRoot()).toBe("/fixture with trailing space ");
    } finally {
      Object.defineProperty(process, "platform", { value: originalPlatform });
    }
  });

  it("prepares Grok without creating directories under the protected root", () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), "kiki-rio-protected-"));
    try {
      const obstacle = path.join(root, "logs");
      fs.writeFileSync(obstacle, "leave intact");
      process.env.KIKI_DATA_DIR = root;
      process.env.KIKI_LOG_DIR = path.join(root, "separate-logs");
      delete process.env.XAI_API_KEY;
      expect(
        configuredProvider({
          provider: "grok",
          mode: "dcs",
          voiceRoute: "kiki_integration",
        }),
      ).toBeNull();
      expect(fs.readdirSync(root)).toEqual(["logs"]);
      expect(fs.readFileSync(obstacle, "utf8")).toBe("leave intact");
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it("loadApiKeyFromEnvFile loads only XAI_API_KEY from config/.env", () => {
    const testRoot = path.join(os.tmpdir(), `kiki-env-test-${Date.now()}`);
    const configDir = path.join(testRoot, "config");
    fs.mkdirSync(configDir, { recursive: true });

    const envFilePath = path.join(configDir, ".env");
    fs.writeFileSync(
      envFilePath,
      "XAI_API_KEY=sk-from-file\nTEST_VAR_PATHS=should_not_load\n",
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
