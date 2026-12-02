import http from "node:http";
import https from "node:https";
import Ajv2020 from "ajv/dist/2020";
import type {
  Binding,
  ContextSnapshot,
  QueryRequest,
  QueryResult,
  RadioSyncRequest,
  RadioSyncResponse,
} from "../contracts/generated-types";
import { reloadIpcToken } from "../transport/token";
import { missionMatches, playerMatches } from "./context";

const { loadSchema } = require("../../../scripts/contracts/load-schema.js");
const schema = loadSchema("context.schema.json");
const ajv = new Ajv2020({ allErrors: true });
ajv.addFormat(
  "kiki-context-identifier",
  (text: string) => text.length > 0 && Buffer.byteLength(text) <= 128,
);
ajv.addSchema(loadSchema("cockpit-catalog.schema.json"));
const validateRequest = ajv.compile({
  $schema: schema.$schema,
  $defs: schema.$defs,
  $ref: "#/$defs/queryRequest",
});
const validateResult = ajv.compile({
  $schema: schema.$schema,
  $defs: schema.$defs,
  $ref: "#/$defs/queryResult",
});
const validateSyncResult = ajv.compile({
  $schema: schema.$schema,
  $defs: schema.$defs,
  $ref: "#/$defs/radioSyncResponse",
});

export interface QueryTransport {
  query(request: QueryRequest, signal: AbortSignal): Promise<QueryResult>;
}

/** Domain-owned, synchronous first-observation qualification; never a retry. */
export type QualifyQueryResult = (result: QueryResult) => QueryResult;

/** A fixed configured authenticated endpoint; model arguments never select a URL. */
export class ContextQueryClient implements QueryTransport {
  constructor(
    private readonly baseUrl: string,
    private readonly token?: string | null,
  ) {}

  async query(
    payload: QueryRequest,
    signal: AbortSignal,
  ): Promise<QueryResult> {
    const result = (await this.post(
      "query",
      payload,
      signal,
      validateResult,
    )) as QueryResult;
    if (
      result.call_id !== payload.call_id ||
      (result.data !== null && result.data.kind !== payload.query.kind)
    )
      throw new Error("Invalid context result");
    if (
      result.data?.kind === "cockpit" &&
      payload.query.kind === "cockpit" &&
      (result.data.aircraft_id !== payload.query.aircraft_id ||
        result.data.profile_revision !== payload.query.profile_revision ||
        result.data.readings.some(
          (reading) =>
            (reading.quality === "available") !== (reading.value !== null),
        ))
    )
      throw new Error("Mismatched cockpit observation");
    if (result.data?.kind === "radio" && payload.query.kind === "radio") {
      const page = result.data;
      const query = payload.query;
      const mission =
        "mission_id" in query.scope
          ? query.scope.mission_id
          : payload.binding.mission_id;
      let previous = Number.POSITIVE_INFINITY;
      const ids = new Set<string>();
      if (
        page.core_instance_id !== payload.binding.core_instance_id ||
        page.records.some((record) => {
          const invalid =
            record.association !== "confirmed" ||
            record.mission_id !== mission ||
            record.capture_sequence > page.high_watermark ||
            record.capture_sequence >= previous ||
            record.captured_mono_ms > page.evaluated_mono_ms ||
            ids.has(record.record_id) ||
            Buffer.byteLength(JSON.stringify(record)) > 4096 ||
            (query.sender_id !== null &&
              record.sender.communicator_id !== query.sender_id) ||
            (query.receiver_id !== null &&
              record.receiver.communicator_id !== query.receiver_id) ||
            (query.after_sequence !== null &&
              record.capture_sequence <= query.after_sequence) ||
            (query.before_sequence !== null &&
              record.capture_sequence >= query.before_sequence);
          previous = record.capture_sequence;
          ids.add(record.record_id);
          return invalid;
        })
      )
        throw new Error("Mismatched radio history observation");
    }
    return result;
  }

  async sync(
    payload: RadioSyncRequest,
    signal: AbortSignal,
  ): Promise<RadioSyncResponse> {
    return (await this.post(
      "radio-sync",
      payload,
      signal,
      validateSyncResult,
    )) as RadioSyncResponse;
  }

