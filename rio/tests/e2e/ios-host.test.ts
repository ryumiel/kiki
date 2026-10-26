import assert from "node:assert/strict";
import { mkdtempSync, readdirSync, readFileSync, rmSync } from "node:fs";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import { expect, it, vi } from "vitest";
import { startIOSHost } from "../sim/ios-host";

it.each([
  [undefined, false],
  ["capture", false],
  ["playback", false],
  ["capture", true],
  ["playback", true],
] as const)("simulator fixture host fault=%s coalesced=%s cleans up", async (fault, coalesced) => {
  const observations: Record<string, unknown>[] = [];
  const host = await startIOSHost((event) => observations.push(event), fault);
  const socket = net.connect({ host: "127.0.0.1", port: host.port });
  const messages: Record<string, unknown>[] = [];
  let partial = "";
  socket.on("data", (bytes) => {
    partial += bytes.toString();
    while (partial.includes("\n")) {
      const index = partial.indexOf("\n");
      messages.push(JSON.parse(partial.slice(0, index)));
      partial = partial.slice(index + 1);
    }
  });
  const send = (message: unknown) =>
    socket.write(`${JSON.stringify(message)}\n`);
  const until = async (predicate: () => boolean) => {
    for (let i = 0; i < 200; i++) {
      if (predicate()) return;
      await new Promise((resolve) => setTimeout(resolve, 5));
    }
    throw new Error(
      JSON.stringify({
        messages: messages
          .slice(-20)
          .map(({ type, request_id, result, reason }) => ({
            type,
            request_id,
            result,
            reason,
          })),
        observations,
      }),
    );
  };
  try {
    const fixtures = JSON.parse(
      readFileSync(
        path.resolve(
          __dirname,
          "../../../contracts/fixtures/native-client.json",
        ),
        "utf8",
      ),
    );
    send(
      fixtures.find(
        (fixture: { name: string }) => fixture.name === "client hello",
      ).message,
    );
    await until(() =>
      messages.some((m) => m.type === "hello_reply" && m.request_id === 1),
    );
    expect(
      messages.find((m) => m.type === "hello_reply" && m.request_id === 1)
        ?.result,
    ).toBe("ok");
    send({ type: "media_ready", request_id: 2, ready: true });
    await until(() => messages.some((m) => m.request_id === 2));
    expect(messages.find((m) => m.request_id === 2)?.result).toBe("ok");
    send({ type: "start", request_id: 3 });
    await until(() => messages.some((m) => m.request_id === 3));
    const started = messages.find((m) => m.request_id === 3);
    assert(started);
    expect(started.result).toBe("ok");
    const operation_id = started.operation_id;
    expect(operation_id).toBeTruthy();
    expect(messages.some((m) => m.type === "output_audio")).toBe(false);
    send({
      type: "ptt_press",
      request_id: 4,
      operation_id,
      utterance_id: 1,
      interrupted_output_id: null,
      played_samples: 0,
    });
    await until(() => messages.some((m) => m.request_id === 4));
    expect(messages.find((m) => m.request_id === 4)?.result).toBe("ok");
    // Signed PCM boundaries plus zero: exact aggregate, without speech fixtures.
    const signal = Buffer.alloc(960);
    for (let i = 0; i < 480; i++)
      signal.writeInt16LE([-32768, 0, 32767][i % 3], i * 2);
    const sumSquares = 160 * (32768 ** 2 + 32767 ** 2);
    const input = {
      type: "input_audio",
      operation_id,
      utterance_id: 1,
      start_sample: 0,
      pcm_base64: signal.toString("base64"),
    };
    const release = {
      type: "ptt_release",
      request_id: 5,
      operation_id,
      utterance_id: 1,
      final_samples: 480,
    };
    if (fault === "capture" && coalesced)
      socket.write(`${JSON.stringify(input)}\n${JSON.stringify(release)}\n`);
    else send(input);
    if (fault === "capture") {
      await until(() =>
        observations.some((event) => event.event === "fault_closed"),
      );
      expect(observations).toContainEqual(
        expect.objectContaining({
          event: "fault_capture",
          samples: 480,
          energy: {
            samples: 480,
            peak: 32768,
            nonzero_samples: 320,
            sum_squares: sumSquares,
            rms: Math.sqrt(sumSquares / 480),
          },
        }),
      );
      expect(
        observations.some(
          (event) =>
            event.event === "commit" || event.event === "fixture_output",
        ),
      ).toBe(false);
    } else {
      if (!fault)
        send({
          ...input,
          start_sample: 480,
          pcm_base64: Buffer.alloc(960).toString("base64"),
        });
      const firstSamples = fault ? 480 : 960;
      send({ ...release, final_samples: firstSamples });
      await until(() => messages.some((m) => m.type === "output_done"));
      const done = messages.find((m) => m.type === "output_done");
      assert(done);
      expect(done.final_samples).toBe(24000);
      expect(observations).toContainEqual(
        expect.objectContaining({
          event: "commit",
          samples: firstSamples,
          energy: {
            samples: firstSamples,
            peak: 32768,
            nonzero_samples: 320,
            sum_squares: sumSquares,
            rms: Math.sqrt(sumSquares / firstSamples),
          },
        }),
      );
      expect(observations).toContainEqual(
        expect.objectContaining({
          event: "fixture_output",
          admitted: true,
          generation_done: true,
          done: true,
        }),
      );
      const report = {
        type: "playback",
        operation_id,
        output_id: done.output_id,
        played_samples: fault === "playback" ? 480 : done.final_samples,
        state: fault === "playback" ? "playing" : "complete",
      };
      if (fault === "playback" && coalesced)
        socket.write(
          `${JSON.stringify(report)}\n${JSON.stringify({ ...report, played_samples: 24000, state: "complete" })}\n`,
        );
      else send(report);
      if (fault === "playback") {
        await until(() =>
          observations.some((event) => event.event === "fault_closed"),
        );
        expect(observations).toContainEqual(
          expect.objectContaining({
            event: "fault_playback",
            played_samples: 480,
          }),
        );
        expect(
          observations.some(
            (event) => event.event === "playback" && event.state === "complete",
          ),
        ).toBe(false);
      } else {
        await until(() => observations.some((e) => e.event === "playback"));
        expect(observations).toContainEqual(
          expect.objectContaining({
            event: "playback",
            accepted: true,
            state: "complete",
            played_samples: 24000,
          }),
        );
        // Exact playback must retire the response so the same operation can speak again.
        send({
          type: "ptt_press",
          request_id: 6,
          operation_id,
          utterance_id: 2,
          interrupted_output_id: null,
          played_samples: 0,
        });
        await until(() => messages.some((m) => m.request_id === 6));
        expect(messages.find((m) => m.request_id === 6)?.result).toBe("ok");
        send({
          ...input,
          utterance_id: 2,
          pcm_base64: Buffer.alloc(960).toString("base64"),
        });
        send({ ...release, request_id: 7, utterance_id: 2 });
        await until(() =>
          messages.some((m) => m.type === "output_done" && m.output_id === 2),
        );
        expect(
          observations.filter((event) => event.event === "commit"),
        ).toHaveLength(2);
        expect(
          observations.filter((event) => event.event === "commit")[1],
        ).toMatchObject({
          samples: 480,
          energy: {
            samples: 480,
            peak: 0,
            nonzero_samples: 0,
            sum_squares: 0,
            rms: 0,
          },
        });
        send({ ...report, output_id: 2 });
        await until(
          () =>
            observations.filter(
              (event) =>
                event.event === "playback" &&
                event.state === "complete" &&
                event.accepted === true,
            ).length === 2,
        );
        // Explicit input retirement discards energy before the next utterance.
        send({
          type: "ptt_press",
          request_id: 8,
          operation_id,
          utterance_id: 3,
          interrupted_output_id: null,
          played_samples: 0,
        });
        await until(() => messages.some((m) => m.request_id === 8));
        expect(messages.find((m) => m.request_id === 8)?.result).toBe("ok");
        send({ ...input, utterance_id: 3 });
        send({
          type: "input_abort",
          request_id: 9,
          operation_id,
          utterance_id: 3,
        });
        await until(() => messages.some((m) => m.request_id === 9));
        expect(messages.find((m) => m.request_id === 9)?.result).toBe("ok");
        expect(observations).toContainEqual(
          expect.objectContaining({
            event: "input_discarded",
            samples: 480,
            energy: {
              samples: 480,
              peak: 32768,
              nonzero_samples: 320,
              sum_squares: sumSquares,
              rms: Math.sqrt(sumSquares / 480),
            },
          }),
        );
        send({
          type: "ptt_press",
          request_id: 10,
          operation_id,
          utterance_id: 4,
          interrupted_output_id: null,
          played_samples: 0,
        });
        await until(() => messages.some((m) => m.request_id === 10));
        expect(messages.find((m) => m.request_id === 10)?.result).toBe("ok");
        send({
          ...input,
          utterance_id: 4,
          pcm_base64: Buffer.alloc(960).toString("base64"),
        });
        send({ ...release, request_id: 11, utterance_id: 4 });
        await until(() =>
          messages.some((m) => m.type === "output_done" && m.output_id === 3),
        );
        expect(
          observations.filter((event) => event.event === "commit")[2],
        ).toMatchObject({
          samples: 480,
          energy: {
            samples: 480,
            peak: 0,
            nonzero_samples: 0,
            sum_squares: 0,
            rms: 0,
          },
        });
        send({ ...report, output_id: 3 });
        await until(
          () =>
            observations.filter(
              (event) =>
                event.event === "playback" &&
                event.state === "complete" &&
                event.accepted === true,
            ).length === 3,
        );
        send({ type: "end", request_id: 12, operation_id });
        await until(() => messages.some((m) => m.request_id === 12));
        expect(messages.find((m) => m.request_id === 12)?.result).toBe("ok");
      }
    }
  } finally {
    socket.destroy();
    await host.close();
  }
  await new Promise<void>((resolve, reject) => {
    const retired = net.connect({ host: "127.0.0.1", port: host.port });
    retired.once("connect", () => {
      retired.destroy();
      reject(new Error("test-owned listener survived cleanup"));
    });
    retired.once("error", (error: NodeJS.ErrnoException) => {
      try {
        expect(error.code).toBe("ECONNREFUSED");
        resolve();
      } catch (failure) {
        reject(failure);
      }
    });
  });
});

