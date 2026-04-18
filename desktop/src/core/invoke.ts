import { invoke } from "@tauri-apps/api/core";
import type { DesktopErrorCode } from "../contracts/DesktopErrorCode";
import type { DesktopErrorKind } from "../contracts/DesktopErrorKind";

export interface CommandErrorPayload {
  kind?: string;
  code?: string;
  message?: string;
}

export class CommandError extends Error {
  kind?: DesktopErrorKind;
  code?: DesktopErrorCode;
  raw: unknown;

  constructor(
    message: string,
    options?: {
      kind?: DesktopErrorKind;
      code?: DesktopErrorCode;
      raw?: unknown;
    },
  ) {
    super(message);
    this.name = "CommandError";
    this.kind = options?.kind;
    this.code = options?.code;
    this.raw = options?.raw;
  }

  override toString(): string {
    return this.message;
  }
}

function isCommandErrorPayload(error: unknown): error is CommandErrorPayload {
  return typeof error === "object" && error !== null;
}

function safeSerializeError(error: object): string {
  try {
    return JSON.stringify(error);
  } catch {
    return String(error);
  }
}

export function normalizeCommandError(error: unknown): CommandError {
  if (error instanceof CommandError) {
    return error;
  }

  if (typeof error === "string") {
    return new CommandError(error, { raw: error });
  }

  if (error instanceof Error) {
    return new CommandError(error.message, { raw: error });
  }

  if (isCommandErrorPayload(error)) {
    const message =
      typeof error.message === "string" && error.message.length > 0
        ? error.message
        : safeSerializeError(error);

    return new CommandError(message, {
      kind:
        typeof error.kind === "string"
          ? (error.kind as DesktopErrorKind)
          : undefined,
      code:
        typeof error.code === "string"
          ? (error.code as DesktopErrorCode)
          : undefined,
      raw: error,
    });
  }

  return new CommandError(String(error), { raw: error });
}

export async function invokeCommand<T>(
  command: string,
  args?: Record<string, unknown>,
): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    throw normalizeCommandError(error);
  }
}
