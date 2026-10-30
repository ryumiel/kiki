import { EventEmitter } from "node:events";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const fixture = vi.hoisted(() => ({
  spawn: vi.fn(),
  spawnSync: vi.fn(),
  exists: vi.fn(),
  remove: vi.fn(),
}));
vi.mock("node:child_process", async (original) => ({
  ...(await original<typeof import("node:child_process")>()),
  spawn: fixture.spawn,
  spawnSync: fixture.spawnSync,
}));
vi.mock("node:fs", async (original) => ({
  ...(await original<typeof import("node:fs")>()),
  existsSync: fixture.exists,
  mkdtempSync: () => "/private/tmp/kiki-source-fixture",
  rmSync: fixture.remove,
}));
vi.mock("node:timers/promises", () => ({
  setTimeout: (
    ms: number,
    value: unknown,
    options?: { signal?: AbortSignal },
  ) =>
    new Promise((resolve, reject) => {
      const signal = options?.signal;
      if (signal?.aborted) return reject(signal.reason);
      const abort = () => {
        clearTimeout(timer);
        reject(signal?.reason);
      };
      const timer = setTimeout(() => {
        signal?.removeEventListener("abort", abort);
        resolve(value);
      }, ms);
      signal?.addEventListener("abort", abort, { once: true });
    }),
}));
vi.mock("node:net", async (original) => ({
  ...(await original<typeof import("node:net")>()),
  default: {
    createServer: () => ({
      listen: (_port: number, _host: string, ready: () => void) => ready(),
      address: () => ({ port: 32100 }),
      close: (closed: () => void) => closed(),
    }),
  },
}));
vi.mock("ws", async (original) => ({
  ...(await original<typeof import("ws")>()),
  WebSocketServer: class extends EventEmitter {
    clients = new Set();
    constructor() {
      super();
      queueMicrotask(() => this.emit("listening"));
    }
    address() {
      return { port: 32101 };
    }
    close(closed: () => void) {
      closed();
    }
  },
}));

class Child extends EventEmitter {
  pid = 42;
  exitCode: number | null = null;
  signalCode: NodeJS.Signals | null = null;
  stdout = new EventEmitter();
  stderr = new EventEmitter();
  stdin = { write: vi.fn() };
  kill = vi.fn((signal: NodeJS.Signals) => {
    this.signalCode = signal;
    this.emit("exit");
    return true;
  });
}
const endpoint =
  "/private/tmp/kiki-source-fixture/runtime/rio-client/control.sock";
let child: Child;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"] });
  vi.resetModules();
  fixture.exists.mockReset().mockReturnValue(false);
  fixture.remove.mockReset();
  fixture.spawnSync.mockReset().mockImplementation(() => {
    throw new Error("focused diagnostics tests must not invoke Cargo");
  });
  child = new Child();
  fixture.spawn.mockReset().mockReturnValue(child);
});
afterEach(() => {
  expect(fixture.spawnSync).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
  vi.useRealTimers();
  vi.restoreAllMocks();
});
async function failure(work: Promise<unknown>): Promise<Error> {
  const value: unknown = await work.then(
    () => undefined,
    (error: unknown) => error,
  );
  if (!(value instanceof Error))
    throw new Error("expected the operation to fail");
  return value;
}

async function peer() {
  const module = await import("../sim/native-client");
  return { ...module, rio: new module.Peer("fixture-child", [], {}) };
}

it("importing the private seam allocates no peers or signal listeners", async () => {
  const counts = [
    process.listenerCount("SIGINT"),
    process.listenerCount("SIGTERM"),
  ];
  await import("../sim/native-client");
  expect(fixture.spawn).not.toHaveBeenCalled();
  expect([
    process.listenerCount("SIGINT"),
    process.listenerCount("SIGTERM"),
  ]).toEqual(counts);
});

it("captures late stderr and partial stdout at timeout, before cleanup", async () => {
  const { rio, waitForProductionEndpoint } = await peer();
  const result = failure(waitForProductionEndpoint(rio, endpoint));
  await vi.advanceTimersByTimeAsync(100);
  child.stderr.emit("data", "late startup rejection\n");
  child.stdout.emit("data", "unfinished stdout detail");
  await vi.advanceTimersByTimeAsync(6900);
  const error = await result;
  expect(error).toBeInstanceOf(Error);
  expect(error.message).toContain("late startup rejection");
  expect(error.message).toContain("unfinished stdout detail");
  expect(error.message).toContain(endpoint);
  expect(error.message).toContain(
    `endpoint_bytes=${Buffer.byteLength(endpoint)}`,
  );
  expect(error.message).toContain("pid=42 exit=null signal=null");
  expect(error.cause).toBeInstanceOf(Error);
  expect((error.cause as Error).message).toBe(
    "production native endpoint timed out",
  );
  expect(child.kill).not.toHaveBeenCalled();
  child.exitCode = 0;
  child.stderr.emit("data", "cleanup changed diagnostics");
  expect(error.message).not.toContain("cleanup changed diagnostics");
  expect(error.message).toContain("exit=null");
});

it.each([
  "exit",
  "signal",
  "spawn",
])("preserves %s failure and the original seven-second wait", async (kind) => {
  const { rio, waitForProductionEndpoint } = await peer();
  let settled = false;
  const result = failure(waitForProductionEndpoint(rio, endpoint)).then(
    (error) => {
      settled = true;
      return error;
    },
  );
  await vi.advanceTimersByTimeAsync(100);
  if (kind === "exit") {
    child.exitCode = 23;
    child.emit("exit");
  } else if (kind === "signal") {
    child.signalCode = "SIGTERM";
    child.emit("exit");
  } else child.emit("error", new Error("spawn ENOENT fixture-child"));
  await vi.advanceTimersByTimeAsync(6890);
  expect(settled).toBe(false);
  await vi.advanceTimersByTimeAsync(10);
  const error = await result;
  expect(error.message).toContain(
    kind === "exit"
      ? "exit=23"
      : kind === "signal"
        ? "signal=SIGTERM"
        : "spawn ENOENT fixture-child",
  );
  expect((error.cause as Error).message).toBe(
    "production native endpoint timed out",
  );
});

