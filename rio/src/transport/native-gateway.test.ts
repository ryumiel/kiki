import { chmodSync, mkdtempSync, rmSync } from "node:fs";
import * as net from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DeterministicProvider } from "../conversation/deterministic";
import { ConversationSession } from "../conversation/session";
import { NativeGateway } from "./native-gateway";

describe.each(["unix", "tcp"] as const)("%s gateway", (transport) => {
  const cleanup: Array<() => Promise<void>> = [];
  const itMac = it.skipIf(
    transport === "unix" && process.platform !== "darwin",
  );
  afterEach(async () => {
    for (const close of cleanup.splice(0)) await close();
  });
  function connection(gateway: NativeGateway): net.NetConnectOpts {
    const address = gateway.address;
    return address
      ? { host: address.address, port: address.port }
      : { path: gateway.path };
  }
  async function fixture(
    allowHalfOpen = false,
    mode: "dcs" | "general" | "training" = "dcs",
    coreReady = true,
  ) {
    const root = mkdtempSync(
      transport === "unix" ? "/private/tmp/kg-" : join(tmpdir(), "kg-"),
    );
    chmodSync(root, 0o700);
    const provider = new DeterministicProvider(true);
    let gateway!: NativeGateway;
    const session = new ConversationSession(
      { sendToolRequest: vi.fn() },
      {
        nativeTranscript: (...args) => gateway.nativeTranscript(...args),
        nativeAudio: (...args) => gateway.nativeAudio(...args),
        nativeOutputDone: (...args) => gateway.nativeOutputDone(...args),
        nativeOutputAborted: (...args) => gateway.nativeOutputAborted(...args),
        nativeOperationEnded: (...args) =>
          gateway.nativeOperationEnded(...args),
      },
      10_000,
      mode,
    );
    gateway = new NativeGateway(
      root,
      session,
      provider,
      () => coreReady,
      mode,
      transport === "tcp"
        ? { transport, host: "127.0.0.1", port: 0, allowLan: false }
        : { transport },
    );
    await gateway.listen();
    cleanup.push(async () => {
      await gateway.close();
      await session.close();
      rmSync(root, { recursive: true, force: true });
    });
    function peer() {
      const socket = net.connect({ ...connection(gateway), allowHalfOpen });
      const messages: any[] = [];
      let partial = "";
      socket.on("data", (bytes) => {
        partial += bytes.toString();
        while (partial.includes("\n")) {
          const index = partial.indexOf("\n");
          messages.push(JSON.parse(partial.slice(0, index)));
          partial = partial.slice(index + 1);
        }
      });
      cleanup.push(async () => {
        socket.destroy();
      });
      const send = (value: unknown) =>
        socket.write(`${JSON.stringify(value)}\n`);
      const until = async (predicate: () => boolean) => {
        for (let i = 0; i < 100; i++) {
          if (predicate()) return;
          await new Promise((resolve) => setTimeout(resolve, 5));
        }
        throw new Error(`no matching reply: ${JSON.stringify(messages)}`);
      };
      return { socket, messages, send, until };
    }
    return { gateway, provider, session, ...peer(), reconnect: peer };
  }

  for (const fault of ["malformed JSON", "oversized line"] as const) {
    itMac(
      `${fault} closes the active peer and permits fresh admission`,
      async () => {
        const f = await fixture();
        f.send({ type: "hello", request_id: 1, version: 2 });
        f.send({ type: "media_ready", request_id: 2, ready: true });
        f.send({ type: "start", request_id: 3 });
        await f.until(() =>
          f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
        );
        const { limits } = require("../../../contracts/native-client-v2.json");
        f.socket.on("error", () => {});
        f.socket.write(
          fault === "malformed JSON"
            ? "{broken}\n"
            : " ".repeat(limits.max_line_bytes + 1),
        );
        await f.until(
          () => f.socket.destroyed && f.session.nativeOperationId() === null,
        );
        expect(f.provider.nativeCommits).toBe(0);
        const fresh = f.reconnect();
        fresh.send({ type: "hello", request_id: 1, version: 2 });
        await fresh.until(() =>
          fresh.messages.some((m) => m.type === "hello_reply"),
        );
        expect(
          fresh.messages.find((m) => m.type === "hello_reply").result,
        ).toBe("ok");
        fresh.send({ type: "media_ready", request_id: 2, ready: true });
        fresh.send({ type: "start", request_id: 3 });
        await fresh.until(() =>
          fresh.messages.some((m) => m.request_id === 3 && m.result === "ok"),
        );
        expect(f.session.nativeOperationId()).toBeTruthy();
      },
    );
  }

  for (const staleCommand of ["input_audio", "ptt_release"] as const) {
    itMac(
      `old-operation ${staleCommand} after reconnect never commits or revives retired authority`,
      async () => {
        const f = await fixture();
        f.send({ type: "hello", request_id: 1, version: 2 });
        f.send({ type: "media_ready", request_id: 2, ready: true });
        f.send({ type: "start", request_id: 3 });
        await f.until(() =>
          f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
        );
        const oldOperation = f.session.nativeOperationId();
        const oldAudio = {
          type: "input_audio",
          operation_id: oldOperation,
          utterance_id: 1,
          start_sample: 0,
          pcm_base64: Buffer.alloc(960, 9).toString("base64"),
        };
        f.send({
          type: "ptt_press",
          request_id: 4,
          operation_id: oldOperation,
          utterance_id: 1,
          interrupted_output_id: null,
          played_samples: 0,
        });
        await f.until(() =>
          f.messages.some((m) => m.request_id === 4 && m.result === "ok"),
        );
        f.send(oldAudio);
        f.send({ type: "outcomes", request_id: 5, operation_id: oldOperation });
        await f.until(() => f.messages.some((m) => m.request_id === 5));
        expect(f.provider.nativeInput).toHaveLength(1);
        f.socket.destroy();
        await f.until(() => f.session.nativeOperationId() === null);
        const fresh = f.reconnect();
        fresh.send({ type: "hello", request_id: 1, version: 2 });
        fresh.send({ type: "media_ready", request_id: 2, ready: true });
        fresh.send({ type: "start", request_id: 3 });
        await fresh.until(() =>
          fresh.messages.some((m) => m.request_id === 3 && m.result === "ok"),
        );
        const operation = f.session.nativeOperationId();
        expect(operation).not.toBe(oldOperation);
        fresh.send({
          type: "ptt_press",
          request_id: 4,
          operation_id: operation,
          utterance_id: 1,
          interrupted_output_id: null,
          played_samples: 0,
        });
        await fresh.until(() =>
          fresh.messages.some((m) => m.request_id === 4 && m.result === "ok"),
        );
        const freshPcm = Buffer.alloc(960, 3);
        if (staleCommand === "ptt_release") {
          fresh.send({
            type: "input_audio",
            operation_id: operation,
            utterance_id: 1,
            start_sample: 0,
            pcm_base64: freshPcm.toString("base64"),
          });
          await fresh.until(() => f.provider.nativeInput.length === 1);
          expect(f.provider.nativeInput).toEqual([freshPcm]);
        }
        fresh.send(
          staleCommand === "input_audio"
            ? oldAudio
            : {
                type: staleCommand,
                request_id: 5,
                operation_id: oldOperation,
                utterance_id: 1,
                final_samples: 480,
              },
        );
        if (staleCommand === "input_audio") {
          fresh.socket.on("error", () => {});
          await fresh.until(
            () =>
              fresh.socket.destroyed && f.session.nativeOperationId() === null,
          );
          expect(f.provider.nativeInput).toHaveLength(0);
          expect(f.provider.nativeCommits).toBe(0);
          expect(
            f.provider.emitNativeResponse(oldOperation ?? "", "stale-response"),
          ).toBe(false);
          return;
        }
        if (staleCommand === "ptt_release") {
          await fresh.until(() =>
            fresh.messages.some((m) => m.request_id === 5),
          );
          expect(fresh.messages.find((m) => m.request_id === 5).result).toBe(
            "invalid",
          );
        }
        fresh.send({
          type: "outcomes",
          request_id: 6,
          operation_id: operation,
        });
        await fresh.until(() => fresh.messages.some((m) => m.request_id === 6));
        expect(f.provider.nativeInput).toEqual([freshPcm]);
        expect(f.provider.nativeCommits).toBe(0);
        expect(f.session.nativeOperationId()).toBe(operation);
        fresh.send({
          type: "ptt_release",
          request_id: 7,
          operation_id: operation,
          utterance_id: 1,
          final_samples: 480,
        });
        await fresh.until(() => fresh.messages.some((m) => m.request_id === 7));
        expect(fresh.messages.find((m) => m.request_id === 7).result).toBe(
          "ok",
        );
        expect(f.provider.nativeCommits).toBe(1);
        expect(f.session.nativeOperationId()).toBe(operation);
      },
    );
  }

  itMac(
    "closes before attachment allocation if low-latency socket setup fails",
    async () => {
      const lowLatency = vi
        .spyOn(net.Socket.prototype, "setNoDelay")
        .mockImplementationOnce(() => {
          throw new Error("socket setup failed");
        });
      try {
        const f = await fixture();
        f.socket.on("error", () => {});
        await f.until(() => f.socket.destroyed);
        expect(f.provider.configuration).toBeNull();
        expect(f.session.nativeOperationId()).toBeNull();
      } finally {
        lowLatency.mockRestore();
      }
    },
  );

  itMac(
    "admits hello, readiness and Start through a real private socket",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.type === "status"));
      expect(f.messages[0]).toMatchObject({
        type: "hello_reply",
        version: 2,
        mode: "dcs",
        request_id: 1,
        result: "ok",
      });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      expect(f.provider.configuration).not.toBeNull();
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({ type: "end", request_id: 4, operation_id: operation });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      expect(f.session.nativeOperationId()).toBeNull();
    },
  );

  itMac(
    "returns a schema-valid unsupported-version reply and then closes",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 1));
      expect(f.messages[0]).toEqual({
        type: "hello_reply",
        version: 2,
        mode: "dcs",
        request_id: 1,
        result: "invalid",
        reason: "unsupported_version",
      });
      await f.until(() => f.socket.readableEnded || f.socket.destroyed);
    },
  );

  itMac(
    "rejects pipelined commands after version mismatch before provider allocation",
    async () => {
      const f = await fixture();
      f.socket.write(
        [
          { type: "hello", request_id: 1, version: 1 },
          { type: "media_ready", request_id: 2, ready: true },
          { type: "start", request_id: 3 },
        ]
          .map((m) => `${JSON.stringify(m)}\n`)
          .join(""),
      );
      await f.until(() => f.socket.readableEnded || f.socket.destroyed);
      expect(f.messages).toEqual([
        {
          type: "hello_reply",
          request_id: 1,
          version: 2,
          mode: "dcs",
          result: "invalid",
          reason: "unsupported_version",
        },
      ]);
      expect(f.provider.configuration).toBeNull();
      expect(f.session.nativeOperationId()).toBeNull();
    },
  );

  itMac(
    "checks version before busy without disturbing the accepted attachment",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.type === "status"));
      const second = net.connect(connection(f.gateway));
      cleanup.push(async () => {
        second.destroy();
      });
      const reply = await new Promise<any>((resolve, reject) => {
        second.once("data", (bytes) =>
          resolve(JSON.parse(bytes.toString().trim())),
        );
        second.once("error", reject);
        second.write(
          `${JSON.stringify({ type: "hello", request_id: 1, version: 1 })}\n${JSON.stringify({ type: "start", request_id: 2 })}\n`,
        );
      });
      expect(reply).toEqual({
        type: "hello_reply",
        request_id: 1,
        version: 2,
        mode: "dcs",
        result: "invalid",
        reason: "unsupported_version",
      });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      await f.until(() => f.messages.some((m) => m.request_id === 2));
      expect(f.messages.find((m) => m.request_id === 2).result).toBe("ok");
    },
  );

  itMac("rejects a second client without replacing the owner", async () => {
    const f = await fixture();
    f.send({ type: "hello", request_id: 1, version: 2 });
    await f.until(() => f.messages.some((m) => m.type === "status"));
    const second = net.connect(connection(f.gateway));
    cleanup.push(async () => {
      second.destroy();
    });
    const reply = await new Promise<any>((resolve, reject) => {
      second.once("data", (bytes) =>
        resolve(JSON.parse(bytes.toString().trim())),
      );
      second.once("error", reject);
      second.write(
        `${JSON.stringify({ type: "hello", request_id: 7, version: 2 })}\n`,
      );
    });
    expect(reply).toMatchObject({
      type: "hello_reply",
      version: 2,
      mode: "dcs",
      request_id: 7,
      result: "busy",
    });
    f.send({ type: "media_ready", request_id: 2, ready: true });
    await f.until(() => f.messages.some((m) => m.request_id === 2));
    expect(f.messages.find((m) => m.request_id === 2).result).toBe("ok");
  });

  itMac.each(["dcs", "general"] as const)(
    "%s preserves input order, emits frames before exact done and keeps an outcomes snapshot after End",
    async (mode) => {
      const f = await fixture(false, mode, mode === "dcs");
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      const pcm = Buffer.alloc(960);
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 1,
        start_sample: 0,
        pcm_base64: pcm.toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 5,
        operation_id: operation,
        utterance_id: 1,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      expect(f.provider.nativeCommits).toBe(1);
      expect(f.provider.emitNativeResponse(operation, "response")).toBe(true);
      expect(
        f.provider.emitNativeAudio(operation, "response", "item", 0, 0, pcm),
      ).toBe(true);
      expect(f.provider.emitNativeOutputDone(operation, "response", 480)).toBe(
        true,
      );
      await f.until(() => f.messages.some((m) => m.type === "output_done"));
      expect(
        f.messages.findIndex((m) => m.type === "output_audio"),
      ).toBeLessThan(f.messages.findIndex((m) => m.type === "output_done"));
      f.send({
        type: "playback",
        operation_id: operation,
        output_id: 1,
        played_samples: 480,
        state: "complete",
      });
      f.send({ type: "end", request_id: 6, operation_id: operation });
      await f.until(() => f.messages.some((m) => m.request_id === 6));
      f.send({ type: "outcomes", request_id: 7, operation_id: operation });
      await f.until(() =>
        f.messages.some((m) => m.type === "outcomes_snapshot"),
      );
      expect(
        f.messages.find((m) => m.type === "outcomes_snapshot"),
      ).toMatchObject({
        request_id: 7,
        operation_id: operation,
        retention: "not_retained",
        records: [],
      });
    },
  );

  itMac.each(["dcs", "general"] as const)(
    "%s discards retired playback completion while successor input continues",
    async (mode) => {
      const f = await fixture(false, mode, mode === "dcs");
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 1,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 5,
        operation_id: operation,
        utterance_id: 1,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      expect(f.provider.emitNativeResponse(operation, "response")).toBe(true);
      expect(
        f.provider.emitNativeAudio(
          operation,
          "response",
          "item",
          0,
          0,
          Buffer.alloc(960),
        ),
      ).toBe(true);
      expect(f.provider.emitNativeOutputDone(operation, "response", 480)).toBe(
        true,
      );
      expect(
        f.provider.emitNativeGenerationDone(operation, "response", {
          itemId: "item",
          contentIndex: 0,
          finalSamples: 480,
        }),
      ).toBe(true);
      await f.until(() => f.messages.some((m) => m.type === "output_done"));
      f.send({
        type: "playback",
        operation_id: operation,
        output_id: 1,
        played_samples: 480,
        state: "complete",
      });
      f.send({
        type: "ptt_press",
        request_id: 6,
        operation_id: operation,
        utterance_id: 2,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 6));
      expect(f.messages.find((m) => m.request_id === 6).result).toBe("ok");
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 2,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "playback",
        operation_id: operation,
        output_id: 1,
        played_samples: 480,
        state: "complete",
      });
      f.send({
        type: "ptt_release",
        request_id: 7,
        operation_id: operation,
        utterance_id: 2,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 7));
      expect(f.messages.find((m) => m.request_id === 7).result).toBe("ok");
      expect(f.provider.nativeCommits).toBe(2);
      expect(f.session.nativeOperationId()).toBe(operation);
    },
  );

  itMac(
    "discards old-operation playback after outcome routing expires",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      const oldOperation = f.messages.find(
        (m) => m.request_id === 3,
      ).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: oldOperation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "input_audio",
        operation_id: oldOperation,
        utterance_id: 1,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 5,
        operation_id: oldOperation,
        utterance_id: 1,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      expect(f.provider.emitNativeResponse(oldOperation, "response")).toBe(
        true,
      );
      expect(
        f.provider.emitNativeAudio(
          oldOperation,
          "response",
          "item",
          0,
          0,
          Buffer.alloc(960),
        ),
      ).toBe(true);
      expect(
        f.provider.emitNativeOutputDone(oldOperation, "response", 480),
      ).toBe(true);
      expect(
        f.provider.emitNativeGenerationDone(oldOperation, "response", {
          itemId: "item",
          contentIndex: 0,
          finalSamples: 480,
        }),
      ).toBe(true);
      await f.until(() => f.messages.some((m) => m.type === "output_done"));
      f.send({
        type: "playback",
        operation_id: oldOperation,
        output_id: 1,
        played_samples: 480,
        state: "complete",
      });
      f.send({ type: "end", request_id: 6, operation_id: oldOperation });
      await f.until(() => f.messages.some((m) => m.request_id === 6));
      const now = Date.now();
      const clock = vi.spyOn(Date, "now").mockReturnValue(now + 60_001);
      let newOperation: string;
      try {
        f.send({ type: "heartbeat" });
        f.send({ type: "start", request_id: 7 });
        await f.until(() => f.messages.some((m) => m.request_id === 7));
        const start = f.messages.find((m) => m.request_id === 7);
        expect(start.result).toBe("ok");
        newOperation = start.operation_id;
      } finally {
        clock.mockRestore();
      }
      f.send({
        type: "ptt_press",
        request_id: 8,
        operation_id: newOperation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 8));
      expect(f.messages.find((m) => m.request_id === 8).result).toBe("ok");
      f.send({
        type: "input_audio",
        operation_id: newOperation,
        utterance_id: 1,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "playback",
        operation_id: oldOperation,
        output_id: 1,
        played_samples: 480,
        state: "complete",
      });
      f.send({
        type: "ptt_release",
        request_id: 9,
        operation_id: newOperation,
        utterance_id: 1,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 9));
      expect(f.messages.find((m) => m.request_id === 9).result).toBe("ok");
      expect(f.provider.nativeCommits).toBe(2);
      expect(f.session.nativeOperationId()).toBe(newOperation);
    },
  );

  itMac("rejects an out-of-range cursor for the current output", async () => {
    const f = await fixture();
    f.send({ type: "hello", request_id: 1, version: 2 });
    f.send({ type: "media_ready", request_id: 2, ready: true });
    f.send({ type: "start", request_id: 3 });
    await f.until(() => f.messages.some((m) => m.request_id === 3));
    const operation = f.messages.find((m) => m.request_id === 3).operation_id;
    f.send({
      type: "ptt_press",
      request_id: 4,
      operation_id: operation,
      utterance_id: 1,
      interrupted_output_id: null,
      played_samples: 0,
    });
    await f.until(() => f.messages.some((m) => m.request_id === 4));
    f.send({
      type: "input_audio",
      operation_id: operation,
      utterance_id: 1,
      start_sample: 0,
      pcm_base64: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "ptt_release",
      request_id: 5,
      operation_id: operation,
      utterance_id: 1,
      final_samples: 480,
    });
    await f.until(() => f.messages.some((m) => m.request_id === 5));
    expect(f.provider.emitNativeResponse(operation, "response")).toBe(true);
    expect(
      f.provider.emitNativeAudio(
        operation,
        "response",
        "item",
        0,
        0,
        Buffer.alloc(960),
      ),
    ).toBe(true);
    await f.until(() => f.messages.some((m) => m.type === "output_audio"));
    const closed = new Promise<void>((resolve) =>
      f.socket.once("close", resolve),
    );
    f.send({
      type: "playback",
      operation_id: operation,
      output_id: 1,
      played_samples: 481,
      state: "playing",
    });
    await closed;
    expect(f.session.nativeOperationId()).toBeNull();
  });

  itMac(
    "closes an attachment on request replay or wrong direction",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.type === "status"));
      f.send({ type: "media_ready", request_id: 1, ready: true });
      await f.until(() => f.socket.destroyed);
      const second = net.connect(connection(f.gateway));
      cleanup.push(async () => {
        second.destroy();
      });
      second.write(
        `${JSON.stringify({ type: "reply", request_id: 1, result: "ok", operation_id: null, reason: "version_accepted" })}\n`,
      );
      await new Promise<void>((resolve) =>
        second.once("close", () => resolve()),
      );
    },
  );

  itMac(
    "does not commit a partial input when its sample cursor jumps",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 1,
        start_sample: 1,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      await f.until(() => f.socket.destroyed);
      expect(f.provider.nativeCommits).toBe(0);
    },
  );

  itMac(
    "End cancels pending Start before a late provider connect can claim authority",
    async () => {
      const f = await fixture();
      let connect!: () => void;
      vi.spyOn(f.provider, "connect").mockImplementation(
        () =>
          new Promise<void>((resolve) => {
            connect = resolve;
          }),
      );
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some(
          (m) => m.type === "status" && m.provider === "connecting",
        ),
      );
      f.send({ type: "end", request_id: 4, operation_id: null });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      expect(f.messages.find((m) => m.request_id === 3)).toMatchObject({
        result: "not_ready",
        operation_id: null,
      });
      connect();
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      expect(f.session.nativeOperationId()).toBeNull();
      expect(f.messages.filter((m) => m.request_id === 3)).toHaveLength(1);
    },
  );

  itMac(
    "reserves End admission when pending control replies saturate",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.socket.pause();
      const commands = Array.from({ length: 15 }, (_, index) => ({
        type: "media_ready",
        request_id: index + 4,
        ready: true,
      }));
      commands.push({
        type: "end",
        request_id: 19,
        operation_id: operation,
      } as any);
      f.socket.write(
        commands.map((command) => `${JSON.stringify(command)}\n`).join(""),
      );
      await f.until(() => f.session.nativeOperationId() === null);
      f.socket.resume();
      await f.until(() => f.messages.some((m) => m.request_id === 19));
      expect(f.messages.find((m) => m.request_id === 18)).toMatchObject({
        result: "capacity",
        reason: "control_capacity",
      });
      expect(f.messages.find((m) => m.request_id === 19).result).toBe("ok");
    },
  );

  itMac(
    "readiness loss cancels pending Start and late connect cannot reopen it",
    async () => {
      const f = await fixture();
      let connect!: () => void;
      vi.spyOn(f.provider, "connect").mockImplementation(
        () =>
          new Promise<void>((resolve) => {
            connect = resolve;
          }),
      );
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.provider === "connecting"));
      f.send({ type: "media_ready", request_id: 4, ready: false });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      expect(f.messages.find((m) => m.request_id === 3).result).toBe(
        "not_ready",
      );
      connect();
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      expect(f.session.nativeOperationId()).toBeNull();
      expect(f.messages.filter((m) => m.request_id === 3)).toHaveLength(1);
    },
  );

  itMac(
    "delivers a Start reply when provider setup completes near its ten-second budget",
    async () => {
      const f = await fixture();
      const originalConnect = f.provider.connect.bind(f.provider);
      vi.spyOn(f.provider, "connect").mockImplementation(async () => {
        await new Promise((resolve) => setTimeout(resolve, 9_500));
        await originalConnect();
      });
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      const heartbeat = setInterval(() => f.send({ type: "heartbeat" }), 500);
      try {
        f.send({ type: "start", request_id: 3 });
        await new Promise<void>((resolve, reject) => {
          const deadline = setTimeout(
            () => reject(new Error("Start reply missed transit budget")),
            11_000,
          );
          const poll = setInterval(() => {
            if (f.messages.some((m) => m.request_id === 3)) {
              clearInterval(poll);
              clearTimeout(deadline);
              resolve();
            }
          }, 10);
        });
        expect(f.messages.find((m) => m.request_id === 3).result).toBe("ok");
      } finally {
        clearInterval(heartbeat);
      }
    },
    12_000,
  );

  itMac(
    "retires identified output before acknowledging a new press",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 1,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 5,
        operation_id: operation,
        utterance_id: 1,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      expect(f.provider.emitNativeResponse(operation, "response")).toBe(true);
      expect(
        f.provider.emitNativeAudio(
          operation,
          "response",
          "item",
          0,
          0,
          Buffer.alloc(960),
        ),
      ).toBe(true);
      await f.until(() => f.messages.some((m) => m.type === "output_audio"));
      const reconcile = vi.spyOn(f.provider, "reconcileNativeHistory");
      f.send({
        type: "ptt_press",
        request_id: 6,
        operation_id: operation,
        utterance_id: 2,
        interrupted_output_id: 1,
        played_samples: 240,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 6));
      expect(reconcile).toHaveBeenCalledWith("item", 0, 240);
      expect(
        f.messages.findIndex((m) => m.type === "output_abort"),
      ).toBeLessThan(f.messages.findIndex((m) => m.request_id === 6));
      expect(f.messages.find((m) => m.request_id === 6).result).toBe("ok");
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 2,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "playback",
        operation_id: operation,
        output_id: 1,
        played_samples: 240,
        state: "aborted",
      });
      f.send({
        type: "ptt_release",
        request_id: 7,
        operation_id: operation,
        utterance_id: 2,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 7));
      expect(f.messages.find((m) => m.request_id === 7).result).toBe("ok");
      expect(f.provider.nativeCommits).toBe(2);
    },
  );

  itMac("End cancels a press waiting for history reconciliation", async () => {
    const f = await fixture();
    f.send({ type: "hello", request_id: 1, version: 2 });
    f.send({ type: "media_ready", request_id: 2, ready: true });
    f.send({ type: "start", request_id: 3 });
    await f.until(() =>
      f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
    );
    const operation = f.messages.find((m) => m.request_id === 3).operation_id;
    f.send({
      type: "ptt_press",
      request_id: 4,
      operation_id: operation,
      utterance_id: 1,
      interrupted_output_id: null,
      played_samples: 0,
    });
    await f.until(() => f.messages.some((m) => m.request_id === 4));
    f.send({
      type: "input_audio",
      operation_id: operation,
      utterance_id: 1,
      start_sample: 0,
      pcm_base64: Buffer.alloc(960).toString("base64"),
    });
    f.send({
      type: "ptt_release",
      request_id: 5,
      operation_id: operation,
      utterance_id: 1,
      final_samples: 480,
    });
    await f.until(() => f.messages.some((m) => m.request_id === 5));
    expect(f.provider.emitNativeResponse(operation, "response")).toBe(true);
    expect(
      f.provider.emitNativeAudio(
        operation,
        "response",
        "item",
        0,
        0,
        Buffer.alloc(960),
      ),
    ).toBe(true);
    await f.until(() => f.messages.some((m) => m.type === "output_audio"));
    let reconcile!: (value: boolean) => void;
    if (!f.provider.native) throw new Error("fixture missing native provider");
    vi.spyOn(f.provider.native, "reconcileNativeHistory").mockImplementation(
      () =>
        new Promise<boolean>((resolve) => {
          reconcile = resolve;
        }),
    );
    f.send({
      type: "ptt_press",
      request_id: 6,
      operation_id: operation,
      utterance_id: 2,
      interrupted_output_id: 1,
      played_samples: 240,
    });
    await f.until(() => f.messages.some((m) => m.type === "output_abort"));
    f.send({ type: "end", request_id: 7, operation_id: operation });
    await f.until(() => f.messages.some((m) => m.request_id === 6));
    expect(f.messages.find((m) => m.request_id === 6).result).toBe("not_ready");
    reconcile(true);
    await f.until(() => f.messages.some((m) => m.request_id === 7));
    expect(f.session.nativeOperationId()).toBeNull();
    expect(f.messages.filter((m) => m.request_id === 6)).toHaveLength(1);
  });

  itMac(
    "ends the operation visibly when unplayed output exceeds five seconds",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 1,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 5,
        operation_id: operation,
        utterance_id: 1,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      expect(f.provider.emitNativeResponse(operation, "response")).toBe(true);
      expect(
        f.provider.emitNativeAudio(
          operation,
          "response",
          "item",
          0,
          0,
          Buffer.alloc(120_480 * 2),
        ),
      ).toBe(false);
      expect(f.session.nativeOperationId()).toBeNull();
      await f.until(() => f.messages.some((m) => m.type === "output_abort"));
      expect(f.messages.find((m) => m.type === "output_abort").reason).toBe(
        "OUTPUT_CAPACITY",
      );
    },
  );

  itMac(
    "End revokes promptly while a paused reader holds queued media",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 1,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 5,
        operation_id: operation,
        utterance_id: 1,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      expect(f.provider.emitNativeResponse(operation, "response")).toBe(true);
      f.socket.pause();
      expect(
        f.provider.emitNativeAudio(
          operation,
          "response",
          "item",
          0,
          0,
          Buffer.alloc(40_000 * 2),
        ),
      ).toBe(true);
      f.send({ type: "end", request_id: 6, operation_id: operation });
      await f.until(() => f.session.nativeOperationId() === null);
      f.socket.resume();
      await f.until(() => f.messages.some((m) => m.request_id === 6));
      expect(f.messages.find((m) => m.request_id === 6).result).toBe("ok");
    },
  );

  itMac(
    "expires an owning attachment after five seconds without valid client messages",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.type === "status"));
      await new Promise<void>((resolve, reject) => {
        const timer = setTimeout(
          () => reject(new Error("attachment did not expire")),
          6_000,
        );
        f.socket.once("close", () => {
          clearTimeout(timer);
          resolve();
        });
      });
    },
    7_000,
  );

  itMac(
    "pre-hello heartbeats cannot extend the five-second hello deadline",
    async () => {
      const f = await fixture();
      const closed = new Promise<void>((resolve) =>
        f.socket.once("close", resolve),
      );
      f.send({ type: "heartbeat" });
      await Promise.race([
        closed,
        new Promise<never>((_, reject) =>
          setTimeout(
            () =>
              reject(
                new Error("pre-hello heartbeat kept the attachment alive"),
              ),
            300,
          ),
        ),
      ]);
    },
  );

  itMac(
    "post-hello heartbeat refreshes attachment liveness",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.request_id === 1));
      const now = Date.now();
      const clock = vi.spyOn(Date, "now").mockReturnValue(now + 5_100);
      try {
        f.send({ type: "heartbeat" });
        await new Promise((resolve) => setTimeout(resolve, 1_100));
        expect(f.socket.destroyed).toBe(false);
        expect(f.messages.some((m) => m.type === "heartbeat")).toBe(true);
      } finally {
        clock.mockRestore();
      }
    },
    2_000,
  );

  itMac(
    "bounds operation identities retained for late outcomes",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      await f.until(() => f.messages.some((m) => m.request_id === 2));
      for (let index = 0; index < 128; index++) {
        const startRequest = 3 + index * 2;
        const endRequest = startRequest + 1;
        f.send({ type: "start", request_id: startRequest });
        await f.until(() =>
          f.messages.some((m) => m.request_id === startRequest),
        );
        const start = f.messages.find((m) => m.request_id === startRequest);
        expect(start.result).toBe("ok");
        f.send({
          type: "end",
          request_id: endRequest,
          operation_id: start.operation_id,
        });
        await f.until(() =>
          f.messages.some((m) => m.request_id === endRequest),
        );
      }
      f.send({ type: "start", request_id: 259 });
      await f.until(() => f.messages.some((m) => m.request_id === 259));
      expect(f.messages.find((m) => m.request_id === 259)).toMatchObject({
        result: "capacity",
        operation_id: null,
        reason: "outcome_history_capacity",
      });
      expect(f.session.nativeOperationId()).toBeNull();
      const now = Date.now();
      const clock = vi.spyOn(Date, "now").mockReturnValue(now + 60_001);
      try {
        f.send({ type: "start", request_id: 260 });
        await f.until(() => f.messages.some((m) => m.request_id === 260));
        expect(f.messages.find((m) => m.request_id === 260).result).toBe("ok");
      } finally {
        clock.mockRestore();
      }
    },
    15_000,
  );

  itMac(
    "bounds repeated End requests while the first cleanup is pending",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
      );
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      let release!: () => void;
      vi.spyOn(f.provider, "disconnect").mockImplementation(
        () =>
          new Promise<void>((resolve) => {
            release = resolve;
          }),
      );
      const end = vi.spyOn(f.session, "endNative");
      const requests = [
        { type: "end", request_id: 4, operation_id: operation },
        ...Array.from({ length: 9 }, (_, index) => ({
          type: "end",
          request_id: index + 5,
          operation_id: null,
        })),
      ];
      f.socket.write(
        requests.map((message) => `${JSON.stringify(message)}\n`).join(""),
      );
      try {
        await f.until(() => f.messages.some((m) => m.request_id === 13));
        expect(end).toHaveBeenCalledTimes(1);
        for (let requestId = 5; requestId <= 13; requestId++)
          expect(
            f.messages.find((m) => m.request_id === requestId).result,
          ).toBe("busy");
      } finally {
        release();
      }
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      expect(f.messages.find((m) => m.request_id === 4).result).toBe("ok");
    },
  );

  itMac("a stale End does not block the current operation's End", async () => {
    const f = await fixture();
    f.send({ type: "hello", request_id: 1, version: 2 });
    f.send({ type: "media_ready", request_id: 2, ready: true });
    f.send({ type: "start", request_id: 3 });
    await f.until(() => f.messages.some((m) => m.request_id === 3));
    const operation = f.messages.find((m) => m.request_id === 3).operation_id;
    f.send({
      type: "end",
      request_id: 4,
      operation_id: "00000000000000000000000000000000",
    });
    await f.until(() => f.messages.some((m) => m.request_id === 4));
    expect(f.messages.find((m) => m.request_id === 4).result).toBe("stale");
    f.send({ type: "end", request_id: 5, operation_id: operation });
    await f.until(() => f.messages.some((m) => m.request_id === 5));
    expect(f.messages.find((m) => m.request_id === 5).result).toBe("ok");
    expect(f.session.nativeOperationId()).toBeNull();
  });

  for (const staleCommand of ["ptt_release", "input_abort"] as const) {
    itMac(`stale ${staleCommand} preserves successor input`, async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "input_abort",
        request_id: 5,
        operation_id: operation,
        utterance_id: 1,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      f.send({
        type: "ptt_press",
        request_id: 6,
        operation_id: operation,
        utterance_id: 2,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 6));
      const stale = {
        type: staleCommand,
        request_id: 7,
        operation_id: operation,
        utterance_id: 1,
        ...(staleCommand === "ptt_release" ? { final_samples: 0 } : {}),
      };
      f.send(stale);
      await f.until(() => f.messages.some((m) => m.request_id === 7));
      expect(f.messages.find((m) => m.request_id === 7).result).not.toBe("ok");
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 2,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 8,
        operation_id: operation,
        utterance_id: 2,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 8));
      expect(f.messages.find((m) => m.request_id === 8).result).toBe("ok");
      expect(f.provider.nativeCommits).toBe(1);
      expect(f.session.nativeOperationId()).toBe(operation);
    });
  }

  itMac(
    "empty release retires its lease and leaves the next utterance usable",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      f.send({
        type: "ptt_press",
        request_id: 4,
        operation_id: operation,
        utterance_id: 1,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      f.send({
        type: "ptt_release",
        request_id: 5,
        operation_id: operation,
        utterance_id: 1,
        final_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 5));
      expect(f.messages.find((m) => m.request_id === 5).result).toBe("invalid");
      expect(
        f.messages.filter((m) => m.type === "status").at(-1).input_active,
      ).toBe(false);
      f.gateway.refreshStatus("later_state");
      await f.until(() => f.messages.some((m) => m.reason === "later_state"));
      expect(
        f.messages.find((m) => m.reason === "later_state").input_active,
      ).toBe(false);
      f.send({
        type: "ptt_press",
        request_id: 6,
        operation_id: operation,
        utterance_id: 2,
        interrupted_output_id: null,
        played_samples: 0,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 6));
      expect(f.messages.find((m) => m.request_id === 6).result).toBe("ok");
      f.send({
        type: "input_audio",
        operation_id: operation,
        utterance_id: 2,
        start_sample: 0,
        pcm_base64: Buffer.alloc(960).toString("base64"),
      });
      f.send({
        type: "ptt_release",
        request_id: 7,
        operation_id: operation,
        utterance_id: 2,
        final_samples: 480,
      });
      await f.until(() => f.messages.some((m) => m.request_id === 7));
      expect(f.messages.find((m) => m.request_id === 7).result).toBe("ok");
      expect(f.provider.nativeCommits).toBe(1);
    },
  );

  itMac(
    "flushes unsupported hello and closes a half-open peer during shutdown",
    async () => {
      const f = await fixture(true);
      f.send({ type: "hello", request_id: 1, version: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 1));
      expect(f.messages.find((m) => m.request_id === 1)).toMatchObject({
        result: "invalid",
        reason: "unsupported_version",
        type: "hello_reply",
        version: 2,
        mode: "dcs",
      });
      const shutdown = f.gateway.close();
      try {
        await Promise.race([
          shutdown,
          new Promise<never>((_, reject) =>
            setTimeout(
              () =>
                reject(new Error("gateway shutdown retained rejected peer")),
              300,
            ),
          ),
        ]);
      } finally {
        f.socket.destroy();
        await shutdown;
      }
    },
  );

  itMac(
    "keeps outcomes_snapshot shape at control capacity and across End",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      const operation = f.messages.find((m) => m.request_id === 3).operation_id;
      const peer = (
        f.gateway as unknown as { attachment: { socket: net.Socket } }
      ).attachment.socket;
      const write = peer.write.bind(peer);
      vi.spyOn(peer, "write").mockImplementation(((bytes: Uint8Array) =>
        write(bytes)) as typeof peer.write);
      for (let id = 4; id <= 17; id++)
        f.send({ type: "media_ready", request_id: id, ready: true });
      await f.until(() => f.messages.some((m) => m.request_id === 17));
      f.send({ type: "outcomes", request_id: 18, operation_id: operation });
      f.send({ type: "end", request_id: 19, operation_id: operation });
      await f.until(() => f.messages.some((m) => m.request_id === 19));
      expect(f.messages.find((m) => m.request_id === 18)).toMatchObject({
        type: "outcomes_snapshot",
        operation_id: operation,
      });
      expect(f.messages.find((m) => m.request_id === 19).result).toBe("ok");
    },
  );

  itMac(
    "bounds pending second-client rejections and drains them on shutdown",
    async () => {
      const f = await fixture();
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.type === "status"));
      const extras = Array.from({ length: 12 }, () =>
        net.connect(connection(f.gateway)),
      );
      for (const peer of extras) {
        peer.on("error", () => {});
        cleanup.push(async () => {
          peer.destroy();
        });
      }
      await Promise.all(
        extras.map(
          (peer) =>
            new Promise<void>((resolve) => peer.once("connect", resolve)),
        ),
      );
      await new Promise((resolve) => setTimeout(resolve, 50));
      expect(
        extras.filter((peer) => peer.destroyed).length,
      ).toBeGreaterThanOrEqual(8);
      f.send({ type: "media_ready", request_id: 2, ready: true });
      await f.until(() => f.messages.some((m) => m.request_id === 2));
      expect(f.messages.find((m) => m.request_id === 2).result).toBe("ok");
      const shutdown = f.gateway.close();
      try {
        await Promise.race([
          shutdown,
          new Promise<never>((_, reject) =>
            setTimeout(
              () => reject(new Error("gateway retained pending busy clients")),
              300,
            ),
          ),
        ]);
      } finally {
        for (const peer of extras) peer.destroy();
        await shutdown;
      }
    },
  );

  itMac(
    "reports General applicability from immutable gateway mode",
    async () => {
      const f = await fixture(false, "general", false);
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.type === "status"));
      expect(f.messages[0]).toMatchObject({
        type: "hello_reply",
        version: 2,
        mode: "general",
        result: "ok",
      });
      expect(f.messages.find((m) => m.type === "status")).toMatchObject({
        mode: "general",
        core: "not_applicable",
      });
    },
  );

  itMac("DCS Core unavailability does not block voice Start", async () => {
    const f = await fixture(false, "dcs", false);
    f.send({ type: "hello", request_id: 1, version: 2 });
    f.send({ type: "media_ready", request_id: 2, ready: true });
    f.send({ type: "start", request_id: 3 });
    await f.until(() =>
      f.messages.some((m) => m.request_id === 3 && m.result === "ok"),
    );
    expect(
      f.messages
        .filter((m) => m.type === "status")
        .every((m) => m.mode === "dcs" && m.core === "unavailable"),
    ).toBe(true);
    expect(f.provider.configuration).not.toBeNull();
  });

  const trainingFailures = [
    "TRAINING_ROLE_VOICE_UNAVAILABLE",
    "TRAINING_INSTRUCTOR_UNAVAILABLE",
    "TRAINING_DIRECTOR_UNAVAILABLE",
    "TRAINING_TRANSCRIPTION_UNAVAILABLE",
    "TRAINING_RESPONSE_INVALID",
  ];

  itMac.each(trainingFailures)(
    "projects the public startup failure %s without changing the wire shape",
    async (error) => {
      const f = await fixture(false, "training");
      const failedStatus = { state: "idle", error };
      vi.spyOn(f.provider, "getStatus").mockReturnValue(failedStatus);
      vi.spyOn(f.provider, "connect").mockRejectedValue(
        new Error("private detail"),
      );
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      expect(f.messages.find((m) => m.request_id === 3)).toMatchObject({
        result: "not_ready",
        operation_id: null,
        reason: error,
      });
      await f.until(() =>
        f.messages.some((m) => m.type === "status" && m.reason === error),
      );
      expect(f.session.nativeOperationId()).toBeNull();
    },
  );

  itMac(
    "retains the public runtime cause across generic refreshes without leaking arbitrary errors",
    async () => {
      const f = await fixture(false, "training");
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      expect(f.messages.find((m) => m.request_id === 3).result).toBe("ok");
      const originalStatus = f.provider.getStatus.bind(f.provider);
      let error = "TRAINING_ROLE_VOICE_UNAVAILABLE";
      vi.spyOn(f.provider, "getStatus").mockImplementation(() => ({
        ...originalStatus(),
        error,
      }));
      f.gateway.refreshStatus("provider_unavailable");
      await f.until(() =>
        f.messages.some(
          (m) =>
            m.type === "status" &&
            m.provider === "ready" &&
            m.reason === "provider_unavailable",
        ),
      );
      f.provider.fail();
      await f.until(() => f.messages.some((m) => m.reason === error));
      for (const reason of [
        "provider_unavailable",
        "PROVIDER_LOST",
        "provider_changed",
      ]) {
        const before = f.messages.length;
        f.gateway.refreshStatus(reason);
        await f.until(() => f.messages.length > before);
        expect(f.messages.at(-1)).toMatchObject({
          provider: "unavailable",
          reason: error,
        });
      }
      error = "secret credential detail";
      f.gateway.refreshStatus("provider_unavailable");
      await f.until(() => f.messages.at(-1)?.reason === "provider_unavailable");
      expect(JSON.stringify(f.messages)).not.toContain(error);
    },
  );

  itMac.each(["training", "general", "dcs"] as const)(
    "does not replace successful Start, normal End, or media failures in %s",
    async (mode) => {
      const f = await fixture(false, mode);
      const originalStatus = f.provider.getStatus.bind(f.provider);
      vi.spyOn(f.provider, "getStatus").mockImplementation(() => ({
        ...originalStatus(),
        error: "TRAINING_ROLE_VOICE_UNAVAILABLE",
      }));
      f.send({ type: "hello", request_id: 1, version: 2 });
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() => f.messages.some((m) => m.request_id === 3));
      const start = f.messages.find((m) => m.request_id === 3);
      expect(start).toMatchObject({
        result: "ok",
        reason: "operation_started",
      });
      f.send({ type: "end", request_id: 4, operation_id: start.operation_id });
      await f.until(() => f.messages.some((m) => m.request_id === 4));
      expect(f.messages.find((m) => m.request_id === 4)).toMatchObject({
        result: "ok",
        reason: "operation_ended",
      });
      f.gateway.refreshStatus("READINESS_LOST");
      await f.until(() => f.messages.at(-1)?.reason === "READINESS_LOST");
      if (mode !== "training") {
        f.gateway.refreshStatus("provider_unavailable");
        await f.until(
          () => f.messages.at(-1)?.reason === "provider_unavailable",
        );
      }
    },
  );

  itMac(
    "forwards admitted Training roles through the private socket",
    async () => {
      const f = await fixture(false, "training");
      f.send({ type: "hello", request_id: 1, version: 2 });
      await f.until(() => f.messages.some((m) => m.type === "status"));
      f.send({ type: "media_ready", request_id: 2, ready: true });
      f.send({ type: "start", request_id: 3 });
      await f.until(() =>
        f.messages.some((m) => m.type === "reply" && m.request_id === 3),
      );
      const op = f.session.nativeOperationId()!;
      expect(f.session.nativePress(op, 1)).toBe(true);
      expect(f.session.nativeInput(op, 1, 0, Buffer.alloc(960))).toBe(true);
      expect(f.session.nativeRelease(op, 1, 480)).toBe(true);
      expect(f.provider.emitNativeResponse(op, "role-response")).toBe(true);
      expect(
        f.provider.emitNativeTranscript(
          op,
          "role-response",
          "rio",
          "Cleared",
          true,
          "tower",
        ),
      ).toBe(true);
      await f.until(() => f.messages.some((m) => m.type === "transcript"));
      expect(f.messages.find((m) => m.type === "transcript")).toMatchObject({
        speaker: "rio",
        role: "tower",
        text: "Cleared",
      });
    },
  );
});
