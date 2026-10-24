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
    const input = {
      type: "input_audio",
      operation_id,
      utterance_id: 1,
      start_sample: 0,
      pcm_base64: Buffer.alloc(960).toString("base64"),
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
        expect.objectContaining({ event: "fault_capture", samples: 480 }),
      );
      expect(
        observations.some(
          (event) =>
            event.event === "commit" || event.event === "fixture_output",
        ),
      ).toBe(false);
    } else {
      send(release);
      await until(() => messages.some((m) => m.type === "output_done"));
      const done = messages.find((m) => m.type === "output_done");
      assert(done);
      expect(done.final_samples).toBe(24000);
      expect(observations).toContainEqual(
        expect.objectContaining({ event: "commit", samples: 480 }),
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
        send({ ...input, utterance_id: 2 });
        send({ ...release, request_id: 7, utterance_id: 2 });
        await until(() =>
          messages.some((m) => m.type === "output_done" && m.output_id === 2),
        );
        expect(
          observations.filter((event) => event.event === "commit"),
        ).toHaveLength(2);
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
        send({ type: "end", request_id: 8, operation_id });
        await until(() => messages.some((m) => m.request_id === 8));
        expect(messages.find((m) => m.request_id === 8)?.result).toBe("ok");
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
