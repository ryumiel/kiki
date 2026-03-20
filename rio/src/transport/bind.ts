import { createLogger } from "../logging";

const log = createLogger("rio:transport-bind");

function isLoopback(host: string): boolean {
  return host.startsWith("127.") || host.toLowerCase() === "localhost";
}

/**
 * Resolve the bind host for WebSocket servers.
 *
 * `CORE_BIND_ADDR` governs both the Rust Core (HTTP API, WS server) and
 * the Node rio servers (Agent WS, Audio WS) despite the "CORE" prefix.
 * This keeps all network listeners configurable from a single env var.
 *
 * Only IPv4 addresses are supported. The Rust Core parses this value via
 * `SocketAddr::parse`, which produces ambiguous results for bare IPv6
 * literals (e.g. `::1:7200`). If IPv6 support is needed in the future,
 * both sides must be updated together.
 *
 * "localhost" (any casing) is normalized to "127.0.0.1" for cross-side
 * consistency, since the Rust Core accepts only IP literals.
 */
export function resolveBindHost(): string {
  const raw = process.env.CORE_BIND_ADDR?.trim() || "127.0.0.1";

  if (raw.includes(":")) {
    log.warn(
      { value: raw },
      `CORE_BIND_ADDR contains ":" which looks like IPv6. Only IPv4 addresses are supported. Falling back to 127.0.0.1.`,
    );
    return "127.0.0.1";
  }

  const host = raw.toLowerCase() === "localhost" ? "127.0.0.1" : raw;

  if (!isLoopback(host)) {
    log.warn(
      { host },
      `Binding to non-loopback address ${host}. The server will be accessible from the network.`,
    );
  }

  return host;
}
