/** Stateless, direction-specific native client NDJSON framing. */
import { types } from "node:util";

const schema: RootSchema = require("../../../contracts/native-client.schema.json");
const profile: Profile = require("../../../contracts/native-client-v1.json");

type Direction = "client" | "server";
interface Schema {
  $ref?: string;
  oneOf?: Schema[];
  anyOf?: Schema[];
  allOf?: Schema[];
  if?: Schema;
  then?: Schema;
  else?: Schema;
  type?: string;
  const?: unknown;
  enum?: unknown[];
  minimum?: number;
  maximum?: number;
  minLength?: number;
  maxLength?: number;
  minItems?: number;
  maxItems?: number;
  items?: Schema;
  format?: string;
  properties?: Record<string, Schema>;
  required?: string[];
  additionalProperties?: boolean;
}
interface RootSchema extends Schema {
  definitions: Record<Direction | "outcome_record", Schema>;
}
interface Profile {
  audio: { max_frame_samples: number };
  limits: {
    max_line_bytes: number;
    outcome_capacity: number;
    max_utterance_samples: number;
  };
}
function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}
const keywords = new Set([
  "$schema",
  "$id",
  "title",
  "description",
  "definitions",
  "$ref",
  "oneOf",
  "anyOf",
  "allOf",
  "if",
  "then",
  "else",
  "type",
  "properties",
  "required",
  "additionalProperties",
  "const",
  "enum",
  "minimum",
  "maximum",
  "minLength",
  "maxLength",
  "minItems",
  "maxItems",
  "items",
  "format",
]);
const annotations = new Set(["$schema", "$id", "title", "description"]);
const formats = new Set(["kiki-hex-id", "kiki-pcm-base64", "kiki-safe-text"]);

function checkSchema(node: unknown): void {
  if (!node || typeof node !== "object" || Array.isArray(node))
    throw new Error("invalid native client schema");
  for (const [key, value] of Object.entries(node)) {
    if (!keywords.has(key))
      throw new Error("unsupported native client schema keyword");
    if (key === "format" && !formats.has(value as string))
      throw new Error("unsupported native client format");
    if (
      key === "$ref" &&
      value !== "#/definitions/outcome_record" &&
      value !== "#/definitions/client" &&
      value !== "#/definitions/server"
    )
      throw new Error("unsupported native client reference");
    if (key === "definitions" || key === "properties")
      Object.values(value as Record<string, unknown>).forEach(checkSchema);
    if (["oneOf", "anyOf", "allOf"].includes(key))
      (value as unknown[]).forEach(checkSchema);
    if (["if", "then", "else", "items"].includes(key)) checkSchema(value);
    if (annotations.has(key)) continue;
  }
}

function formatValid(name: string, value: string): boolean {
  if (name === "kiki-hex-id") {
    const bytes = Buffer.from(value, "hex");
    return bytes.length === 16 && bytes.toString("hex") === value;
  }
  if (name === "kiki-safe-text")
    return [...value].every((c) =>
      "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789_.: /-".includes(
        c,
      ),
    );
  if (name === "kiki-pcm-base64") {
    const bytes = Buffer.from(value, "base64");
    return (
      bytes.length > 0 &&
      bytes.length % 2 === 0 &&
      bytes.length <= profile.audio.max_frame_samples * 2 &&
      bytes.toString("base64") === value
    );
  }
  return false;
}

function withinCodePoints(value: string, min: number, max: number): boolean {
  let count = 0;
  for (const _character of value) {
    count++;
    if (count > max) return false;
  }
  return count >= min;
}

function scalarString(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const unit = value.charCodeAt(i);
    if (unit >= 0xdc00 && unit <= 0xdfff) return false;
    if (unit >= 0xd800 && unit <= 0xdbff) {
      if (
        ++i === value.length ||
        value.charCodeAt(i) < 0xdc00 ||
        value.charCodeAt(i) > 0xdfff
      )
        return false;
    }
  }
  return true;
}

