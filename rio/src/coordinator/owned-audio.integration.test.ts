import { once } from "node:events";
import { expect, it, vi } from "vitest";
import WebSocket, { WebSocketServer } from "ws";
import { CONTRACT_VERSION } from "../contracts";
import {
  decodeOwnedAudioFrame,
  parseAudioEnvelope,
} from "../transport/binary-audio";
import { RioCoordinator } from "./coordinator";

it("authenticates the real coordinator socket and separates submission, receipt and drain", async () => {
  const server = new WebSocketServer({ host: "127.0.0.1", port: 0 });
  await once(server, "listening");
  const address = server.address();
  if (!address || typeof address === "string")
    throw new Error("listener address");
  const coordinator = new RioCoordinator("ws://127.0.0.1:7200", {
    audioUrl: `ws://127.0.0.1:${address.port}`,
  });
  const observed = vi.fn();
  coordinator.onOwnedAudioEvent(observed);
  const internals = coordinator as unknown as {
    coreSocket: WebSocket;
    connectAudioSocket(): void;
  };
  internals.coreSocket = {
    readyState: WebSocket.OPEN,
    close() {},
  } as WebSocket;
  const connected = once(server, "connection");
  internals.connectAudioSocket();
  const [peer] = (await connected) as [WebSocket];
  const received: Buffer[] = [];
  let handshake: unknown;
  const id = "12345678-1234-1234-1234-123456789abc";
  peer.on("message", (data, binary) => {
    if (binary) received.push(Buffer.from(data as Buffer));
    else {
      const message = parseAudioEnvelope(data.toString());
      if (message.type === "handshake") {
        handshake = message;
        peer.send(
          JSON.stringify({
            type: "audio_ready",
            version: 1,
            connection_id: id,
          }),
        );
      } else if (message.type === "audio_ping")
        peer.send(JSON.stringify({ ...message, type: "audio_pong" }));
    }
  });
  try {
    await vi.waitFor(() =>
      expect(handshake).toMatchObject({
        type: "handshake",
        version: CONTRACT_VERSION,
        role: "rio_audio",
        audio_output_version: 1,
      }),
    );
    await vi.waitFor(() =>
      expect(
        (coordinator as unknown as { ownedAudio: { id: string | null } })
          .ownedAudio?.id,
      ).toBe(id),
    );
    expect(coordinator.beginAudio("1")).toBe(true);
    coordinator.appendAudio("1", Buffer.alloc(4));
    coordinator.finishAudio("1");
    await vi.waitFor(() => expect(received).toHaveLength(3));
    expect(
      received
        .map(decodeOwnedAudioFrame)
        .map((frame) => [frame.operation, frame.outputSeq, frame.sourceOffset]),
    ).toEqual([
      [1, 1, 0],
      [2, 1, 0],
      [3, 1, 2],
    ]);
    peer.send(
      JSON.stringify({
        type: "audio_final_received",
        version: 1,
        connection_id: id,
        output_seq: 1,
        source_samples: 2,
      }),
    );
    peer.send(
      JSON.stringify({
        type: "audio_terminal",
        version: 1,
        connection_id: id,
        output_seq: 1,
        source_samples: 2,
        outcome: "drained",
        reason: "completed",
      }),
    );
    await vi.waitFor(() =>
      expect(observed).toHaveBeenCalledWith({
        type: "terminal",
        connectionId: id,
        token: "1",
        outcome: "drained",
        reason: "completed",
      }),
    );
    expect(coordinator.beginAudio("1")).toBe(false);
    expect(coordinator.beginAudio("2")).toBe(true);
    peer.send(
      JSON.stringify({
        type: "audio_terminal",
        version: 1,
        connection_id: id,
        output_seq: 2,
        source_samples: 0,
        outcome: "aborted",
        reason: "device_reset",
      }),
    );
    await vi.waitFor(() =>
      expect(observed).toHaveBeenCalledWith({
        type: "terminal",
        connectionId: id,
        token: "2",
        outcome: "aborted",
        reason: "device_reset",
      }),
    );
    coordinator.disconnect();
    expect(observed).toHaveBeenLastCalledWith({
      type: "lost",
      connectionId: id,
    });
  } finally {
    coordinator.disconnect();
    peer.terminate();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
});
