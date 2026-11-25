import { spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import * as net from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { expect, it } from "vitest";
import { ConversationSession } from "../conversation/session";
import { NativeGateway } from "./native-gateway";
import {
  listenRemoteEndpoint,
  selectClientEndpoint,
  validateRemoteAddress,
} from "./remote-endpoint";

it("keeps Unix as the default and selects explicit loopback TCP", () => {
  expect(selectClientEndpoint("kiki_frontend", {})).toEqual({
    transport: "unix",
  });
  expect(selectClientEndpoint("kiki_integration", {})).toEqual({
    transport: "unix",
  });
  expect(
    selectClientEndpoint("kiki_frontend", { RIO_CLIENT_TRANSPORT: "tcp" }),
  ).toEqual({
    transport: "tcp",
    host: "127.0.0.1",
    port: 7202,
    allowLan: false,
  });
});
it.each([
  "127.0.0.2:42",
  "[::1]:7202",
  "[0:0:0:0:0:0:0:1]:7202",
  "[::ffff:127.0.0.1]:7202",
])("accepts numeric loopback %s", (listen) => {
  expect(
    selectClientEndpoint("kiki_frontend", {
      RIO_CLIENT_TRANSPORT: "tcp",
      RIO_REMOTE_LISTEN: listen,
    }).transport,
  ).toBe("tcp");
});
it.each([
  "192.168.1.2:7202",
  "[fd00::1]:7202",
])("requires explicit LAN opt-in for %s", (listen) => {
  const env = { RIO_CLIENT_TRANSPORT: "tcp", RIO_REMOTE_LISTEN: listen };
  expect(() => selectClientEndpoint("kiki_frontend", env)).toThrow(/ALLOW_LAN/);
  expect(
    selectClientEndpoint("kiki_frontend", { ...env, RIO_REMOTE_ALLOW_LAN: "1" })
      .transport,
  ).toBe("tcp");
});
it.each([
  "",
  "localhost:7202",
  "127.0.0.1",
  "::1:7202",
  "[127.0.0.1]:7202",
  "127.0.0.1:0",
  "127.0.0.1:65536",
  "127.0.0.1:1.5",
  "127.0.0.1:+1",
  "127.0.0.1:01",
  " 127.0.0.1:7202",
  "[fe80::1%en0]:7202",
])("rejects malformed endpoint %s", (listen) => {
  expect(() =>
    selectClientEndpoint("kiki_frontend", {
      RIO_CLIENT_TRANSPORT: "tcp",
      RIO_REMOTE_LISTEN: listen,
    }),
  ).toThrow();
});
it.each([
  "0.0.0.0:7202",
  "[::]:7202",
  "[0:0:0:0:0:0:0:0]:7202",
  "[::ffff:0.0.0.0]:7202",
])("forbids wildcard %s even with opt-in", (listen) => {
  expect(() =>
    selectClientEndpoint("kiki_frontend", {
      RIO_CLIENT_TRANSPORT: "tcp",
      RIO_REMOTE_LISTEN: listen,
      RIO_REMOTE_ALLOW_LAN: "1",
    }),
  ).toThrow(/wildcard/);
});
it.each([
  { RIO_CLIENT_TRANSPORT: "" },
  { RIO_CLIENT_TRANSPORT: "udp" },
  { RIO_REMOTE_LISTEN: "127.0.0.1:7202" },
  { RIO_REMOTE_ALLOW_LAN: "1" },
  { RIO_CLIENT_TRANSPORT: "tcp", RIO_REMOTE_ALLOW_LAN: "" },
  { RIO_CLIENT_TRANSPORT: "tcp", RIO_REMOTE_ALLOW_LAN: "0" },
])("rejects conflicting or invalid settings %j", (env) => {
  expect(() => selectClientEndpoint("kiki_frontend", env)).toThrow();
});
it.each([
  { RIO_CLIENT_TRANSPORT: "unix" },
  { RIO_CLIENT_TRANSPORT: "tcp" },
  { RIO_REMOTE_LISTEN: "127.0.0.1:7202" },
])("rejects Frontend transport settings on Integration voice %j", (env) => {
  expect(() => selectClientEndpoint("kiki_integration", env)).toThrow(
    /kiki_frontend/,
  );
});
it("allows ephemeral test ports only in listener validation", () => {
  expect(() => validateRemoteAddress("127.0.0.1", 0, false)).toThrow();
  expect(() =>
    validateRemoteAddress("127.0.0.1", 0, false, true),
  ).not.toThrow();
});

it("rejects production config before creating provider or endpoint directories", () => {
  const root = mkdtempSync(join(tmpdir(), "remote-invalid-"));
  const data = join(root, "unallocated");
  try {
    const child = spawnSync(
      process.execPath,
      ["-r", "ts-node/register", "src/index.ts"],
      {
        cwd: resolve(__dirname, "../.."),
        env: {
          ...process.env,
          RIO_CLOUD_SOURCE: "kiki_frontend",
          RIO_PROVIDER: "deterministic",
          RIO_CONVERSATION_MODE: "general",
          RIO_CLIENT_TRANSPORT: "tcp",
          RIO_REMOTE_LISTEN: "0.0.0.0:7202",
          RIO_REMOTE_ALLOW_LAN: "1",
          KIKI_DATA_DIR: data,
        },
        encoding: "utf8",
        timeout: 15000,
      },
    );
    expect(child.status, child.stderr).toBe(1);
    expect(child.stderr).toMatch(/wildcard/);
    expect(existsSync(data)).toBe(false);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
}, 20000);

it("TCP preserves an existing Unix endpoint and refuses concurrent or occupied binds", async () => {
  const root = mkdtempSync(join(tmpdir(), "remote-preserve-"));
  const unix = join(root, "runtime/rio-client/control.sock");
  mkdirSync(join(root, "runtime/rio-client"), { recursive: true });
  writeFileSync(unix, "owned by another process");
  const session = new ConversationSession(
    {
      sendToolRequest: async () => {
        throw new Error("unused");
      },
    },
    {},
    10000,
    "general",
  );
  const gateway = new NativeGateway(
    root,
    session,
    null,
    () => false,
    "general",
    { transport: "tcp", host: "127.0.0.1", port: 0, allowLan: false },
  );
  let competitor: NativeGateway | undefined;
  try {
    const starting = gateway.listen();
    await expect(gateway.listen()).rejects.toThrow(/already started/);
    await starting;
    const address = gateway.address;
    if (!address) throw new Error("TCP address missing");
    competitor = new NativeGateway(
      root,
      session,
      null,
      () => false,
      "general",
      {
        transport: "tcp",
        host: "127.0.0.1",
        port: address.port,
        allowLan: false,
      },
    );
    await expect(competitor.listen()).rejects.toMatchObject({
      code: "EADDRINUSE",
    });
    expect(readFileSync(unix, "utf8")).toBe("owned by another process");
  } finally {
    await competitor?.close();
    await gateway.close();
    await session.close();
    expect(readFileSync(unix, "utf8")).toBe("owned by another process");
    rmSync(root, { recursive: true, force: true });
  }
});

it("binds and connects through an accepted IPv4-mapped IPv6 loopback address", async () => {
  const config = selectClientEndpoint("kiki_frontend", {
    RIO_CLIENT_TRANSPORT: "tcp",
    RIO_REMOTE_LISTEN: "[::ffff:127.0.0.1]:7202",
  });
  if (config.transport !== "tcp") throw new Error("TCP selection missing");
  const listening = listenRemoteEndpoint({ ...config, port: 0 }, (socket) =>
    socket.end("mapped-loopback"),
  );
  await expect(listening).resolves.toHaveProperty("address");
  const endpoint = await listening;
  const socket = net.connect({
    host: config.host,
    port: endpoint.address.port,
  });
  try {
    const [bytes] = await once(socket, "data");
    expect(bytes.toString()).toBe("mapped-loopback");
  } finally {
    socket.destroy();
    await endpoint.close();
  }
});
