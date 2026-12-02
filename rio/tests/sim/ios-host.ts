/** Interactive iOS media proof: production Rio TCP/session, fixture provider.
 * No speech recognition, cloud provider, Core, or General/Fallon qualification.
 */
import assert from "node:assert/strict";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { DeterministicProvider } from "../../src/conversation/deterministic";
import { ConversationSession } from "../../src/conversation/session";
import { NativeGateway } from "../../src/transport/native-gateway";
import {
  type ClientEndpoint,
  selectClientEndpoint,
} from "../../src/transport/remote-endpoint";

type Observation = Record<string, unknown>;
export async function startIOSHost(
  observe: (event: Observation) => void,
  fault?: "capture" | "playback",
  remoteEnv?: NodeJS.ProcessEnv,
) {
  // Only an explicit caller/CLI opt-in consumes remote settings. Validate before
  // creating a temporary root, provider or listener, using the production owner.
  if (remoteEnv && remoteEnv.RIO_REMOTE_LISTEN === undefined)
    throw new Error("LAN fixture requires explicit RIO_REMOTE_LISTEN");
  const binding: ClientEndpoint = remoteEnv
    ? selectClientEndpoint("kiki_frontend", {
        RIO_CLIENT_TRANSPORT: "tcp",
        RIO_REMOTE_LISTEN: remoteEnv.RIO_REMOTE_LISTEN,
        RIO_REMOTE_ALLOW_LAN: remoteEnv.RIO_REMOTE_ALLOW_LAN,
      })
    : { transport: "tcp", host: "127.0.0.1", port: 0, allowLan: false };
  const root = mkdtempSync(join(tmpdir(), "kiki-ios-host-"));
  const provider = new DeterministicProvider(true);
  // Only aggregate admitted signed PCM16 samples; no additional PCM retention.
  const emptyEnergy = () => ({
    samples: 0,
    peak: 0,
    nonzero_samples: 0,
    sum_squares: 0,
  });
  let energy = emptyEnergy();
  const energySnapshot = () => ({
    ...energy,
    rms: energy.samples ? Math.sqrt(energy.sum_squares / energy.samples) : 0,
  });
  const resetEnergy = () => {
    energy = emptyEnergy();
  };
  let gateway!: NativeGateway;
  const session = new ConversationSession(
    {
      sendToolRequest: async () => {
        throw new Error("General attempted DCS dispatch");
      },
    },
    {
      nativeTranscript: (...args) => gateway.nativeTranscript(...args),
      nativeAudio: (...args) => gateway.nativeAudio(...args),
      nativeOutputDone: (...args) => gateway.nativeOutputDone(...args),
      nativeInputAborted: (...args) => {
        observe({
          event: "input_aborted",
          operation: args[0],
          reason: args[2],
        });
        gateway.nativeInputAborted(...args);
      },
      nativeOutputAborted: (...args) => {
        observe({
          event: "output_aborted",
          operation: args[0],
          reason: args[2],
        });
        gateway.nativeOutputAborted(...args);
      },
      nativeOperationEnded: (...args) => {
        resetEnergy();
        observe({
          event: "operation_ended",
          operation: args[0],
          reason: args[1],
        });
        gateway.nativeOperationEnded(...args);
      },
      health: () => gateway.refreshStatus("provider_changed"),
    },
    10_000,
    "general",
  );
  let closeWork: Promise<void> | undefined;
  const close = () => {
    closeWork ??= (async () => {
      try {
        await gateway.close();
      } finally {
        try {
          await session.close();
        } finally {
          rmSync(root, { recursive: true, force: true });
        }
      }
    })();
    return closeWork;
  };
  let faultTriggered = false;
  const lose = (event: Observation) => {
    if (faultTriggered) return;
    faultTriggered = true;
    observe(event);
    // close() enters gateway.close() synchronously: it revokes the attachment
    // before Decoder.push can admit another line from this same TCP chunk.
    // Session/provider disposal still settles asynchronously through closeWork.
    void close().then(
      () => observe({ event: "fault_closed", fault }),
      (error) => {
        observe({ event: "fault_failed", fault, error: String(error) });
        process.exitCode = 1;
      },
    );
  };
  const append = provider.appendNativeInput.bind(provider);
  provider.appendNativeInput = (audio) => {
    append(audio);
    for (let offset = 0; offset < audio.length; offset += 2) {
      const sample = audio.readInt16LE(offset);
      energy.samples++;
      energy.peak = Math.max(energy.peak, Math.abs(sample));
      energy.nonzero_samples += Number(sample !== 0);
      energy.sum_squares += sample * sample;
    }
    if (fault === "capture")
      lose({
        event: "fault_capture",
        operation: session.nativeOperationId(),
        samples: audio.length / 2,
        energy: energySnapshot(),
      });
  };
  const discard = provider.discardNativeInput.bind(provider);
  provider.discardNativeInput = () => {
    const discarded = energySnapshot();
    discard();
    resetEnergy();
    if (discarded.samples > 0)
      observe({
        event: "input_discarded",
        operation: session.nativeOperationId(),
        samples: discarded.samples,
        energy: discarded,
      });
  };
  const commit = provider.commitNativeInput.bind(provider);
  provider.commitNativeInput = (turn) => {
    const samples = provider.nativeInput.reduce(
      (sum, frame) => sum + frame.length / 2,
      0,
    );
    const committed = energySnapshot();
    commit(turn);
    resetEnergy();
    observe({
      event: "commit",
      operation: turn?.operationId,
      samples,
      energy: committed,
    });
    if (!turn) return;
    // Run after the session has retired its input and recorded the committed turn.
    queueMicrotask(() => {
      const response = `simulator-${provider.nativeCommits}`;
      if (!provider.emitNativeResponse(turn.operationId, response)) return;
      provider.emitNativeTranscript(
        turn.operationId,
        response,
        "rio",
        "Deterministic fixture tone. No speech recognition or cloud provider.",
        true,
      );
      const pcm = Buffer.alloc(48_000);
      for (let i = 0; i < 24_000; i++)
        pcm.writeInt16LE(
          Math.round(3000 * Math.sin((2 * Math.PI * 440 * i) / 24_000)),
          i * 2,
        );
      const admitted = provider.emitNativeAudio(
        turn.operationId,
        response,
        response,
        0,
        0,
        pcm,
      );
      const generationDone = provider.emitNativeGenerationDone(
        turn.operationId,
        response,
        { itemId: response, contentIndex: 0, finalSamples: 24_000 },
      );
      const done = provider.emitNativeOutputDone(
        turn.operationId,
        response,
        24_000,
      );
      observe({
        event: "fixture_output",
        operation: turn.operationId,
        samples: 24_000,
        admitted,
        generation_done: generationDone,
        done,
      });
    });
  };
  const playback = session.nativePlayback.bind(session);
  session.nativePlayback = (...args) => {
    const accepted = playback(...args);
    observe({
      event: "playback",
      operation: args[0],
      output: args[1],
      played_samples: args[2],
      state: args[3],
      accepted,
    });
    if (
      fault === "playback" &&
      accepted &&
      args[3] === "playing" &&
      args[2] > 0 &&
      args[2] < 24_000
    )
      lose({
        event: "fault_playback",
        operation: args[0],
        played_samples: args[2],
      });
    return accepted;
  };
  gateway = new NativeGateway(
    root,
    session,
    provider,
    () => false,
    "general",
    binding,
  );
  try {
    await gateway.listen();
  } catch (error) {
    await session.close();
    rmSync(root, { recursive: true, force: true });
    throw error;
  }
  const address = gateway.address;
  assert(address, "fixture Host requires its TCP listener");
  return {
    port: address.port,
    endpoint: `tcp://${address.family === "IPv6" ? `[${address.address}]` : address.address}:${address.port}`,
    close,
  };
}

