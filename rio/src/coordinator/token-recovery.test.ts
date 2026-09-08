import { EventEmitter } from "node:events";
import { afterEach, expect, it, vi } from "vitest";

const fixture = vi.hoisted(() => ({
  token: "old-file-token",
  sockets: [] as Array<EventEmitter & { sent: string[] }>,
}));
vi.mock("../transport/token", () => ({
  reloadIpcToken: vi.fn(() => fixture.token),
}));
vi.mock("ws", () => ({
  default: class extends EventEmitter {
    static OPEN = 1;
    readyState = 1;
    sent: string[] = [];
    constructor() {
      super();
      fixture.sockets.push(this);
    }
    send(value: string) {
      this.sent.push(value);
    }
    close() {
      this.readyState = 3;
      this.emit("close");
    }
    terminate() {
      this.close();
    }
  },
}));

import { reloadIpcToken } from "../transport/token";
import { RioCoordinator } from "./coordinator";

let coordinator: RioCoordinator;
afterEach(() => {
  coordinator?.disconnect();
  fixture.sockets.length = 0;
  fixture.token = "old-file-token";
  vi.clearAllMocks();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it.each([
  false,
  true,
])("auth failure preserves token provenance (explicit=%s)", async (explicit) => {
  vi.useFakeTimers();
  vi.spyOn(Math, "random").mockReturnValue(0.5);
  coordinator = new RioCoordinator(
    "ws://127.0.0.1:7200",
    explicit ? { token: "fixture-token" } : undefined,
  );
  const initial = coordinator.connectToCore();
  const rejected = expect(initial).rejects.toThrow(
    "Core closed before authentication",
  );
  const first = fixture.sockets[0];
  first.emit("open");
  expect(JSON.parse(first.sent[0]).auth_token).toBe(
    explicit ? "fixture-token" : "old-file-token",
  );
  first.emit(
    "message",
    JSON.stringify({ type: "shutdown", reason: "auth_failed" }),
  );
  first.emit("close");
  await rejected;
  fixture.token = "new-file-token";
  await vi.advanceTimersByTimeAsync(4000);
  expect(fixture.sockets).toHaveLength(2);
  const second = fixture.sockets[1];
  second.emit("open");
  expect(JSON.parse(second.sent[0]).auth_token).toBe(
    explicit ? "fixture-token" : "new-file-token",
  );
  if (explicit) expect(reloadIpcToken).not.toHaveBeenCalled();
});
