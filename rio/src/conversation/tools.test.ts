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

describe("Jester tuning provider arguments", () => {
  it("preserves semantic fields and queued outcomes", async () => {
    const sendToolRequest = vi
      .fn()
      .mockResolvedValue({ executed: true, outcome: "queued" });
    for (const channel of [1, 15, 30]) {
      const result = JSON.parse(
        await dispatchProposal(
          { sendToolRequest },
          proposal({ intent: "JESTER.TUNE_ARC182_PRESET", channel }),
        ),
      );
      expect(result.outcome).toBe("queued");
      expect(sendToolRequest).toHaveBeenLastCalledWith(
        "JESTER.TUNE_ARC182_PRESET",
        { channel },
      );
    }
    for (const channel of [1, 8, 63, 126])
      for (const band of ["X", "Y"])
        for (const mode of ["TR", "AA"]) {
          await dispatchProposal(
            { sendToolRequest },
            proposal({ intent: "JESTER.TUNE_TACAN", channel, band, mode }),
          );
          expect(sendToolRequest).toHaveBeenLastCalledWith(
            "JESTER.TUNE_TACAN",
            { channel, band, mode },
          );
        }
  });
  it("rejects missing, unrelated and malformed tuning parameters", async () => {
    const sendToolRequest = vi.fn();
    for (const intent of ["JESTER.TUNE_ARC182_PRESET", "JESTER.TUNE_TACAN"]) {
      const tacan = intent.endsWith("TACAN");
      const valid: Record<string, unknown> = tacan
        ? { intent, channel: 1, band: "X", mode: "TR" }
        : { intent, channel: 1 };
      const bad: Record<string, unknown>[] = [{ intent }];
      for (const channel of [
        null,
        "1",
        0,
        -1,
        1.5,
        tacan ? 127 : 31,
        Number.NaN,
        Number.POSITIVE_INFINITY,
      ])
        bad.push({ ...valid, channel });
      for (const key of ["index", "device", "command", "value", "sequence"])
        bad.push({ ...valid, [key]: 1 });
      if (tacan) {
        for (const key of ["band", "mode"]) {
          const missing = { ...valid };
          delete missing[key];
          bad.push(missing, { ...valid, [key]: "invalid" });
        }
      } else bad.push({ ...valid, band: "X" }, { ...valid, mode: "TR" });
      for (const args of bad)
        expect(
          JSON.parse(
            await dispatchProposal({ sendToolRequest }, proposal(args)),
          ).reason,
        ).toBe("INVALID_ARGUMENTS");
    }
    expect(sendToolRequest).not.toHaveBeenCalled();
  });
});

describe("unsupported carrier conversation requests", () => {
  it.each([
    "COMMS.CARRIER_BOLTER",
    "COMMS.CARRIER_WAVEOFF",
    "COMMS.CARRIER_DECLARE_EMERGENCY",
    "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
  ])("does not advertise or dispatch %s", async (intent) => {
    const tool = CONVERSATION_TOOLS.find(
      (tool) => tool.name === "execute_comm",
    );
    const schema = tool?.parameters.properties.intent as { enum: string[] };
    expect(schema.enum).not.toContain(intent);
    const sendToolRequest = vi.fn();
    const result = JSON.parse(
      await dispatchProposal(
        { sendToolRequest },
        {
          callId: "unsupported-carrier",
          name: "execute_comm",
          arguments: { intent, recipient: "Stennis" },
        },
      ),
    );
    expect(result).toEqual({
      success: false,
      outcome: "rejected",
      reason: "INVALID_ARGUMENTS",
    });
    expect(sendToolRequest).not.toHaveBeenCalled();
  });
});
