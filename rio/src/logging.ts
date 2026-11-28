import pino from "pino";
import { managedLog } from "./managed-output";

/**
 * Narrow logger interface — consumers see only this, never pino.Logger.
 * Keeps the facade swappable without touching every consumer.
 */
export interface Logger {
  info(obj: object, msg?: string): void;
  info(msg: string): void;
  warn(obj: object, msg?: string): void;
  warn(msg: string): void;
  error(obj: object, msg?: string): void;
  error(msg: string): void;
  debug(obj: object, msg?: string): void;
  debug(msg: string): void;
  fatal(obj: object, msg?: string): void;
  fatal(msg: string): void;
}

const VALID_LEVELS = new Set([
  "fatal",
  "error",
  "warn",
  "info",
  "debug",
  "trace",
  "silent",
]);

function resolveLevel(): string {
  const raw = process.env.LOG_LEVEL?.trim().toLowerCase();
  if (raw && VALID_LEVELS.has(raw)) return raw;
  const debug = process.env.KIKI_DEBUG;
  if (debug && debug !== "0" && debug.toLowerCase() !== "false") return "debug";
  return "info";
}

const rootLogger = pino(
  {
    level: resolveLevel(),
    timestamp: pino.stdTimeFunctions.isoTime,
    formatters: {
      level(label) {
        return { level: label };
      },
    },
  },
  managedLog,
);

export interface LoggerOptions {
  /** File descriptor to write to (default: 1 = stdout, use 2 for stderr). */
  fd?: number;
}

/**
 * Create a module-scoped logger. Every source file should call this once
 * at the top level with a `rio:` prefixed module name.
 *
 * @example
 * const log = createLogger("rio:index");
 * log.info({ port }, "Server started");
 */
export function createLogger(module: string, options?: LoggerOptions): Logger {
  if (!managedLog && options?.fd != null && options.fd !== 1) {
    const dest = pino.destination({ fd: options.fd, sync: true });
    const custom = pino(
      {
        level: resolveLevel(),
        timestamp: pino.stdTimeFunctions.isoTime,
        formatters: {
          level(label) {
            return { level: label };
          },
        },
      },
      dest,
    );
    return custom.child({ module }) as unknown as Logger;
  }
  return rootLogger.child({ module }) as unknown as Logger;
}
