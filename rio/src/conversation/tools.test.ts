import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import Ajv from "ajv";
import { describe, expect, it, vi } from "vitest";
import { JESTER_INTENTS } from "../contracts/index";
import {
  CONVERSATION_TOOLS,
  dispatchProposal,
  validateProposal,
} from "./tools";

const fixed = [
  "JESTER.LANTIRN_AUTO_DESIGNATE_ON",
  "JESTER.LANTIRN_AUTO_DESIGNATE_OFF",
  "JESTER.PAUSE",
  "JESTER.RESUME",
  "JESTER.LANTIRN_STOP_TRACKING",
];
const indexed = ["JESTER.LANTIRN_TRACK_UNIT", "JESTER.LANTIRN_TRACK_ZONE"];
const proposal = (args: unknown) => ({
  callId: "jester-test",
  name: "execute_jester",
  arguments: args,
});

describe("Jester conversation tools", () => {
  it("advertises the generated Jester catalog", () => {
    expect(
      CONVERSATION_TOOLS.find((tool) => tool.name === "execute_jester")
        ?.parameters.properties.intent,
    ).toEqual({ type: "string", enum: JESTER_INTENTS });
  });
  it.each(
    fixed,
  )("dispatches fixed %s without raw device authority", async (intent) => {
    const sendToolRequest = vi.fn().mockResolvedValue({
      executed: true,
      outcome: "queued",
      trace_id: "trace",
    });
    const result = JSON.parse(
      await dispatchProposal({ sendToolRequest }, proposal({ intent })),
    );
    expect(sendToolRequest).toHaveBeenCalledWith(intent, {});
    expect(result.outcome).toBe("queued");
  });
  it.each(
    indexed,
  )("preserves the mission index for Core encoding: %s", async (intent) => {
    for (const index of [1, 99, 100]) {
      const sendToolRequest = vi
        .fn()
        .mockResolvedValue({ executed: true, outcome: "queued" });
      await dispatchProposal({ sendToolRequest }, proposal({ intent, index }));
      expect(sendToolRequest).toHaveBeenCalledWith(intent, { index });
    }
  });
  it.each(indexed)("rejects invalid indexes for %s", (intent) => {
    for (const index of [
      undefined,
      null,
      "1",
      0,
      -1,
      101,
      1.5,
      Number.NaN,
      Number.POSITIVE_INFINITY,
    ]) {
      expect(
        validateProposal(
          proposal({ intent, ...(index === undefined ? {} : { index }) }),
        ),
      ).toEqual({ reason: "INVALID_ARGUMENTS" });
    }
  });
  it("rejects raw overrides, unknown intents and indexes on fixed commands", async () => {
    const sendToolRequest = vi.fn();
    for (const args of [
      { intent: "JESTER.UNKNOWN" },
      { intent: "JESTER.PAUSE", index: 1 },
      ...["device", "command", "value", "sequence"].map((key) => ({
        intent: "JESTER.LANTIRN_TRACK_UNIT",
        index: 1,
        [key]: 1,
      })),
    ]) {
      const result = JSON.parse(
        await dispatchProposal({ sendToolRequest }, proposal(args)),
      );
      expect(result.reason).toBe("INVALID_ARGUMENTS");
    }
    expect(sendToolRequest).not.toHaveBeenCalled();
  });
});

it("validates the aircraft command catalog and closed parameter metadata", () => {
  const read = (file: string) =>
    JSON.parse(
      readFileSync(resolve(__dirname, "../../../contracts", file), "utf8"),
    );
  const validate = new Ajv({ strict: false }).compile(
    read("schemas/aircraft-commands.schema.json"),
  );
  const catalog = read("aircraft/f-14/commands.json");
  expect(validate(catalog), JSON.stringify(validate.errors)).toBe(true);
  const tracking = catalog.commands.find(
    (entry: { id: string }) => entry.id === "JESTER.LANTIRN_TRACK_UNIT",
  );
  tracking.value_parameter.encoding = "raw_float";
  expect(validate(catalog)).toBe(false);
});

it.each([
  "constructor",
  "toString",
  "__proto__",
])("rejects unadvertised tool name %s", (name) => {
  expect(
    validateProposal({
      callId: "unknown",
      name,
      arguments: { intent: "JESTER.PAUSE" },
    }),
  ).toEqual({ reason: "UNSUPPORTED_TOOL" });
});
