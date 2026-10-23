import * as net from "node:net";
import type { CloudSource } from "./native-source";

const profile: { default_listen: string; allow_lan_value: string } =
  require("../../../contracts/remote-client-v2.json");

export type ClientEndpoint =
  | { transport: "unix" }
  | { transport: "tcp"; host: string; port: number; allowLan: boolean };

/** Numeric addresses only; no DNS, wildcard binds, or implicit LAN exposure. */
export function validateRemoteAddress(
  host: string,
  port: number,
  allowLan: boolean,
  allowZero = false,
): void {
  const family = net.isIP(host);
  if (!family || host.includes("%"))
    throw new Error("Remote host must be a numeric IP address");
  if (!Number.isInteger(port) || port < (allowZero ? 0 : 1) || port > 65535)
    throw new Error("Remote port must be between 1 and 65535");
  // Normalize IPv6 including IPv4-mapped forms before classifying the bind.
  const normalized =
    family === 6 ? new URL(`http://[${host}]/`).hostname.slice(1, -1) : host;
  if (
    normalized === "::" ||
    normalized === "0.0.0.0" ||
    normalized === "::ffff:0:0"
  )
    throw new Error("Remote wildcard/unspecified bind is forbidden");
  const mapped = /^::ffff:([0-9a-f]+):([0-9a-f]+)$/.exec(normalized);
  const loopback =
    family === 4
      ? host.startsWith("127.")
      : normalized === "::1" ||
        (mapped !== null && parseInt(mapped[1], 16) >>> 8 === 127);
  if (!loopback && !allowLan)
    throw new Error("Nonloopback bind requires RIO_REMOTE_ALLOW_LAN=1");
}

/** Validate before any endpoint, device, credential, or provider effects. */
export function selectClientEndpoint(
  source: CloudSource,
  env: NodeJS.ProcessEnv = process.env,
): ClientEndpoint {
  const transport = env.RIO_CLIENT_TRANSPORT ?? "unix";
  if (transport !== "unix" && transport !== "tcp")
    throw new Error("RIO_CLIENT_TRANSPORT must be unix or tcp");
  if (
    source !== "native_client" &&
    [
      env.RIO_CLIENT_TRANSPORT,
      env.RIO_REMOTE_LISTEN,
      env.RIO_REMOTE_ALLOW_LAN,
    ].some((value) => value !== undefined)
  )
    throw new Error(
      "Client transport settings require RIO_CLOUD_SOURCE=native_client",
    );
  if (transport === "unix") {
    if (
      env.RIO_REMOTE_LISTEN !== undefined ||
      env.RIO_REMOTE_ALLOW_LAN !== undefined
    )
      throw new Error("Remote settings require RIO_CLIENT_TRANSPORT=tcp");
    return { transport };
  }
  const listen = env.RIO_REMOTE_LISTEN ?? profile.default_listen;
  const match = /^(?:\[([^\]]+)\]|([^:]+)):(0|[1-9][0-9]*)$/.exec(listen);
  if (!match)
    throw new Error("RIO_REMOTE_LISTEN must be numeric IP:port (bracket IPv6)");
  const host = match[1] ?? match[2];
  if ((match[1] && net.isIP(host) !== 6) || (match[2] && net.isIP(host) !== 4))
    throw new Error(
      "RIO_REMOTE_LISTEN must use numeric IPv4 or bracketed IPv6",
    );
  if (
    env.RIO_REMOTE_ALLOW_LAN !== undefined &&
    env.RIO_REMOTE_ALLOW_LAN !== profile.allow_lan_value
  )
    throw new Error("RIO_REMOTE_ALLOW_LAN must be 1 when set");
  const allowLan = env.RIO_REMOTE_ALLOW_LAN === profile.allow_lan_value;
  const port = Number(match[3]);
  validateRemoteAddress(host, port, allowLan);
  return { transport, host, port, allowLan };
}

export interface RemoteEndpoint {
  readonly address: net.AddressInfo;
  close(): Promise<void>;
}

/** Test constructors may select port zero; production selection rejects it. */
export async function listenRemoteEndpoint(
  config: Extract<ClientEndpoint, { transport: "tcp" }>,
  onConnection: (socket: net.Socket) => void,
): Promise<RemoteEndpoint> {
  validateRemoteAddress(config.host, config.port, config.allowLan, true);
  const server = net.createServer(onConnection);
  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(
      { host: config.host, port: config.port, ipv6Only: true },
      () => {
        server.off("error", reject);
        resolve();
      },
    );
  });
  const address = server.address() as net.AddressInfo;
  let closed = false;
  return {
    address,
    close: async () => {
      if (closed) return;
      closed = true;
      await new Promise<void>((resolve, reject) =>
        server.close((error) => (error ? reject(error) : resolve())),
      );
    },
  };
}
