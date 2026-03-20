import { createLogger } from "../logging";

const log = createLogger("rio:transport-bind");

/** Matches fully-expanded IPv6 loopback, e.g. "0000:0000:0000:0000:0000:0000:0000:0001". */
const IPV6_LOOPBACK_EXPANDED = /^(?:0{1,4}:){7}0{0,3}1$/;

function isLoopback(host: string): boolean {
  return (
    host === "localhost" ||
    host.startsWith("127.") ||
    host === "::1" ||
    IPV6_LOOPBACK_EXPANDED.test(host)
  );
}

/**
 * Resolve the bind host for WebSocket servers.
 *
 * `CORE_BIND_ADDR` governs both the Rust Core (HTTP API, WS server) and
 * the Node rio servers (Agent WS, Audio WS) despite the "CORE" prefix.
 * This keeps all network listeners configurable from a single env var.
 * Note: the Rust Core parses this value as a SocketAddr (IP literals only),
 * so "localhost" is normalized to "127.0.0.1" here for cross-side consistency.
 */
export function resolveBindHost(): string {
  const raw = process.env.CORE_BIND_ADDR?.trim() || "127.0.0.1";
  const host = raw === "localhost" ? "127.0.0.1" : raw;

  if (!isLoopback(host)) {
    log.warn(
      { host },
      `Binding to non-loopback address ${host}. The server will be accessible from the network.`,
    );
  }

  return host;
}