it("uses the platform temporary directory and removes only its owned root", async () => {
  const root = mkdtempSync(path.join(tmpdir(), "kiki-ios-temp-test-"));
  let host: Awaited<ReturnType<typeof startIOSHost>> | undefined;
  try {
    for (const name of ["TMPDIR", "TMP", "TEMP"]) vi.stubEnv(name, root);
    host = await startIOSHost(() => {});
    expect(readdirSync(root)).toEqual([
      expect.stringMatching(/^kiki-ios-host-/),
    ]);
    await host.close();
    expect(readdirSync(root)).toEqual([]);
  } finally {
    await host?.close();
    vi.unstubAllEnvs();
    rmSync(root, { recursive: true, force: true });
  }
});

it("keeps default loopback despite inherited LAN settings", async () => {
  vi.stubEnv("RIO_REMOTE_LISTEN", "192.0.2.10:7203");
  vi.stubEnv("RIO_REMOTE_ALLOW_LAN", "1");
  let host: Awaited<ReturnType<typeof startIOSHost>> | undefined;
  try {
    host = await startIOSHost(() => {});
    expect(host.endpoint).toBe(`tcp://127.0.0.1:${host.port}`);
  } finally {
    await host?.close();
    vi.unstubAllEnvs();
  }
});

it.each([
  [{ RIO_REMOTE_LISTEN: "192.0.2.10:7203" }, /ALLOW_LAN/],
  [
    { RIO_REMOTE_LISTEN: "0.0.0.0:7203", RIO_REMOTE_ALLOW_LAN: "1" },
    /wildcard/,
  ],
  [
    { RIO_REMOTE_LISTEN: "localhost:7203", RIO_REMOTE_ALLOW_LAN: "1" },
    /numeric/,
  ],
  [{ RIO_REMOTE_ALLOW_LAN: "1" }, /RIO_REMOTE_LISTEN/],
] as const)("rejects explicit invalid bind before allocating resources: %j", async (env, reason) => {
  const root = mkdtempSync(path.join(tmpdir(), "kiki-ios-bind-test-"));
  let host: Awaited<ReturnType<typeof startIOSHost>> | undefined;
  try {
    for (const name of ["TMPDIR", "TMP", "TEMP"]) vi.stubEnv(name, root);
    let failure: unknown;
    try {
      host = await startIOSHost(() => {}, undefined, env);
    } catch (error) {
      failure = error;
    }
    expect(String(failure)).toMatch(reason);
    expect(readdirSync(root)).toEqual([]);
  } finally {
    await host?.close();
    vi.unstubAllEnvs();
    rmSync(root, { recursive: true, force: true });
  }
});

it("admits an explicitly configured numeric TCP endpoint and cleans up", async () => {
  const probe = net.createServer();
  await new Promise<void>((resolve) => probe.listen(0, "127.0.0.1", resolve));
  const selected = (probe.address() as net.AddressInfo).port;
  await new Promise<void>((resolve) => probe.close(() => resolve()));
  const host = await startIOSHost(() => {}, undefined, {
    RIO_REMOTE_LISTEN: `127.0.0.1:${selected}`,
    RIO_REMOTE_ALLOW_LAN: "1",
  });
  const socket = net.connect({ host: "127.0.0.1", port: selected });
  try {
    expect(host.endpoint).toBe(`tcp://127.0.0.1:${selected}`);
    expect(host.port).toBe(selected);
    await new Promise<void>((resolve, reject) => {
      socket.once("connect", resolve);
      socket.once("error", reject);
    });
  } finally {
    socket.destroy();
    await host.close();
  }
});
