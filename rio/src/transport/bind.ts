import { createLogger } from "../logging";

const log = createLogger("rio:transport-bind");

/**
 * Resolve the bind host for WebSocket servers.
 *
 * `CORE_BIND_ADDR` governs both the Rust Core (HTTP API, WS server) and
 * the Node rio servers (Agent WS, Audio WS) despite the "CORE" prefix.
 * This keeps all network listeners configurable from a single env var.
 */
export function resolveBindHost(): string {
  const host = process.env.CORE_BIND_ADDR?.trim() || "127.0.0.1";

  if (!host.startsWith("127.") && host !== "::1" && host !== "localhost") {
    log.warn(
      { host },
      `Binding to non-loopback address ${host}. The server will be accessible from the network.`,
    );
  }

  return host;
}
