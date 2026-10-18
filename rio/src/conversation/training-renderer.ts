import { spawn } from "node:child_process";
import { mkdtemp, readFile, rm, stat } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const MAX_PCM = 2_880_000;
/** The container is untrusted even when produced by a local speech service. */
export function trainingPcm(wav: Buffer): Buffer {
  if (
    wav.length < 44 ||
    wav.length > MAX_PCM + 65_536 ||
    wav.toString("ascii", 0, 4) !== "RIFF" ||
    wav.readUInt32LE(4) + 8 !== wav.length ||
    wav.toString("ascii", 8, 12) !== "WAVE"
  )
    throw new Error("TRAINING_RENDER_FORMAT");
  let valid = false;
  let pcm: Buffer | null = null;
  let offset = 12;
  for (; offset + 8 <= wav.length; ) {
    const name = wav.toString("ascii", offset, offset + 4);
    const size = wav.readUInt32LE(offset + 4);
    const start = offset + 8;
    if (start + size > wav.length) throw new Error("TRAINING_RENDER_FORMAT");
    if (name === "fmt ") {
      if (
        valid ||
        size < 16 ||
        wav.readUInt16LE(start) !== 1 ||
        wav.readUInt16LE(start + 2) !== 1 ||
        wav.readUInt32LE(start + 4) !== 24000 ||
        wav.readUInt32LE(start + 8) !== 48000 ||
        wav.readUInt16LE(start + 12) !== 2 ||
        wav.readUInt16LE(start + 14) !== 16
      )
        throw new Error("TRAINING_RENDER_FORMAT");
      valid = true;
    }
    if (name === "data") {
      if (pcm || !size || size % 2 || size > MAX_PCM)
        throw new Error("TRAINING_RENDER_FORMAT");
      pcm = wav.subarray(start, start + size);
    }
    offset = start + size + (size % 2);
    if (offset > wav.length) throw new Error("TRAINING_RENDER_FORMAT");
  }
  if (!valid || !pcm || offset !== wav.length)
    throw new Error("TRAINING_RENDER_FORMAT");
  return Buffer.from(pcm);
}

export type TrainingRenderer = (
  text: string,
  slow: boolean,
  signal: AbortSignal,
) => Promise<Buffer>;
export const renderTraining: TrainingRenderer = async (text, slow, signal) => {
  if (
    process.platform !== "darwin" ||
    !text.trim() ||
    text.length > 4096 ||
    signal.aborted
  )
    throw new Error("TRAINING_RENDER_UNAVAILABLE");
  // say interprets [[...]] even on stdin. Remove the delimiter characters as data.
  const literal = [...text]
    .map((c) =>
      c === "[" || c === "]" || c.charCodeAt(0) < 32 || c.charCodeAt(0) === 127
        ? " "
        : c,
    )
    .join("");
  const directory = await mkdtemp(join(tmpdir(), "kiki-training-"));
  const path = join(directory, "speech.wav");
  try {
    await new Promise<void>((resolve, reject) => {
      const child = spawn(
        "/usr/bin/say",
        [
          "-v",
          "Samantha",
          "-r",
          slow ? "120" : "180",
          "-o",
          path,
          "--file-format=WAVE",
          "--data-format=LEI16@24000",
          "--channels=1",
          "-f",
          "-",
        ],
        { stdio: ["pipe", "ignore", "ignore"] },
      );
      let failure = false;
      const stop = () => {
        failure = true;
        child.kill("SIGKILL");
      };
      signal.addEventListener("abort", stop, { once: true });
      const timer = setTimeout(stop, 10_000);
      const sizeTimer = setInterval(() => {
        void stat(path).then(
          (s) => {
            if (s.size > MAX_PCM + 65_536) stop();
          },
          () => {},
        );
      }, 50);
      child.once("error", () => {
        failure = true;
      });
      child.once("close", (code) => {
        clearTimeout(timer);
        clearInterval(sizeTimer);
        signal.removeEventListener("abort", stop);
        if (failure || signal.aborted || code !== 0)
          reject(new Error("TRAINING_RENDER_FAILED"));
        else resolve();
      });
      child.stdin.on("error", () => {
        failure = true;
      });
      if (signal.aborted) stop();
      else child.stdin.end(literal);
    });
    if (signal.aborted) throw new Error("TRAINING_RENDER_CANCELLED");
    if ((await stat(path)).size > MAX_PCM + 65_536)
      throw new Error("TRAINING_RENDER_FORMAT");
    return trainingPcm(await readFile(path));
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
};