// Inspect every wire string before JSON.parse can discard overwritten object
// members. JSON.parse remains responsible for JSON syntax and message shape.
function wireScalarsValid(json: string): boolean {
  let inString = false;
  for (let i = 0; i < json.length; i++) {
    if (json[i] === '"') {
      inString = !inString;
      continue;
    }
    if (!inString || json[i] !== "\\") continue;
    if (json[i + 1] !== "u") {
      i++; // An escaped quote or backslash does not change string state.
      continue;
    }
    const digits = json.slice(i + 2, i + 6);
    if (!/^[0-9a-fA-F]{4}$/.test(digits)) continue; // JSON.parse rejects it.
    const unit = parseInt(digits, 16);
    if (unit >= 0xdc00 && unit <= 0xdfff) return false;
    if (unit >= 0xd800 && unit <= 0xdbff) {
      if (json.slice(i + 6, i + 8) !== "\\u") return false;
      const lowDigits = json.slice(i + 8, i + 12);
      if (!/^[0-9a-fA-F]{4}$/.test(lowDigits)) return false;
      const low = parseInt(lowDigits, 16);
      if (low < 0xdc00 || low > 0xdfff) return false;
      i += 11;
    } else {
      i += 5;
    }
  }
  return true;
}

function schemaBounds(): {
  depth: number;
  objectKeys: number;
  names: Set<string>;
} {
  const names = new Set<string>();
  let objectKeys = 0;
  const depthOf = (rule: Schema): number => {
    if (rule.$ref)
      return depthOf(
        schema.definitions[
          rule.$ref.split("/").pop() as keyof RootSchema["definitions"]
        ],
      );
    let depth = 0;
    const properties = Object.entries(rule.properties ?? {});
    objectKeys = Math.max(objectKeys, properties.length);
    for (const [name, child] of properties) {
      names.add(name);
      depth = Math.max(depth, 1 + depthOf(child));
    }
    if (rule.items) depth = Math.max(depth, 1 + depthOf(rule.items));
    for (const child of [
      ...(rule.oneOf ?? []),
      ...(rule.anyOf ?? []),
      ...(rule.allOf ?? []),
    ])
      depth = Math.max(depth, depthOf(child));
    for (const child of [rule.if, rule.then, rule.else])
      if (child) depth = Math.max(depth, depthOf(child));
    return depth;
  };
  const depth = Math.max(
    depthOf(schema.definitions.client),
    depthOf(schema.definitions.server),
  );
  return { depth, objectKeys, names };
}
const bounds = schemaBounds();

// Read own data descriptors only. The budget bounds a rejected input before
// copying its members; the schema and exact encoded byte cap remain authoritative.
function plainSnapshot(value: unknown): unknown {
  let remaining = profile.limits.max_line_bytes;
  const seen = new Set<object>();
  const charge = (bytes: number): void => {
    remaining -= bytes;
    if (remaining < 0) throw new Error("native client line too long");
  };
  const copy = (source: unknown, depth: number): unknown => {
    if (depth > bounds.depth) throw new Error("invalid native client message");
    charge(1);
    if (source === null || typeof source === "boolean") return source;
    if (typeof source === "number") {
      if (!Number.isFinite(source))
        throw new Error("invalid native client message");
      return source;
    }
    if (typeof source === "string") {
      // UTF-8 uses at least one byte per UTF-16 code unit. Reject before
      // scalar validation or byte counting traverses an oversized string.
      if (source.length > remaining)
        throw new Error("native client line too long");
      if (!scalarString(source))
        throw new Error("invalid native client message");
      charge(Buffer.byteLength(source, "utf8"));
      return source;
    }
    if (typeof source !== "object" || types.isProxy(source) || seen.has(source))
      throw new Error("invalid native client message");
    const array = Array.isArray(source);
    const prototype = Object.getPrototypeOf(source);
    if (
      array
        ? prototype !== Array.prototype
        : prototype !== Object.prototype && prototype !== null
    )
      throw new Error("invalid native client message");
    if (array && source.length > profile.limits.outcome_capacity)
      throw new Error("invalid native client message");
    seen.add(source);
    if (Object.getOwnPropertyDescriptor(source, "toJSON"))
      throw new Error("invalid native client message");
    for (const name of bounds.names) {
      const descriptor = Object.getOwnPropertyDescriptor(source, name);
      if (descriptor && (!descriptor.enumerable || !("value" in descriptor)))
        throw new Error("invalid native client message");
    }
    const result: unknown = array ? [] : Object.create(null);
    let count = 0;
    for (const key in source) {
      if (!Object.hasOwn(source, key)) continue;
      if (
        ++count > (array ? profile.limits.outcome_capacity : bounds.objectKeys)
      )
        throw new Error("invalid native client message");
      if (key.length > remaining)
        throw new Error("native client line too long");
      if (
        array &&
        (!/^(0|[1-9]\d*)$/.test(key) || Number(key) >= source.length)
      )
        throw new Error("invalid native client message");
      const descriptor = Object.getOwnPropertyDescriptor(source, key);
      if (!descriptor || !descriptor.enumerable || !("value" in descriptor))
        throw new Error("invalid native client message");
      charge(Buffer.byteLength(key, "utf8") + 2);
      (result as Record<string, unknown>)[key] = copy(
        descriptor.value,
        depth + 1,
      );
    }
    if (
      array &&
      (count !== source.length ||
        (result as unknown[]).length !== source.length)
    )
      throw new Error("invalid native client message");
    seen.delete(source);
    return result;
  };
  return copy(value, 0);
}