  private post(
    path: "query" | "radio-sync",
    payload: QueryRequest | RadioSyncRequest,
    signal: AbortSignal,
    validate: (value: unknown) => boolean,
  ): Promise<unknown> {
    const url = new URL(`/v1/context/${path}`, this.baseUrl);
    const token = this.token ?? reloadIpcToken();
    return new Promise((resolve, reject) => {
      const body = JSON.stringify(payload);
      const req = (url.protocol === "https:" ? https : http).request(
        url,
        {
          method: "POST",
          signal,
          headers: {
            Authorization: `Bearer ${token ?? ""}`,
            "Content-Type": "application/json",
            "Content-Length": Buffer.byteLength(body),
          },
        },
        (res) => {
          let size = 0;
          const chunks: Buffer[] = [];
          res.on("data", (chunk: Buffer) => {
            size += chunk.length;
            if (size > 8192) {
              res.destroy(new Error("Oversize context result"));
              return;
            }
            chunks.push(chunk);
          });
          res.on("error", reject);
          res.on("end", () => {
            try {
              const parsed: unknown = JSON.parse(
                Buffer.concat(chunks).toString("utf8"),
              );
              if (!validate(parsed)) throw new Error("Invalid context result");
              resolve(parsed);
            } catch (error) {
              reject(error);
            }
          });
        },
      );
      req.on("error", reject);
      req.end(body);
    });
  }
}

export function queryFailure(
  binding: Binding,
  callId: string,
  error: QueryResult["error"],
): QueryResult {
  return {
    version: 1,
    call_id: callId,
    binding,
    observation_id: "rio",
    status: "error",
    error,
    data: null,
    limitations: [],
    omitted_count: 0,
    next_cursor: null,
  };
}

function stable(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(stable).join(",")}]`;
  if (value && typeof value === "object")
    return `{${Object.entries(value)
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([k, v]) => `${JSON.stringify(k)}:${stable(v)}`)
      .join(",")}}`;
  return JSON.stringify(value) ?? "null";
}

/** One submitted turn, shared by every read-only domain and provider transport. */
export class ReadOnlyTurn {
  private readonly calls = new Map<
    string,
    { identity: string; result: Promise<QueryResult | null> }
  >();
  private readonly controller = new AbortController();
  constructor(
    readonly snapshot: ContextSnapshot,
    private readonly transport: QueryTransport,
  ) {}

  cancel(): void {
    this.controller.abort();
  }

  async query(
    callId: string,
    query: unknown,
    authorized: () => boolean,
    identityInput: unknown = query,
    qualify?: QualifyQueryResult,
  ): Promise<QueryResult | null> {
    if (this.controller.signal.aborted || !authorized()) return null;
    const binding = this.snapshot.binding;
    const identity = stable(identityInput);
    const previous = this.calls.get(callId);
    if (previous)
      return previous.identity === identity
        ? previous.result
        : queryFailure(binding, callId, "invalid_request");
    if (this.calls.size >= 3)
      return queryFailure(binding, callId, "budget_exceeded");
    const result = this.execute(callId, query, authorized, qualify);
    this.calls.set(callId, { identity, result });
    return result;
  }

  private async execute(
    callId: string,
    query: unknown,
    authorized: () => boolean,
    qualify?: QualifyQueryResult,
  ): Promise<QueryResult | null> {
    const binding = this.snapshot.binding;
    const request = { version: 1, call_id: callId, binding, query };
    if (!validateRequest(request))
      return queryFailure(binding, callId, "invalid_request");
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    let onCancel: () => void = () => {};
    const terminal = new Promise<QueryResult | null>((resolve) => {
      onCancel = () => {
        controller.abort();
        resolve(null);
      };
      this.controller.signal.addEventListener("abort", onCancel, {
        once: true,
      });
      timer = setTimeout(() => {
        controller.abort();
        resolve(queryFailure(binding, callId, "timeout"));
      }, 5000);
    });
    try {
      let transportFailed = false;
      const response = Promise.resolve()
        .then(() =>
          this.transport.query(request as QueryRequest, controller.signal),
        )
        .catch(() => {
          transportFailed = true;
          return {
            ...queryFailure(binding, callId, "unsupported"),
            status: "unavailable" as const,
            error: null,
            limitations: ["Current queried information is unavailable."],
          };
        });
      const result = await Promise.race([terminal, response]);
      if (this.controller.signal.aborted || !authorized() || !result)
        return null;
      const domain = query as QueryRequest["query"];
      const playerScoped =
        domain.kind === "cockpit" ||
        (domain.kind === "navigation" && domain.select !== "references");
      if (
        result.error !== "binding_changed" &&
        !(playerScoped ? playerMatches : missionMatches)(
          binding,
          result.binding,
        )
      )
        return queryFailure(binding, callId, "binding_changed");
      // Preserve transport, timeout and binding failures. Domain qualification is
      // part of this first completion, so duplicates never reevaluate freshness.
      const qualified =
        !transportFailed && result.error === null && qualify
          ? qualify(result)
          : result;
      return this.controller.signal.aborted || !authorized() ? null : qualified;
    } finally {
      if (timer) clearTimeout(timer);
      this.controller.signal.removeEventListener("abort", onCancel);
      controller.abort();
    }
  }
}
