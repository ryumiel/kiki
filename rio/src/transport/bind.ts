import { isIPv4 } from "node:net";
import { createLogger } from "../logging";

const log = createLogger("rio:transport-bind");

/**
 * Resolve the bind host for WebSocket servers.
 *
 * `CORE_BIND_ADDR` governs both the Rust Core (HTTP API, WS server) and
 * the Node rio servers (Agent WS, Audio WS) despite the "CORE" prefix.
 * This keeps all network listeners configurable from a single env var.
 *
 * Only bare IPv4 addresses are supported (e.g. `127.0.0.1`, `0.0.0.0`).
 * The Rust Core parses this value via `SocketAddr::parse`, which rejects
 * hostnames and produces ambiguous results for bare IPv6 literals. If
 * IPv6 support is needed in the future, both sides must be updated together.
 *
 * "localhost" (any casing) is normalized to "127.0.0.1" for cross-side
 * consistency, since the Rust Core accepts only IP literals.
 */
export function resolveBindHost(): string {
  const raw = process.env.CORE_BIND_ADDR?.trim() || "127.0.0.1";

  if (raw.toLowerCase() === "localhost") {
    return "127.0.0.1";
  }

  if (!isIPv4(raw)) {
    log.warn(
      { value: raw },
      `CORE_BIND_ADDR "${raw}" is not a valid IPv4 address. Only bare IPv4 addresses are supported (not IPv6 or host:port). Falling back to 127.0.0.1.`,
    );
    return "127.0.0.1";
  }

  if (!raw.startsWith("127.")) {
    log.warn(
      { host: raw },
      `Binding to non-loopback address ${raw}. The server will be accessible from the network.`,
    );
  }

  return raw;
}