function boundedJson(value: unknown): string {
  const pieces: string[] = [];
  let bytes = 1; // LF
  const add = (piece: string): void => {
    bytes += Buffer.byteLength(piece, "utf8");
    if (bytes > profile.limits.max_line_bytes)
      throw new Error("native client line too long");
    pieces.push(piece);
  };
  const write = (entry: unknown): void => {
    if (entry !== null && typeof entry === "object") {
      const array = Array.isArray(entry);
      add(array ? "[" : "{");
      const keys = Object.keys(entry);
      keys.forEach((key, index) => {
        if (index) add(",");
        if (!array) {
          add(JSON.stringify(key));
          add(":");
        }
        write((entry as Record<string, unknown>)[key]);
      });
      add(array ? "]" : "}");
    } else {
      add(JSON.stringify(entry));
    }
  };
  write(value);
  return pieces.join("");
}

function valid(rule: Schema, value: unknown): boolean {
  if (rule.$ref)
    return valid(
      schema.definitions[
        rule.$ref.split("/").pop() as keyof RootSchema["definitions"]
      ],
      value,
    );
  if (
    rule.oneOf &&
    rule.oneOf.filter((r: Schema) => valid(r, value)).length !== 1
  )
    return false;
  if (rule.anyOf && !rule.anyOf.some((r: Schema) => valid(r, value)))
    return false;
  if (rule.allOf && !rule.allOf.every((r: Schema) => valid(r, value)))
    return false;
  if (rule.if) {
    const branch = valid(rule.if, value) ? rule.then : rule.else;
    if (branch && !valid(branch, value)) return false;
  }
  if (rule.type) {
    const type =
      value === null ? "null" : Array.isArray(value) ? "array" : typeof value;
    if (
      rule.type === "integer"
        ? type !== "number" || !Number.isSafeInteger(value)
        : type !== rule.type
    )
      return false;
  }
  if ("const" in rule && value !== rule.const) return false;
  if (rule.enum && !rule.enum.includes(value)) return false;
  if (
    rule.minimum !== undefined &&
    (typeof value !== "number" || value < rule.minimum)
  )
    return false;
  if (
    rule.maximum !== undefined &&
    (typeof value !== "number" || value > rule.maximum)
  )
    return false;
  if (
    (rule.minLength !== undefined || rule.maxLength !== undefined) &&
    (typeof value !== "string" ||
      !withinCodePoints(
        value,
        rule.minLength ?? 0,
        rule.maxLength ?? Number.MAX_SAFE_INTEGER,
      ))
  )
    return false;
  if (
    rule.format &&
    (typeof value !== "string" || !formatValid(rule.format, value))
  )
    return false;
  if (
    rule.minItems !== undefined &&
    (!Array.isArray(value) || value.length < rule.minItems)
  )
    return false;
  if (
    rule.maxItems !== undefined &&
    (!Array.isArray(value) || value.length > rule.maxItems)
  )
    return false;
  if (
    rule.items &&
    (!Array.isArray(value) || !value.every((item) => valid(rule.items!, item)))
  )
    return false;
  if (rule.properties || rule.required || rule.additionalProperties === false) {
    if (!value || typeof value !== "object" || Array.isArray(value))
      return false;
    const object = value as Record<string, unknown>;
    if (
      rule.required &&
      !rule.required.every((key: string) => Object.hasOwn(object, key))
    )
      return false;
    if (rule.additionalProperties === false) {
      for (const key in object)
        if (
          Object.hasOwn(object, key) &&
          !Object.hasOwn(rule.properties ?? {}, key)
        )
          return false;
    }
    if (
      rule.properties &&
      Object.entries(rule.properties).some(
        ([key, child]) =>
          Object.hasOwn(object, key) && !valid(child, object[key]),
      )
    )
      return false;
  }
  return true;
}

