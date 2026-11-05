import { expect, it } from "vitest";
import { type PcmDeliverySink, PcmOutput } from "./pcm-output";

it("keeps remainders and terminals scoped to their requests", () => {
  const events: unknown[] = [];
  const sink: PcmDeliverySink = {
    begin: (token) => {
      events.push(["begin", token]);
      return true;
    },
    data: (token, bytes) => events.push(["data", token, bytes.length]),
    final: (token) => events.push(["final", token]),
    abort: (token, reason) => events.push(["abort", token, reason]),
  };
  const output = new PcmOutput(sink);
  output.request("1");
  output.append("1", Buffer.alloc(1000));
  output.finish("1");
  output.generationDone("1", "completed");
  output.request("2");
  output.request("1");
  output.append("1", Buffer.alloc(960));
  output.finish("1");
  output.append("2", Buffer.alloc(20));
  output.generationDone("2", "completed");
  output.request("3");
  output.generationDone("2", "interrupted");
  output.generationDone("3", "completed");
  expect(events).toEqual([
    ["begin", "1"],
    ["data", "1", 960],
    ["data", "1", 40],
    ["final", "1"],
    ["begin", "2"],
    ["abort", "2", "incomplete"],
    ["begin", "3"],
    ["final", "3"],
  ]);
});

it("never remaps a request that was not admitted", () => {
  const events: string[] = [];
  const output = new PcmOutput({
    begin: () => false,
    data: () => events.push("data"),
    final: () => events.push("final"),
    abort: () => events.push("abort"),
  });
  output.request("1");
  output.append("1", Buffer.alloc(960));
  output.finish("1");
  output.generationDone("1", "completed");
  expect(events).toEqual([]);
});