it("returns only for the original predicate before the deadline", async () => {
  const { rio, waitForProductionEndpoint } = await peer();
  const result = waitForProductionEndpoint(rio, endpoint);
  await vi.advanceTimersByTimeAsync(100);
  fixture.exists.mockReturnValue(true);
  await vi.advanceTimersByTimeAsync(10);
  await expect(result).resolves.toBeUndefined();
  expect(fixture.exists).toHaveBeenCalledWith(endpoint);
  expect(child.kill).not.toHaveBeenCalled();
});

it("late readiness cannot turn a timeout into a pass", async () => {
  const { rio, waitForProductionEndpoint } = await peer();
  const result = failure(waitForProductionEndpoint(rio, endpoint));
  await vi.advanceTimersByTimeAsync(7000);
  fixture.exists.mockReturnValue(true);
  expect(await result).toBeInstanceOf(Error);
});

it("bounds the combined tail and omits credential-bearing diagnostics", async () => {
  const { rio, waitForProductionEndpoint } = await peer();
  const result = failure(waitForProductionEndpoint(rio, endpoint));
  child.stderr.emit("data", "x".repeat(8000));
  child.stdout.emit("data", "p".repeat(5000));
  await vi.advanceTimersByTimeAsync(7000);
  const error = await result;
  expect(error.message.length).toBeLessThan(4400);
  expect(error.message).toContain("p".repeat(100));

  const second = failure(waitForProductionEndpoint(rio, endpoint));
  child.stderr.emit("data", "Authorization: Bear");
  child.stderr.emit("data", "er private-access-token\n");
  child.stderr.emit("data", "x".repeat(8000)); // Credential marker leaves the tail.
  child.stdout.emit("data", "partial api_key=second-secret");
  await vi.advanceTimersByTimeAsync(7000);
  const hidden = await second;
  expect(hidden.message).not.toContain("private-access-token");
  expect(hidden.message).not.toContain("second-secret");
  expect(hidden.message).toContain(
    "credential-bearing child diagnostics omitted",
  );
});

it("retains the original cause alongside a distinct cleanup failure", async () => {
  const { productionSourceRace } = await import("../sim/native-client");
  const cleanup = new Error("fixture cleanup failed");
  child.kill.mockImplementation(() => {
    throw cleanup;
  });
  const result = failure(
    productionSourceRace(
      "never-launched-worker",
      "ws://127.0.0.1:32102",
      "http://127.0.0.1:32103",
    ),
  );
  await vi.advanceTimersByTimeAsync(100);
  child.stderr.emit("data", "pre-cleanup startup detail");
  await vi.advanceTimersByTimeAsync(6900);
  const error = await result;
  expect(error).toBeInstanceOf(AggregateError);
  if (!(error instanceof AggregateError)) throw error;
  expect(error.message).toBe("source race and cleanup failed");
  expect(error.errors[0].message).toContain("pre-cleanup startup detail");
  expect(error.errors[0].cause.message).toBe(
    "production native endpoint timed out",
  );
  expect(error.errors).toContain(cleanup);
  expect(fixture.spawn).toHaveBeenCalledTimes(1);
  expect(fixture.remove).not.toHaveBeenCalled(); // Existing live-child guard stays intact.
});

it.each([
  ["stdout", '{"access_token":"private-json-token"}\n'],
  ["partial", "api_key=private-key"],
  ["stderr", "kiki-native-offline-fixture-token"],
  ["spawn", "Bearer private-spawn-token"],
])("omits credential-bearing %s details", async (channel, message) => {
  const { rio, waitForProductionEndpoint } = await peer();
  const result = failure(waitForProductionEndpoint(rio, endpoint));
  if (channel === "spawn") child.emit("error", new Error(message));
  else
    (channel === "stderr" ? child.stderr : child.stdout).emit("data", message);
  await vi.advanceTimersByTimeAsync(7000);
  const error = await result;
  expect(error.message).not.toContain(message);
  expect(error.message).not.toMatch(
    /private-json-token|private-key|private-spawn-token|kiki-native-offline-fixture-token/,
  );
  expect(error.message).toContain(
    "credential-bearing child diagnostics omitted",
  );
});

it("preserves the exact original failure object as cause", async () => {
  const { rio, waitForProductionEndpoint } = await peer();
  const original = new Error("fixture filesystem failure");
  fixture.exists.mockImplementation(() => {
    throw original;
  });
  const error = await failure(waitForProductionEndpoint(rio, endpoint));
  expect(error.cause).toBe(original);
  expect(child.kill).not.toHaveBeenCalled();
});

it("keeps TCP readiness tied to the existing listener diagnostic", async () => {
  const argv = process.argv;
  process.argv = [...argv, "--tcp"];
  try {
    const { rio, waitForProductionEndpoint } = await peer();
    let settled = false;
    const result = waitForProductionEndpoint(rio, endpoint).then(() => {
      settled = true;
    });
    fixture.exists.mockReturnValue(true);
    await vi.advanceTimersByTimeAsync(100);
    expect(settled).toBe(false);
    expect(fixture.exists).not.toHaveBeenCalled();
    child.stderr.emit("data", "Native client listener ready\n");
    await vi.advanceTimersByTimeAsync(10);
    await result;
    expect(child.kill).not.toHaveBeenCalled();
  } finally {
    process.argv = argv;
  }
});
