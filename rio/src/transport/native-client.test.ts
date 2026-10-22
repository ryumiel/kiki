import { describe, expect, it, vi } from "vitest";

const fixtures = require("../../../contracts/fixtures/native-client.json") as {
  name: string;
  direction: Direction;
  valid: boolean;
  message: unknown;
}[];

import { encodeNativeClient, NativeClientDecoder } from "./native-client";

type Direction = "client" | "server";
const line = (value: unknown) => Buffer.from(`${JSON.stringify(value)}\n`);

describe("native client wire codec", () => {
  for (const fixture of fixtures) {
    it(`${fixture.name} follows the shared contract`, () => {
      const messages: unknown[] = [];
      const decoder = new NativeClientDecoder(fixture.direction, (value) =>
        messages.push(value),
      );
      if (fixture.valid) {
        expect(encodeNativeClient(fixture.direction, fixture.message)).toEqual(
          line(fixture.message),
        );
        decoder.push(line(fixture.message));
        decoder.finish();
        expect(messages).toEqual([fixture.message]);
      } else {
        expect(() =>
          encodeNativeClient(fixture.direction, fixture.message),
        ).toThrow();
        expect(() => decoder.push(line(fixture.message))).toThrow();
        expect(messages).toEqual([]);
      }
    });
  }

  it("accepts dedicated v2 handshake and mode-consistent statuses", () => {
    for (const mode of ["dcs", "general", "training"]) {
      const hello = {
        type: "hello_reply",
        request_id: 1,
        version: 2,
        result: "ok",
        mode,
        reason: "version_accepted",
      };
      expect(encodeNativeClient("server", hello)).toEqual(line(hello));
      const status = {
        type: "status",
        mode,
        provider: "unavailable",
        core: mode === "dcs" ? "unavailable" : "not_applicable",
        operation_id: null,
        input_active: false,
        output_active: false,
        reason: "connected",
      };
      expect(encodeNativeClient("server", status)).toEqual(line(status));
      for (const invalid of [
        { ...status, mode: undefined },
        { ...status, mode: "unknown" },
        { ...status, core: mode === "dcs" ? "not_applicable" : "ready" },
      ]) {
        expect(() => encodeNativeClient("server", invalid)).toThrow();
        expect(() =>
          new NativeClientDecoder("server", () => {}).push(line(invalid)),
        ).toThrow();
      }
    }
  });

  it("delivers fragmented UTF-8 and coalesced lines one by one", () => {
    const messages: unknown[] = [];
    const decoder = new NativeClientDecoder("server", (value) =>
      messages.push(value),
    );
    const value = {
      type: "transcript",
      operation_id: "0123456789abcdef0123456789abcdef",
      speaker: "rio",
      text: "é",
      final: true,
    };
    const bytes = Buffer.concat([line(value), line({ type: "heartbeat" })]);
    const split = bytes.indexOf(0xc3) + 1;
    expect(decoder.push(bytes.subarray(0, split))).toBeUndefined();
    expect(decoder.bufferedBytes).toBeLessThan(65536);
    decoder.push(bytes.subarray(split));
    expect(messages).toEqual([value, { type: "heartbeat" }]);
    decoder.finish();
  });

  it("rejects partial, malformed, oversized and invalid UTF-8 lines terminally", () => {
    const decoder = new NativeClientDecoder("client", () => {});
    decoder.push(Buffer.from('{"type":"heartbeat"}'));
    expect(() => decoder.finish()).toThrow();
    expect(() => decoder.push(line({ type: "heartbeat" }))).toThrow();
    for (const bytes of [
      Buffer.from("{}\n"),
      Buffer.from([0xff, 10]),
      Buffer.alloc(65536, 32),
      Buffer.from("\n"),
    ]) {
      const d = new NativeClientDecoder("client", () => {});
      expect(() => d.push(bytes)).toThrow();
      expect(() => d.push(line({ type: "heartbeat" }))).toThrow();
    }
  });

  it("accepts a bounded unsupported hello version and enforces serialization cap", () => {
    const hello = { type: "hello", request_id: 1, version: 3 };
    expect(encodeNativeClient("client", hello)).toEqual(line(hello));
    expect(() =>
      encodeNativeClient("client", { ...hello, version: 2147483648 }),
    ).toThrow();
    const transcript = {
      type: "transcript",
      operation_id: "0123456789abcdef0123456789abcdef",
      speaker: "pilot",
      text: "😀".repeat(4096),
      final: true,
    };
    expect(encodeNativeClient("server", transcript)).toEqual(line(transcript));
  });

  it("accepts exactly the LF-inclusive cap and rejects one byte more", () => {
    const prefix = Buffer.from('{"type":"heartbeat"}');
    const exact = Buffer.concat([
      prefix,
      Buffer.alloc(65536 - prefix.length - 1, 32),
      Buffer.from("\n"),
    ]);
    const seen: unknown[] = [];
    new NativeClientDecoder("client", (value) => seen.push(value)).push(exact);
    expect(seen).toEqual([{ type: "heartbeat" }]);
    const oversized = Buffer.concat([
      exact.subarray(0, -1),
      Buffer.from(" \n"),
    ]);
    expect(() =>
      new NativeClientDecoder("client", () => {}).push(oversized),
    ).toThrow();
  });

  it("appends one-byte fragments without repeatedly copying the partial line", () => {
    const prefix = Buffer.from('{"type":"heartbeat"}');
    const exact = Buffer.alloc(65536, 32);
    prefix.copy(exact);
    exact[exact.length - 1] = 10;
    const seen: unknown[] = [];
    const decoder = new NativeClientDecoder("client", (value) =>
      seen.push(value),
    );
    const originalConcat = Buffer.concat;
    let concatenatedBytes = 0;
    const concat = vi
      .spyOn(Buffer, "concat")
      .mockImplementation((list, length) => {
        concatenatedBytes += list.reduce((sum, part) => sum + part.length, 0);
        if (concatenatedBytes > 2 * exact.length)
          throw new Error("partial line was copied repeatedly");
        return originalConcat(list, length);
      });
    try {
      for (let i = 0; i < exact.length; i++) {
        decoder.push(exact.subarray(i, i + 1));
        expect(decoder.bufferedBytes).toBe(i === exact.length - 1 ? 0 : i + 1);
      }
      decoder.push(line({ type: "heartbeat" }));
      decoder.finish();
      expect(seen).toEqual([{ type: "heartbeat" }, { type: "heartbeat" }]);
    } finally {
      concat.mockRestore();
    }
  });

  it("rejects a fragmented line past the cap before buffering the excess byte", () => {
    const decoder = new NativeClientDecoder("client", () => {});
    const fragment = Buffer.alloc(65535, 32);
    decoder.push(fragment);
    expect(decoder.bufferedBytes).toBe(65535);
    expect(() => decoder.push(Buffer.from("x"))).toThrow();
    expect(decoder.bufferedBytes).toBe(0);
    expect(() => decoder.finish()).toThrow();
  });

  it("enforces snapshot capacity, matching operation and unique traces", () => {
    const id = "0123456789abcdef0123456789abcdef";
    const record = (n: number) => ({
      trace_id: `trace-${n}`,
      operation_id: id,
      intent_id: "intent",
      result: "executed",
      reason: "ok",
    });
    const snapshot = {
      type: "outcomes_snapshot",
      request_id: 1,
      operation_id: id,
      retention: "retained",
      records: Array.from({ length: 128 }, (_, n) => record(n)),
    };
    expect(encodeNativeClient("server", snapshot).length).toBeLessThan(65536);
    const maximal = {
      ...snapshot,
      records: snapshot.records.map((entry, n) => ({
        ...entry,
        trace_id: `t${n}`.padEnd(128, "x"),
        intent_id: "i".repeat(128),
        reason: "r".repeat(128),
      })),
    };
    expect(encodeNativeClient("server", maximal).length).toBe(63745);
    expect(() =>
      encodeNativeClient("server", {
        ...snapshot,
        records: [...snapshot.records, record(128)],
      }),
    ).toThrow();
    expect(() =>
      encodeNativeClient("server", {
        ...snapshot,
        records: [record(1), record(1)],
      }),
    ).toThrow();
    expect(() =>
      encodeNativeClient("server", {
        ...snapshot,
        records: [
          { ...record(1), operation_id: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" },
        ],
      }),
    ).toThrow();
  });

  it("encodes plain and null-prototype data without changing its wire value", () => {
    const value = Object.assign(Object.create(null), {
      type: "hello",
      request_id: 1,
      version: 2,
    });
    expect(encodeNativeClient("client", value)).toEqual(
      line({ type: "hello", request_id: 1, version: 2 }),
    );
  });

  it("rejects direct and nested proxies before observing their targets", () => {
    const hello = { type: "hello", request_id: 1, version: 1 };
    const id = "0123456789abcdef0123456789abcdef";
    const record = {
      trace_id: "trace",
      operation_id: id,
      intent_id: "intent",
      result: "executed",
      reason: "ok",
    };
    const snapshot = {
      type: "outcomes_snapshot",
      request_id: 1,
      operation_id: id,
      retention: "retained",
      records: [record],
    };
    expect(encodeNativeClient("client", hello)).toEqual(line(hello));
    expect(encodeNativeClient("server", snapshot)).toEqual(line(snapshot));

    let traps = 0;
    const observingProxy = <T extends object>(target: T): T =>
      new Proxy(target, {
        getPrototypeOf() {
          traps++;
          throw new Error("observed proxy");
        },
        get() {
          traps++;
          throw new Error("observed proxy");
        },
        ownKeys() {
          traps++;
          throw new Error("observed proxy");
        },
        getOwnPropertyDescriptor() {
          traps++;
          throw new Error("observed proxy");
        },
      });
    const { proxy: revoked, revoke } = Proxy.revocable({ ...hello }, {});
    const { proxy: revokedArray, revoke: revokeArray } = Proxy.revocable(
      [record],
      {},
    );
    const { proxy: revokedRecord, revoke: revokeRecord } = Proxy.revocable(
      { ...record },
      {},
    );
    revoke();
    revokeArray();
    revokeRecord();
    const cases: [Direction, unknown][] = [
      ["client", observingProxy({ ...hello })],
      ["server", { ...snapshot, records: observingProxy([record]) }],
      ["server", { ...snapshot, records: [observingProxy({ ...record })] }],
      ["client", revoked],
      ["server", { ...snapshot, records: revokedArray }],
      ["server", { ...snapshot, records: [revokedRecord] }],
    ];
    for (const [direction, value] of cases) {
      let bytes: Buffer | undefined;
      expect(() => {
        bytes = encodeNativeClient(direction, value);
      }).toThrow("invalid native client message");
      expect(bytes).toBeUndefined();
    }
    expect(traps).toBe(0);
  });

  it("rejects hooks and accessors without invoking source code", () => {
    let invoked = 0;
    const hello = { type: "hello", request_id: 1, version: 2 };
    const inherited = Object.assign(
      Object.create({
        toJSON() {
          invoked++;
          return hello;
        },
      }),
      hello,
    );
    const accessor = {
      ...hello,
      get version() {
        invoked++;
        return 2;
      },
    };
    const record = Object.assign(
      Object.create({
        toJSON() {
          invoked++;
          return { trace_id: "altered" };
        },
      }),
      {
        trace_id: "trace",
        operation_id: "0123456789abcdef0123456789abcdef",
        intent_id: "intent",
        result: "executed",
        reason: "ok",
      },
    );
    const nested = {
      type: "outcomes_snapshot",
      request_id: 1,
      operation_id: "0123456789abcdef0123456789abcdef",
      retention: "retained",
      records: [record],
    };
    const swapped = { ...hello };
    Object.defineProperty(swapped, "toJSON", {
      value() {
        invoked++;
        return { type: "heartbeat" };
      },
    });
    for (const value of [inherited, accessor, swapped])
      expect(() => encodeNativeClient("client", value)).toThrow();
    expect(() => encodeNativeClient("server", nested)).toThrow();
    expect(invoked).toBe(0);
  });

  it("rejects oversized source data before a hook can substitute a short value", () => {
    let invoked = 0;
    const value = {
      type: "transcript",
      operation_id: "0123456789abcdef0123456789abcdef",
      speaker: "rio",
      text: "x".repeat(65536),
      final: true,
      toJSON() {
        invoked++;
        return { type: "heartbeat" };
      },
    };
    expect(() => encodeNativeClient("server", value)).toThrow();
    expect(invoked).toBe(0);
  });

  it("rejects an oversized string before scanning its UTF-16 units", () => {
    const oversized = "x".repeat(1_000_000);
    const charCodeAt = String.prototype.charCodeAt;
    const scan = vi
      .spyOn(String.prototype, "charCodeAt")
      .mockImplementation(function (this: string, index: number) {
        if (String(this) === oversized)
          throw new Error("scanned oversized string");
        return charCodeAt.call(this, index);
      });
    try {
      expect(() =>
        encodeNativeClient("server", {
          type: "transcript",
          operation_id: "0123456789abcdef0123456789abcdef",
          speaker: "rio",
          text: oversized,
          final: true,
        }),
      ).toThrow("native client line too long");
    } finally {
      scan.mockRestore();
    }
  });

  it("rejects an oversized property name before UTF-8 byte counting", () => {
    const oversized = "k".repeat(1_000_000);
    const byteLength = Buffer.byteLength;
    const countBytes = vi
      .spyOn(Buffer, "byteLength")
      .mockImplementation((value, encoding) => {
        if (value === oversized) throw new Error("scanned oversized key");
        return byteLength(value, encoding);
      });
    try {
      expect(() =>
        encodeNativeClient("client", {
          type: "hello",
          request_id: 1,
          version: 2,
          [oversized]: true,
        }),
      ).toThrow("native client line too long");
    } finally {
      countBytes.mockRestore();
    }
  });

  it("rejects deep unsupported data before recursive traversal", () => {
    const value: Record<string, unknown> = {
      type: "hello",
      request_id: 1,
      version: 2,
    };
    let nested: Record<string, unknown> = value;
    for (let i = 0; i < 10000; i++) {
      const child: Record<string, unknown> = {};
      nested.extra = child;
      nested = child;
    }
    expect(() => encodeNativeClient("client", value)).toThrow(
      "invalid native client message",
    );
  });

  it("rejects escaped lone surrogates in either direction and preserves paired scalars", () => {
    const base = {
      type: "transcript",
      operation_id: "0123456789abcdef0123456789abcdef",
      speaker: "rio",
      final: true,
    };
    for (const text of ["\ud800", "\udc00"]) {
      expect(() => encodeNativeClient("server", { ...base, text })).toThrow();
      const seen: unknown[] = [];
      const decoder = new NativeClientDecoder("server", (message) =>
        seen.push(message),
      );
      expect(() => decoder.push(line({ ...base, text }))).toThrow();
      expect(seen).toEqual([]);
      expect(decoder.bufferedBytes).toBe(0);
      expect(() => decoder.push(line({ ...base, text: "😀" }))).toThrow();
    }
    const valid = { ...base, text: "é😀\uFEFF" };
    expect(encodeNativeClient("server", valid)).toEqual(line(valid));
    const seen: unknown[] = [];
    new NativeClientDecoder("server", (message) => seen.push(message)).push(
      line(valid),
    );
    expect(seen).toEqual([valid]);
  });

  it("rejects lone surrogate escapes in overwritten wire strings terminally", () => {
    for (const wire of [
      '{"type":"\\ud800","type":"heartbeat"}\n',
      '{"type":"\\udc00","type":"heartbeat"}\n',
      '{"\\ud800":0,"type":"heartbeat"}\n',
      '{"type":{"text":"\\ud800"},"type":"heartbeat"}\n',
    ]) {
      const seen: unknown[] = [];
      const decoder = new NativeClientDecoder("client", (message) =>
        seen.push(message),
      );
      expect(() => decoder.push(Buffer.from(wire))).toThrow();
      expect(seen).toEqual([]);
      expect(decoder.bufferedBytes).toBe(0);
      expect(() => decoder.push(line({ type: "heartbeat" }))).toThrow();
    }
  });

  it("accepts escaped literal backslash-u and valid pairs in overwritten strings", () => {
    for (const wire of [
      '{"type":"\\\\ud800","type":"\\ud83d\\ude00","type":"heartbeat"}\n',
      `{"type":${JSON.stringify('"\\ud800')},"type":"heartbeat"}\n`,
    ]) {
      const seen: unknown[] = [];
      const decoder = new NativeClientDecoder("client", (message) =>
        seen.push(message),
      );
      decoder.push(Buffer.from(wire));
      decoder.finish();
      expect(seen).toEqual([{ type: "heartbeat" }]);
    }
  });

  it("rejects a leading UTF-8 BOM terminally without delivery", () => {
    const seen: unknown[] = [];
    const decoder = new NativeClientDecoder("client", (message) =>
      seen.push(message),
    );
    expect(() =>
      decoder.push(
        Buffer.concat([
          Buffer.from([0xef, 0xbb, 0xbf]),
          line({ type: "heartbeat" }),
        ]),
      ),
    ).toThrow();
    expect(seen).toEqual([]);
    expect(decoder.bufferedBytes).toBe(0);
    expect(() => decoder.push(line({ type: "heartbeat" }))).toThrow();
  });
});
