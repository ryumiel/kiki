import { EventEmitter } from "node:events";
import * as net from "node:net";
import { afterEach, expect, it, vi } from "vitest";
import { NativeWriter } from "./native-writer";

const sockets: net.Socket[] = [];
afterEach(() => {
  for (const socket of sockets.splice(0)) socket.destroy();
  vi.useRealTimers();
});
async function pair() {
  const server = net.createServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as net.AddressInfo).port;
  const client = net.connect(port, "127.0.0.1");
  const peer = await new Promise<net.Socket>((resolve) =>
    server.once("connection", resolve),
  );
  server.close();
  sockets.push(client, peer);
  return { client, peer };
}

it("writes media before its exact completion in FIFO order", async () => {
  const { client, peer } = await pair();
  const writer = new NativeWriter(peer, () => {});
  const received: unknown[] = [];
  client.on("data", (bytes) => {
    for (const line of bytes.toString().trim().split("\n"))
      received.push(JSON.parse(line));
  });
  expect(
    writer.send(
      {
        type: "output_audio",
        operation_id: "0".repeat(32),
        output_id: 1,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      },
      "media",
    ),
  ).toBe(true);
  expect(
    writer.send(
      {
        type: "output_done",
        operation_id: "0".repeat(32),
        output_id: 1,
        final_samples: 480,
      },
      "media",
    ),
  ).toBe(true);
  await new Promise((resolve) => setTimeout(resolve, 10));
  expect((received as { type: string }[]).map((value) => value.type)).toEqual([
    "output_audio",
    "output_done",
  ]);
});

it("rejects a media burst at finite capacity and reports failure", async () => {
  const { client, peer } = await pair();
  client.pause();
  const failures: string[] = [];
  const writer = new NativeWriter(peer, (reason) => failures.push(reason));
  const frame = {
    type: "output_audio",
    operation_id: "0".repeat(32),
    output_id: 1,
    start_sample: 0,
    pcm_base64: Buffer.alloc(960).toString("base64"),
  };
  let accepted = 0;
  while (writer.send(frame, "media")) {
    accepted++;
    if (accepted > 1000) throw new Error("writer has no finite capacity");
  }
  expect(accepted).toBeLessThan(400);
  expect(failures).toEqual(["output_capacity"]);
});

it("reserves a finite control budget under a paused real socket", async () => {
  const { client, peer } = await pair();
  client.pause();
  const failures: string[] = [];
  const writer = new NativeWriter(peer, (reason) => failures.push(reason));
  const status = {
    type: "status",
    mode: "dcs",
    provider: "unavailable",
    core: "unavailable",
    operation_id: null,
    input_active: false,
    output_active: false,
    reason: "heartbeat",
  };
  let accepted = 0;
  while (writer.send(status)) {
    accepted++;
    if (accepted > 2000) throw new Error("control has no finite capacity");
  }
  expect(accepted).toBeGreaterThan(100);
  expect(failures).toEqual(["output_capacity"]);
});

it("reports a socket that stays blocked for five seconds", async () => {
  vi.useFakeTimers();
  const peer = Object.assign(new EventEmitter(), {
    destroyed: false,
    write: vi.fn(() => false),
    destroy: vi.fn(),
  }) as unknown as net.Socket;
  const failures: string[] = [];
  const writer = new NativeWriter(peer, (reason) => failures.push(reason));
  const frame = {
    type: "output_audio",
    operation_id: "0".repeat(32),
    output_id: 1,
    start_sample: 0,
    pcm_base64: Buffer.alloc(960).toString("base64"),
  };
  expect(writer.send(frame, "media")).toBe(true);
  await vi.advanceTimersByTimeAsync(5_000);
  expect(failures).toEqual(["output_blocked"]);
});

it("counts dedicated hello_reply against the finite completion budget", async () => {
  const { peer } = await pair();
  const writer = new NativeWriter(peer, () => {});
  expect(
    writer.send({
      type: "hello_reply",
      request_id: 1,
      version: 2,
      result: "ok",
      mode: "dcs",
      reason: "version_accepted",
    }),
  ).toBe(true);
  expect(writer.pendingCompletions).toBe(1);
  writer.close();
});
