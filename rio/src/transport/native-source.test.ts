import { spawn } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import { WebSocketServer } from "ws";
import { CONTRACT_VERSION } from "../contracts/index";
import { configuredProvider } from "../conversation/config";
import { RioCoordinator } from "../coordinator/coordinator";
import { selectServiceComposition } from "./native-source";

const rioRoot = path.resolve(__dirname, "../..");
const usePrebuiltEntrypoint =
  process.env.KIKI_RIO_USE_PREBUILT_ENTRYPOINT === "1";
const entrypoint = usePrebuiltEntrypoint ? "dist/index.js" : "src/index.ts";
if (usePrebuiltEntrypoint && !existsSync(path.join(rioRoot, entrypoint))) {
  throw new Error(
    "Missing prebuilt Rio entrypoint. Run npm run build in rio before testing.",
  );
}

function entrypointArgs(preload?: string) {
  return [
    ...(usePrebuiltEntrypoint ? [] : ["-r", "ts-node/register"]),
    ...(preload ? ["-r", preload] : []),
    entrypoint,
  ];
}

const cleanup: Array<() => unknown> = [];
afterEach(async () => {
  for (const close of cleanup.splice(0).reverse()) await close();
  vi.unstubAllEnvs();
});

it.each([
  [undefined, "kiki_integration"],
  ["kiki_integration", "kiki_integration"],
  ["legacy", "kiki_integration"],
  ["kiki_frontend", "kiki_frontend"],
  ["native_client", "kiki_frontend"],
])("normalizes the %s selector to %s", (selector, voiceRoute) => {
  vi.stubEnv("RIO_CLOUD_SOURCE", selector);
  expect(selectServiceComposition(undefined, "openai", "dcs")).toEqual({
    mode: "dcs",
    voiceRoute,
    provider: "openai",
  });
});

it("uses canonical route names when rejecting an incompatible alias", () => {
  expect(() =>
    selectServiceComposition("native_client", "grok", "dcs"),
  ).toThrow(/RIO_CLOUD_SOURCE=kiki_frontend RIO_PROVIDER=grok/);
});

