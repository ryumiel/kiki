type ManagedOutput = {
  log: { write(line: string): void };
  status(line: string): void;
};

const output = (globalThis as Record<symbol, unknown>)[
  Symbol.for("kiki.rio.managed-output")
] as ManagedOutput | undefined;

export const managedLog = output?.log;
export const managedStatus = output?.status;
