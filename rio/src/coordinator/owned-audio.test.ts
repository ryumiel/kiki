import { EventEmitter } from "node:events";
import { afterEach, expect, it, vi } from "vitest";
import type WebSocket from "ws";
import { decodeOwnedAudioFrame } from "../transport/binary-audio";
import { OwnedAudioConnection } from "./owned-audio";

const logs = vi.hoisted(() => ({ info: vi.fn() }));
vi.mock("../logging", () => ({ createLogger: () => logs }));

const id = "12345678-1234-1234-1234-123456789abc";
class FakeSocket extends EventEmitter {
  sent: Array<Buffer | string> = [];
  terminated = false;
  send(frame: Buffer | string, callback: (error?: Error) => void) {
    this.sent.push(frame);
    callback();
  }
  terminate() {
    this.terminated = true;
    this.emit("close");
  }
  message(value: object) {
    this.emit("message", Buffer.from(JSON.stringify(value)), false);
  }
}
function ready(socket: FakeSocket) {
  socket.message({ type: "audio_ready", version: 1, connection_id: id });
}
function frames(socket: FakeSocket) {
  return socket.sent.filter(Buffer.isBuffer).map(decodeOwnedAudioFrame);
}
afterEach(() => {
  vi.useRealTimers();
  logs.info.mockClear();
});

it("sends consecutive owners with exact offsets and retains a captured interruption cutoff", () => {
  const socket = new FakeSocket();
  const media = new OwnedAudioConnection(socket as unknown as WebSocket);
  expect(media.begin("A")).toBe(false);
  ready(socket);
  expect(media.begin("A")).toBe(true);
  media.data("A", Buffer.alloc(960));
  media.final("A");
  expect(media.retire("press-1")).toBe(true);
  expect(media.begin("B")).toBe(true);
  expect(media.retire("press-1")).toBe(false);
  media.data("A", Buffer.alloc(2));
  media.data("B", Buffer.alloc(2));
  media.final("B");
  expect(
    frames(socket).map((f) => [f.operation, f.outputSeq, f.sourceOffset]),
  ).toEqual([
    [1, 1, 0],
    [2, 1, 0],
    [3, 1, 480],
    [4, 1, 0],
    [1, 2, 0],
    [2, 2, 0],
    [3, 2, 1],
  ]);
  media.close();
});

it("requires the matching pong even if other traffic arrives, and accepts long playback with matching pongs", () => {
  vi.useFakeTimers();
  const socket = new FakeSocket();
  const media = new OwnedAudioConnection(socket as unknown as WebSocket);
  ready(socket);
  media.begin("A");
  for (let nonce = 1; nonce <= 8; nonce++) {
    vi.advanceTimersByTime(2_000);
    socket.message({
      type: "audio_pong",
      version: 1,
      connection_id: id,
      nonce,
    });
  }
  expect(socket.terminated).toBe(false);
  vi.advanceTimersByTime(2_000);
  socket.message({
    type: "audio_pong",
    version: 1,
    connection_id: id,
    nonce: 8,
  });
  socket.message({
    type: "audio_ping",
    version: 1,
    connection_id: id,
    nonce: 42,
  });
  vi.advanceTimersByTime(5_000);
  expect(socket.terminated).toBe(true);
  media.close();
});

it("does not send old tail after the captured socket closes", () => {
  const socket = new FakeSocket();
  const media = new OwnedAudioConnection(socket as unknown as WebSocket);
  ready(socket);
  media.begin("A");
  socket.emit("close");
  media.data("A", Buffer.alloc(2));
  media.final("A");
  expect(frames(socket).map((f) => f.operation)).toEqual([1]);
});

it("keeps receipt and terminal distinct and never overwrites a drained outcome after a late send failure", () => {
  const socket = new FakeSocket();
  const media = new OwnedAudioConnection(socket as unknown as WebSocket);
  ready(socket);
  media.begin("A");
  media.data("A", Buffer.alloc(2));
  media.final("A");
  socket.message({
    type: "audio_final_received",
    version: 1,
    connection_id: id,
    output_seq: 1,
    source_samples: 1,
  });
  expect(
    logs.info.mock.calls.filter(([, message]) => message === "Audio terminal"),
  ).toHaveLength(0);
  let callback: ((error?: Error) => void) | undefined;
  socket.send = (frame, done) => {
    socket.sent.push(frame);
    callback = done;
  };
  media.retire("press");
  socket.message({
    type: "audio_terminal",
    version: 1,
    connection_id: id,
    output_seq: 1,
    source_samples: 1,
    outcome: "drained",
    reason: "completed",
  });
  callback?.(new Error("late failure"));
  const terminals = logs.info.mock.calls.filter(
    ([, message]) => message === "Audio terminal",
  );
  expect(terminals).toHaveLength(1);
  expect(terminals[0][0]).toMatchObject({
    token: "A",
    outcome: "drained",
    reason: "completed",
  });
});

it("ignores foreign replies and keeps old socket teardown away from a replacement", () => {
  const old = new FakeSocket();
  const replacement = new FakeSocket();
  const a = new OwnedAudioConnection(old as unknown as WebSocket);
  const b = new OwnedAudioConnection(replacement as unknown as WebSocket);
  ready(old);
  ready(replacement);
  a.begin("A");
  b.begin("B");
  old.emit("close");
  old.message({
    type: "audio_terminal",
    version: 1,
    connection_id: id,
    output_seq: 1,
    source_samples: 0,
    outcome: "aborted",
    reason: "transport_lost",
  });
  replacement.message({
    type: "audio_terminal",
    version: 1,
    connection_id: "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
    output_seq: 1,
    source_samples: 0,
    outcome: "aborted",
    reason: "transport_lost",
  });
  expect(b.data("B", Buffer.alloc(2))).toBe(true);
  expect(frames(replacement).map((f) => f.operation)).toEqual([1, 2]);
  b.close();
});

it("delivers a validated terminal checkpoint including explicit zero", () => {
  const socket = new FakeSocket();
  const events = vi.fn();
  const media = new OwnedAudioConnection(
    socket as unknown as WebSocket,
    () => {},
    events,
  );
  ready(socket);
  media.begin("A");
  media.data("A", Buffer.alloc(4));
  media.final("A");
  socket.message({
    type: "audio_terminal",
    version: 1,
    connection_id: id,
    output_seq: 1,
    source_samples: 2,
    outcome: "drained",
    reason: "completed",
    playback_checkpoint_source_samples: 0,
  });
  expect(events).toHaveBeenCalledWith({
    type: "terminal",
    connectionId: id,
    token: "A",
    outcome: "drained",
    reason: "completed",
    playedSamples: 0,
  });
  media.close();
});

it("fails the media connection when a terminal checkpoint exceeds accepted samples", () => {
  const socket = new FakeSocket();
  const events = vi.fn();
  const media = new OwnedAudioConnection(
    socket as unknown as WebSocket,
    () => {},
    events,
  );
  ready(socket);
  media.begin("A");
  media.data("A", Buffer.alloc(4));
  socket.message({
    type: "audio_terminal",
    version: 1,
    connection_id: id,
    output_seq: 1,
    source_samples: 1,
    outcome: "aborted",
    reason: "interrupted",
    playback_checkpoint_source_samples: 2,
  });
  expect(socket.terminated).toBe(true);
  expect(events.mock.calls.some(([event]) => event.type === "terminal")).toBe(
    false,
  );
  media.close();
});
