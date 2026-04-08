// Fatal HTTP statuses returned by the WebSocket upgrade handshake.
// 400 is fatal because xAI's Realtime API returns 400 (not 401) for invalid
// bearer tokens — verified empirically via smoke test against wss://api.x.ai/v1/realtime.
// This is the exact failure mode issue #85 is meant to fix. Callers migrating to
// this classifier (RioCoordinator, CoreStateClient follow-ups) should evaluate
// whether 400 carries the same "permanent auth failure" semantics for their backend.
// 404 is transient (deploy-time edge node glitches should not permanently kill voice during an hours-long DCS session).
// 408, 425, 429, 5xx are transient.
const FATAL_HANDSHAKE_STATUSES = new Set<number>([400, 401, 403, 410]);

// Fatal WebSocket close codes (RFC 6455 + IANA).
// 1008 "policy violation" is TRANSIENT because xAI may use it for rate limiting, malformed audio, session expiration, etc.
// 4001-4003 are NOT in this list — application-defined codes with no documented xAI meaning.
const FATAL_CLOSE_CODES = new Set<number>([1002, 1003, 1007, 1009, 1010]);

// Matches the `ws` library's default abort message when no unexpected-response listener is attached.
const UNEXPECTED_RESPONSE_PATTERN = /Unexpected server response: (\d{3})/;

const HANDSHAKE_STATUS_TEXT: Record<number, string> = {
  400: "Bad Request",
  401: "Unauthorized",
  403: "Forbidden",
  410: "Gone",
};

function isFatalHandshakeStatus(code: number): boolean {
  return FATAL_HANDSHAKE_STATUSES.has(code);
}

function isFatalCloseCode(code: number): boolean {
  return FATAL_CLOSE_CODES.has(code);
}

function parseStatusFromErrorMessage(msg: string): number | null {
  const match = UNEXPECTED_RESPONSE_PATTERN.exec(msg);
  if (!match) return null;
  const parsed = Number.parseInt(match[1], 10);
  return Number.isNaN(parsed) ? null : parsed;
}

/**
 * Classifies a WebSocket connection failure as fatal (abandon reconnect loop) or transient (schedule retry).
 *
 * Precedence when multiple fields are supplied: closeCode > status > errorMessage.
 * Callers that have a structured field should prefer it over the stringly-typed errorMessage.
 *
 * @param input.status HTTP status from the `unexpected-response` event (preferred for handshake failures)
 * @param input.closeCode WebSocket close code from the `close` event
 * @param input.errorMessage Error.message from the `error` event — defensive fallback ONLY; the `ws` library
 *                           suppresses `error` when an `unexpected-response` listener is registered, so reaching
 *                           this branch in normal operation signals broken listener wiring.
 */
export function classifyConnectionFailure(input: {
  status?: number;
  closeCode?: number;
  errorMessage?: string;
}): { fatal: boolean; reason: string } {
  if (input.closeCode !== undefined) {
    if (isFatalCloseCode(input.closeCode)) {
      return { fatal: true, reason: `close code ${input.closeCode}` };
    }
    return { fatal: false, reason: `transient close code ${input.closeCode}` };
  }

  if (input.status !== undefined) {
    if (isFatalHandshakeStatus(input.status)) {
      const text = HANDSHAKE_STATUS_TEXT[input.status] ?? "Fatal";
      return { fatal: true, reason: `HTTP ${input.status} ${text}` };
    }
    return { fatal: false, reason: `transient HTTP ${input.status}` };
  }

  if (input.errorMessage !== undefined) {
    const parsed = parseStatusFromErrorMessage(input.errorMessage);
    if (parsed !== null) {
      if (isFatalHandshakeStatus(parsed)) {
        const text = HANDSHAKE_STATUS_TEXT[parsed] ?? "Fatal";
        return { fatal: true, reason: `HTTP ${parsed} ${text}` };
      }
      return { fatal: false, reason: `transient HTTP ${parsed}` };
    }
    return { fatal: false, reason: `transient error: ${input.errorMessage}` };
  }

  return { fatal: false, reason: "transient unknown failure" };
}
