import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, rmSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { WebSocketServer } from "ws";
import { CONTRACT_VERSION } from "../contracts/index";
import { configuredProvider } from "../conversation/config";
import { RioCoordinator } from "../coordinator/coordinator";
import { selectCloudSource } from "./native-source";

const cleanup: Array<() => unknown> = [];
afterEach(async () => {
  for (const close of cleanup.splice(0).reverse()) await close();
  vi.unstubAllEnvs();
});

it("keeps legacy default and accepts only explicit native client selection", () => {
  expect(selectCloudSource(undefined)).toBe("legacy");
  expect(selectCloudSource("legacy")).toBe("legacy");
  expect(selectCloudSource("native_client")).toBe("native_client");
  expect(() => selectCloudSource("other")).toThrow(/RIO_CLOUD_SOURCE/);
});

it.each([
  ["legacy", "openai"],
  ["native_client", "grok"],
  ["other", "grok"],
  ["legacy", "other"],
])("rejects source=%s provider=%s before provider directory setup", (source, provider) => {
  const root = mkdtempSync(path.join(tmpdir(), "kiki-config-"));
  cleanup.push(() => rmSync(root, { recursive: true, force: true }));
  const app = path.join(root, "unallocated");
  vi.stubEnv("KIKI_DATA_DIR", app);
  vi.stubEnv("RIO_CLOUD_SOURCE", source);
  vi.stubEnv("RIO_PROVIDER", provider);
  expect(() => configuredProvider()).toThrow(
    /RIO_CLOUD_SOURCE.*RIO_PROVIDER.*Supported/,
  );
  expect(existsSync(app)).toBe(false);
});

it.each([
  "legacy",
  "native_client",
])("selects the %s deterministic variant", (source) => {
  vi.stubEnv("RIO_CLOUD_SOURCE", source);
  vi.stubEnv("RIO_PROVIDER", "deterministic");
  const provider = configuredProvider();
  expect(provider?.capabilities.media).toBe(
    source === "legacy" ? "none" : "native",
  );
  expect(!!provider?.native).toBe(source === "native_client");
});

it("omitted selectors retain unavailable Grok without credentials", () => {
  const root = mkdtempSync(path.join(tmpdir(), "kiki-grok-"));
  cleanup.push(() => rmSync(root, { recursive: true, force: true }));
  vi.stubEnv("KIKI_DATA_DIR", root);
  vi.stubEnv("RIO_CLOUD_SOURCE", undefined);
  vi.stubEnv("RIO_PROVIDER", undefined);
  vi.stubEnv("XAI_API_KEY", "");
  expect(configuredProvider()).toBeNull();
});

it.each([
  ["legacy", "openai"],
  ["native_client", "grok"],
  ["other", "grok"],
  ["legacy", "other"],
])(
  "production rejects source=%s provider=%s before endpoint or credential setup",
  async (source, provider) => {
    const root = mkdtempSync(path.join(tmpdir(), "kiki-reject-"));
    cleanup.push(() => rmSync(root, { recursive: true, force: true }));
    const app = path.join(root, "unallocated");
    const child = spawn(
      process.execPath,
      ["-r", "ts-node/register", "src/index.ts"],
      {
        cwd: path.resolve(__dirname, "../.."),
        env: {
          ...process.env,
          KIKI_DATA_DIR: app,
          RIO_CLOUD_SOURCE: source,
          RIO_PROVIDER: provider,
          RIO_CODEX_AUTH_PATH: "/definitely/missing/private.json",
        },
        stdio: "pipe",
      },
    );
    let diagnostics = "";
    child.stdout.on("data", (bytes) => {
      diagnostics += bytes.toString();
    });
    child.stderr.on("data", (bytes) => {
      diagnostics += bytes.toString();
    });
    cleanup.push(async () => {
      if (child.exitCode === null && child.signalCode === null) {
        const exit = once(child, "exit");
        child.kill("SIGTERM");
        await exit;
      }
    });
    const [code] = await once(child, "exit");
    expect(code).not.toBe(0);
    expect(diagnostics).toMatch(
      /RIO_CLOUD_SOURCE=.*RIO_PROVIDER=.*Supported routes/,
    );
    expect(diagnostics).not.toMatch(
      /IPC token loaded|Audio WS server listening|Connected to core/,
    );
    expect(existsSync(app)).toBe(false);
  },
  10000,
);

