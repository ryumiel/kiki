import { expect, it } from "vitest";
import { PcmOutput } from "./pcm-output";

it("retains partial PCM chunks, flushes final audio and drops interrupted remainder", () => {
  const frames: Array<{ bytes: Buffer; final: boolean }> = [];
  const output = new PcmOutput((bytes, final) => frames.push({ bytes, final }));
  output.append(Buffer.alloc(500, 1));
  expect(frames).toHaveLength(0);
  output.append(Buffer.alloc(500, 2));
  expect(frames[0].bytes.length).toBe(960);
  output.finish();
  expect(frames[1]).toEqual({ bytes: Buffer.alloc(40, 2), final: true });
  output.append(Buffer.alloc(50, 3));
  output.reset();
  output.finish();
  expect(frames[2]).toEqual({ bytes: Buffer.alloc(0), final: true });
});