export function runIOSHostCLI(flags: string[]) {
  void (async () => {
    if (
      new Set(flags).size !== flags.length ||
      flags.some(
        (flag) =>
          !["--lan", "--lose-capture", "--lose-playback"].includes(flag),
      ) ||
      (flags.includes("--lose-capture") && flags.includes("--lose-playback"))
    )
      throw new Error(
        "usage: test:ios-host [--lan] [--lose-capture|--lose-playback]",
      );
    const fault = flags.includes("--lose-capture")
      ? "capture"
      : flags.includes("--lose-playback")
        ? "playback"
        : undefined;
    const host = await startIOSHost(
      (event) => console.log(JSON.stringify(event)),
      fault,
      flags.includes("--lan") ? process.env : undefined,
    );
    console.log(
      JSON.stringify({
        event: "ready",
        endpoint: host.endpoint,
        mode: "general",
        fault: fault ?? null,
        stimulus:
          "deterministic one-second tone after PTT commit; no ASR/cloud",
      }),
    );
    let closing = false;
    const close = () => {
      if (closing) return;
      closing = true;
      void host.close().then(
        () => console.log(JSON.stringify({ event: "closed" })),
        (error) => {
          console.error(error);
          process.exitCode = 1;
        },
      );
    };
    process.once("SIGINT", close);
    process.once("SIGTERM", close);
  })().catch((error) => {
    console.error(error);
    process.exitCode = 1;
  });
}

if (require.main === module) runIOSHostCLI(process.argv.slice(2));