async function coreFixture() {
  const audio = new WebSocketServer({ port: 0, host: "127.0.0.1" });
  await once(audio, "listening");
  let audioConnections = 0;
  audio.on("connection", () => audioConnections++);
  const audioPort = (audio.address() as net.AddressInfo).port;
  const control = new WebSocketServer({ port: 0, host: "127.0.0.1" });
  await once(control, "listening");
  let controlConnections = 0;
  control.on("connection", (socket) => {
    controlConnections++;
    socket.on("message", (bytes) => {
      const message = JSON.parse(bytes.toString());
      if (message.type === "handshake")
        socket.send(
          JSON.stringify({
            type: "handshake",
            role: "core",
            version: CONTRACT_VERSION,
            audio_ws_port: audioPort,
          }),
        );
      if (message.type === "health")
        socket.send(
          JSON.stringify({ type: "health_ack", timestamp: message.timestamp }),
        );
    });
  });
  cleanup.push(async () => {
    for (const server of [control, audio]) {
      for (const client of server.clients) client.terminate();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });
  return {
    coreUrl: `ws://127.0.0.1:${(control.address() as net.AddressInfo).port}`,
    audioUrl: `ws://127.0.0.1:${audioPort}`,
    audioConnections: () => audioConnections,
    controlConnections: () => controlConnections,
  };
}

it.each([
  [false, undefined],
  [false, ""],
  [false, "explicit"],
  [true, undefined],
  [true, "explicit"],
] as const)("control-only=%s audio address=%s preserves control readiness across replacement", async (controlOnly, address) => {
  const core = await coreFixture();
  const coordinator = new RioCoordinator(core.coreUrl, {
    token: "fixture",
    audioUrl: address === "explicit" ? core.audioUrl : address,
    controlOnly,
  });
  cleanup.push(() => coordinator.disconnect());
  await coordinator.connectToCore();
  expect(coordinator.isReady()).toBe(true);
  if (!controlOnly)
    await vi.waitFor(() => expect(core.audioConnections()).toBe(1));
  await coordinator.connectToCore();
  expect(coordinator.isReady()).toBe(true);
  if (!controlOnly)
    await vi.waitFor(() => expect(core.audioConnections()).toBe(2));
  await new Promise((resolve) => setTimeout(resolve, 50));
  expect(core.controlConnections()).toBe(2);
  expect(core.audioConnections()).toBe(controlOnly ? 0 : 2);
});

it.skipIf(process.platform !== "darwin")(
  "production native composition starts with an occupied inherited PCM port and never connects Core audio",
  async () => {
    const core = await coreFixture();
    const pcm = net.createServer();
    pcm.listen(0, "127.0.0.1");
    await once(pcm, "listening");
    cleanup.push(
      () => new Promise<void>((resolve) => pcm.close(() => resolve())),
    );
    const root = mkdtempSync("/private/tmp/kiki-compose-");
    cleanup.push(() => rmSync(root, { recursive: true, force: true }));
    const child = spawn(
      process.execPath,
      ["-r", "ts-node/register", "src/index.ts"],
      {
        cwd: path.resolve(__dirname, "../.."),
        env: {
          ...process.env,
          KIKI_DATA_DIR: root,
          KIKI_IPC_TOKEN: "fixture",
          RIO_CLOUD_SOURCE: "native_client",
          RIO_PROVIDER: "deterministic",
          CORE_WS_URL: core.coreUrl,
          CORE_HTTP_URL: "http://127.0.0.1:1",
          CORE_AUDIO_WS_URL: core.audioUrl,
          AUDIO_WS_PORT: String((pcm.address() as net.AddressInfo).port),
        },
        stdio: "pipe",
      },
    );
    let diagnostics = "";
    child.stdout.on("data", (bytes) => {
      diagnostics += bytes.toString();
    });
    child.stderr.on("data", (bytes) => {
      diagnostics += bytes.toString();
    });
    cleanup.push(async () => {
      if (child.exitCode === null && child.signalCode === null) {
        const exit = once(child, "exit");
        child.kill("SIGTERM");
        await exit;
      }
    });
    await vi.waitFor(
      () => {
        expect(child.exitCode, diagnostics).toBeNull();
        expect(core.controlConnections(), diagnostics).toBe(1);
      },
      { timeout: 10000 },
    );
    const endpoint = path.join(root, "runtime/rio-client/control.sock");
    expect(existsSync(endpoint)).toBe(true);
    const attachment = net.createConnection(endpoint);
    await once(attachment, "connect");
    attachment.destroy();
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(child.exitCode, diagnostics).toBeNull();
    expect(core.audioConnections()).toBe(0);
  },
  15000,
);