function validMessage(direction: Direction, message: unknown): boolean {
  if (!valid(schema.definitions[direction], message)) return false;
  if (!isObject(message)) return false;
  const value = message;
  if (value.type !== "outcomes_snapshot") return true;
  const traces = new Set<string>();
  if (!Array.isArray(value.records)) return false;
  for (const record of value.records as unknown[]) {
    if (!isObject(record) || typeof record.trace_id !== "string") return false;
    if (
      record.operation_id !== value.operation_id ||
      traces.has(record.trace_id)
    )
      return false;
    traces.add(record.trace_id);
  }
  return true;
}

checkSchema(schema);
const variant = (direction: Direction, type: string): Schema | undefined =>
  schema.definitions[direction].oneOf?.find(
    (r: Schema) => r.properties?.type?.const === type,
  );
if (
  !Number.isSafeInteger(profile.limits.max_line_bytes) ||
  profile.limits.max_line_bytes < 2 ||
  !Number.isSafeInteger(profile.audio.max_frame_samples) ||
  profile.audio.max_frame_samples < 1 ||
  !Number.isSafeInteger(profile.limits.outcome_capacity) ||
  profile.limits.outcome_capacity < 1 ||
  !Number.isSafeInteger(profile.limits.max_utterance_samples) ||
  profile.limits.max_utterance_samples < 1 ||
  variant("server", "outcomes_snapshot")?.properties?.records?.maxItems !==
    profile.limits.outcome_capacity ||
  variant("client", "ptt_release")?.properties?.final_samples?.maximum !==
    profile.limits.max_utterance_samples ||
  variant("client", "input_audio")?.properties?.pcm_base64?.maxLength !==
    Math.ceil((profile.audio.max_frame_samples * 2) / 3) * 4 ||
  variant("server", "output_audio")?.properties?.pcm_base64?.maxLength !==
    Math.ceil((profile.audio.max_frame_samples * 2) / 3) * 4
)
  throw new Error("inconsistent native client profile");

export function encodeNativeClient(
  direction: Direction,
  message: unknown,
): Buffer {
  const snapshot = plainSnapshot(message);
  if (!validMessage(direction, snapshot))
    throw new Error("invalid native client message");
  const json = boundedJson(snapshot);
  return Buffer.from(`${json}\n`, "utf8");
}

export class NativeClientDecoder {
  private partial = Buffer.alloc(0);
  private failed = false;
  constructor(
    private readonly direction: Direction,
    private readonly deliver: (message: unknown) => void,
  ) {}
  get bufferedBytes(): number {
    return this.partial.length;
  }
  push(chunk: Uint8Array): void {
    if (this.failed) throw new Error("native client decoder failed");
    try {
      let start = 0;
      for (let i = 0; i < chunk.length; i++) {
        if (chunk[i] !== 10) continue;
        const length = this.partial.length + i - start + 1;
        if (length > profile.limits.max_line_bytes || length < 2)
          throw new Error("invalid native client line length");
        const bytes = Buffer.concat(
          [this.partial, chunk.subarray(start, i)],
          length - 1,
        );
        const decoded = new TextDecoder("utf-8", {
          fatal: true,
          ignoreBOM: true,
        }).decode(bytes);
        if (!wireScalarsValid(decoded))
          throw new Error("invalid native client message");
        const message: unknown = JSON.parse(decoded);
        if (!validMessage(this.direction, plainSnapshot(message)))
          throw new Error("invalid native client message");
        this.partial = Buffer.alloc(0);
        this.deliver(message);
        start = i + 1;
      }
      if (
        this.partial.length + chunk.length - start >=
        profile.limits.max_line_bytes
      )
        throw new Error("native client line too long");
      this.partial = Buffer.concat([this.partial, chunk.subarray(start)]);
    } catch (error) {
      this.failed = true;
      this.partial = Buffer.alloc(0);
      throw error;
    }
  }
  finish(): void {
    if (this.failed) throw new Error("native client decoder failed");
    if (this.partial.length) {
      this.failed = true;
      this.partial = Buffer.alloc(0);
      throw new Error("unterminated native client line");
    }
  }
}