it.each([
  ["kiki_frontend", "grok"],
  ["other", "grok"],
  ["", "grok"],
  ["kiki_integration", "other"],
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

it("selects OpenAI through the chosen ingress and retains the DCS Grok default", () => {
  vi.stubEnv("RIO_CLOUD_SOURCE", undefined);
  vi.stubEnv("RIO_PROVIDER", undefined);
  vi.stubEnv("RIO_CONVERSATION_MODE", undefined);
  expect(selectServiceComposition()).toEqual({
    mode: "dcs",
    voiceRoute: "kiki_integration",
    provider: "grok",
  });
  const integration = configuredProvider(
    selectServiceComposition("kiki_integration", "openai", "dcs"),
  );
  const native = configuredProvider(
    selectServiceComposition("kiki_frontend", "openai", "dcs"),
  );
  expect(integration?.id).toBe("openai");
  expect(integration?.pcm).toBeDefined();
  expect(integration?.integrationRetirement).toBeDefined();
  expect(integration?.native).toBeUndefined();
  expect(native?.native).toBeDefined();
  expect(native?.pcm).toBeUndefined();
});

it.each([
  ["kiki_integration", false],
  ["legacy", false],
  ["kiki_frontend", true],
  ["native_client", true],
])("selects the %s deterministic variant", (selector, usesNativeMedia) => {
  vi.stubEnv("RIO_CLOUD_SOURCE", selector);
  vi.stubEnv("RIO_PROVIDER", "deterministic");
  const provider = configuredProvider();
  expect(provider?.id).toBe("deterministic");
  expect(provider?.capabilities.media).toBe(
    usesNativeMedia ? "native" : "none",
  );
  expect(!!provider?.native).toBe(usesNativeMedia);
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
  ["kiki_integration", "openai", "general"],
  ["kiki_frontend", "grok", "dcs"],
  ["other", "grok", "dcs"],
  ["kiki_integration", "other", "dcs"],
  ["kiki_frontend", "openai", "TRAINING"],
  ["kiki_frontend", "openai", ""],
  ["kiki_integration", "deterministic", "general"],
])(
  "production rejects source=%s provider=%s mode=%s before endpoint or credential setup",
  async (source, provider, mode) => {
    const root = mkdtempSync(path.join(tmpdir(), "kiki-reject-"));
    cleanup.push(() => rmSync(root, { recursive: true, force: true }));
    const app = path.join(root, "unallocated");
    const child = spawn(process.execPath, entrypointArgs(), {
      cwd: rioRoot,
      env: {
        ...process.env,
        KIKI_DATA_DIR: app,
        RIO_CLOUD_SOURCE: source,
        RIO_PROVIDER: provider,
        RIO_CONVERSATION_MODE: mode,
        RIO_CODEX_AUTH_PATH: "/definitely/missing/private.json",
      },
      stdio: "pipe",
    });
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
  "Kiki Frontend voice starts with an occupied inherited PCM port and never connects Core audio",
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
    const child = spawn(process.execPath, entrypointArgs(), {
      cwd: rioRoot,
      env: {
        ...process.env,
        KIKI_DATA_DIR: root,
        KIKI_IPC_TOKEN: "fixture",
        RIO_CLOUD_SOURCE: "kiki_frontend",
        RIO_PROVIDER: "deterministic",
        CORE_WS_URL: core.coreUrl,
        CORE_HTTP_URL: "http://127.0.0.1:1",
        CORE_AUDIO_WS_URL: core.audioUrl,
        AUDIO_WS_PORT: String((pcm.address() as net.AddressInfo).port),
      },
      stdio: "pipe",
    });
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

it("defaults mode to DCS and requires explicit supported General composition", () => {
  expect(
    selectServiceComposition("kiki_integration", "grok", undefined).mode,
  ).toBe("dcs");
  for (const provider of ["openai", "deterministic"])
    expect(
      selectServiceComposition("kiki_frontend", provider, "general"),
    ).toEqual({ voiceRoute: "kiki_frontend", provider, mode: "general" });
  for (const mode of ["", "TRAINING", "GENERAL"])
    expect(() =>
      selectServiceComposition("kiki_frontend", "openai", mode),
    ).toThrow(/RIO_CONVERSATION_MODE/);
  expect(() =>
    selectServiceComposition("kiki_integration", "deterministic", "general"),
  ).toThrow(/RIO_CONVERSATION_MODE/);
  expect(() =>
    selectServiceComposition(undefined, undefined, "general"),
  ).toThrow(/RIO_CONVERSATION_MODE/);
});

for (const [transport, selector] of [
  ["unix", "kiki_frontend"],
  ["tcp", "kiki_frontend"],
  ["tcp", "native_client"],
] as const) {
  it.skipIf(transport === "unix" && process.platform !== "darwin")(
    `production ${transport} General using ${selector} becomes ready with Core absent and forbids Core allocation/auth/connection`,
    async () => {
      const reservation = net.createServer();
      await new Promise<void>((resolve) =>
        reservation.listen(0, "127.0.0.1", resolve),
      );
      const port = (reservation.address() as net.AddressInfo).port;
      await new Promise<void>((resolve) => reservation.close(() => resolve()));
      const root = mkdtempSync(
        transport === "unix"
          ? "/private/tmp/kiki-general-"
          : path.join(tmpdir(), "kiki-general-"),
      );
      cleanup.push(() => rmSync(root, { recursive: true, force: true }));
      const audit = path.join(root, "attempts.log");
      writeFileSync(audit, "");
      const guard = path.join(root, "guard.cjs");
      // Instrument real module constructors/token access and TCP connection attempts.
      // No Core fixture exists: attempting to allocate one fails the child immediately.
      writeFileSync(
        guard,
        `
const Module = require("node:module");
const fs = require("node:fs");
const original = Module._load;
const deny = (name) => { fs.appendFileSync(${JSON.stringify(audit)}, name + "\\n"); throw new Error("FORBIDDEN_CORE_RESOURCE " + name); };
Module._load = function(id, parent, ...rest) {
  const value = original.call(this, id, parent, ...rest);
  if (id === "./coordinator/coordinator") return { ...value, RioCoordinator: new Proxy(value.RioCoordinator, { construct() { return deny("coordinator"); } }) };
  if (id === "./core/state-client") return { ...value, CoreStateClient: new Proxy(value.CoreStateClient, { construct() { return deny("state"); } }) };
  if (id === "./transport/token") return { ...value, loadIpcToken() { return deny("token"); } };
  return value;
};
const net = require("node:net");
const connect = net.Socket.prototype.connect;
net.Socket.prototype.connect = function(...args) {
  const options = args[0];
  if (!(typeof options === "string" || options?.path || (Array.isArray(options) && options[0]?.path))) deny("tcp");
  return connect.apply(this, args);
};
// Windows child.kill("SIGTERM") bypasses JavaScript handlers. This test-only
// channel invokes the production handler and then stops keeping Node alive.
if (process.platform === "win32") {
  process.once("message", (message) => {
    if (message !== "test:shutdown") throw new Error("Unexpected test message");
    if (!process.emit("SIGTERM")) throw new Error("Missing shutdown handler");
    process.disconnect();
  });
}
`,
      );
      const child = spawn(process.execPath, entrypointArgs(guard), {
        cwd: rioRoot,
        env: {
          ...process.env,
          KIKI_DATA_DIR: root,
          KIKI_IPC_TOKEN: "must-not-read",
          RIO_CONVERSATION_MODE: "general",
          RIO_CLOUD_SOURCE: selector,
          LOG_LEVEL: "info",
          RIO_PROVIDER: "deterministic",
          RIO_CLIENT_TRANSPORT: transport,
          ...(transport === "tcp"
            ? { RIO_REMOTE_LISTEN: `127.0.0.1:${port}` }
            : {}),
          CORE_WS_URL: "ws://127.0.0.1:1",
          CORE_HTTP_URL: "http://127.0.0.1:1",
          CORE_AUDIO_WS_URL: "ws://127.0.0.1:1",
          AUDIO_WS_PORT: "invalid-unused",
        },
        stdio: [
          "pipe",
          "pipe",
          "pipe",
          process.platform === "win32" ? "ipc" : "ignore",
        ],
      });
      let diagnostics = "";
      if (!child.stdout || !child.stderr)
        throw new Error("Expected piped child output");
      child.stdout.on("data", (bytes) => {
        diagnostics += bytes.toString();
      });
      child.stderr.on("data", (bytes) => {
        diagnostics += bytes.toString();
      });
      cleanup.push(async () => {
        if (child.exitCode === null && child.signalCode === null) {
          const exit = once(child, "exit");
          // The success path below checks graceful shutdown. Reap a stuck Host on failure.
          child.kill("SIGKILL");
          await exit;
        }
      });
      const endpoint = path.join(root, "runtime/rio-client/control.sock");
      await vi.waitFor(
        () => {
          expect(child.exitCode, diagnostics).toBeNull();
          if (transport === "unix")
            expect(existsSync(endpoint), diagnostics).toBe(true);
          else expect(diagnostics).toContain("Native client listener ready");
        },
        { timeout: 10000 },
      );
      expect(diagnostics).toContain('"voiceRoute":"kiki_frontend"');
      const attachment =
        transport === "tcp"
          ? net.createConnection({ host: "127.0.0.1", port })
          : net.createConnection(endpoint);
      cleanup.push(() => attachment.destroy());
      const socketErrors: Error[] = [];
      attachment.on("error", (error) => socketErrors.push(error));
      const messages: any[] = [];
      let partial = "";
      attachment.on("data", (bytes) => {
        partial += bytes.toString();
        while (partial.includes("\n")) {
          const end = partial.indexOf("\n");
          messages.push(JSON.parse(partial.slice(0, end)));
          partial = partial.slice(end + 1);
        }
      });
      await once(attachment, "connect");
      const send = (value: object) =>
        attachment.write(`${JSON.stringify(value)}\n`);
      send({ type: "hello", version: 2, request_id: 1 });
      send({ type: "media_ready", request_id: 2, ready: true });
      await vi.waitFor(() =>
        expect(messages.find((m) => m.request_id === 2)).toMatchObject({
          result: "ok",
          operation_id: null,
        }),
      );
      send({ type: "start", request_id: 3 });
      await vi.waitFor(() =>
        expect(messages.find((m) => m.request_id === 3)).toMatchObject({
          result: "ok",
        }),
      );
      expect(messages[0]).toMatchObject({ mode: "general", version: 2 });
      expect(
        messages
          .filter((m) => m.type === "status")
          .every((m) => m.mode === "general" && m.core === "not_applicable"),
      ).toBe(true);
      const operation = messages.find((m) => m.request_id === 3).operation_id;
      expect(
        messages.some((m) => m.type === "status" && m.provider === "ready"),
      ).toBe(true);
      send({ type: "end", request_id: 4, operation_id: operation });
      await vi.waitFor(() =>
        expect(messages.find((m) => m.request_id === 4)).toMatchObject({
          result: "ok",
        }),
      );
      send({ type: "start", request_id: 5 });
      await vi.waitFor(() =>
        expect(messages.find((m) => m.request_id === 5)).toMatchObject({
          result: "ok",
        }),
      );
      expect(messages.find((m) => m.request_id === 5).operation_id).not.toBe(
        operation,
      );
      send({
        type: "end",
        request_id: 6,
        operation_id: messages.find((m) => m.request_id === 5).operation_id,
      });
      await vi.waitFor(() =>
        expect(messages.find((m) => m.request_id === 6)).toMatchObject({
          result: "ok",
        }),
      );
      const exit = once(child, "exit");
      const attachmentClosed = once(attachment, "close");
      if (process.platform === "win32") child.send("test:shutdown");
      else child.kill("SIGTERM");
      await Promise.all([exit, attachmentClosed]);
      expect(child.exitCode, diagnostics).toBe(0);
      expect(child.signalCode, diagnostics).toBeNull();
      expect(socketErrors, diagnostics).toEqual([]);
      if (transport === "tcp") expect(existsSync(endpoint)).toBe(false);
      expect(readFileSync(audit, "utf8")).toBe("");
      expect(diagnostics).not.toMatch(
        /IPC token loaded|Core startup failed|Connected to core|Audio WS server listening/,
      );
    },
    15000,
  );
}

it("requires explicit native Training with authenticated interpretation selection", () => {
  for (const provider of ["openai", "deterministic"])
    expect(
      selectServiceComposition("kiki_frontend", provider, "training"),
    ).toEqual({ voiceRoute: "kiki_frontend", provider, mode: "training" });
  expect(() =>
    selectServiceComposition("kiki_integration", "openai", "training"),
  ).toThrow();
  expect(() =>
    selectServiceComposition(undefined, undefined, "training"),
  ).toThrow();
});
