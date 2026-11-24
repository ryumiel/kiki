import http from "node:http";
import type {
  ContextSnapshot,
  EventFrame,
  SourceStatus,
  StateFrame,
  StatusFrame,
  StreamFrame,
  TelemetryFrame,
  UnifiedState,
} from "../contracts/generated-types";
import { UNIFIED_STATE_VERSION } from "../contracts/index";
import { createLogger } from "../logging";
import { classifyConnectionFailure } from "../realtime/connection-error";
import { ReconnectBackoff } from "../transport/reconnect-backoff";
import { reloadIpcToken } from "../transport/token";
import {
  createContextEventValidator,
  createContextSnapshotValidator,
  createStateSchemaValidator,
} from "../validation/tool-schema";
import { playerMatches } from "./context";

/** Flat map of DCS-BIOS control values (matches UnifiedState["bios"]). */
export type BiosMap = { [k: string]: (boolean | number | string) | undefined };

export type {
  CommsRadio,
  DcsBiosDeltaOp,
  DeltaChecksum,
  DerivedState,
  EventFrame,
  FlightPhaseName,
  LuaSnapshot,
  MissionContext,
  NonNullPowerState,
  PlayerInfo,
  PowerState,
  RecipientInfo,
  SnapshotState,
  SourceEpoch,
  SourceStatus,
  StateCommsFrame,
  StateDeltaFrame,
  StateFrame,
  StatusFrame,
  StatusKind,
  StreamFrame,
  TelemetryFrame,
  TelemetryPayload,
  UnifiedState,
  WeaponStation,
} from "../contracts/generated-types";

export interface BufferedEvent {
  frame: EventFrame;
  receivedAt: number;
}

export type StateChangeCallback = (state: Readonly<UnifiedState>) => void;
export type FrameCallback = (frame: StreamFrame) => void;
export type EventCallback = (event: EventFrame) => void;
export type ConnectionCallback = (connected: boolean) => void;

const log = createLogger("rio:state-client");

const MAX_BUFFERED_EVENTS = 50;
const validateSnapshot = createStateSchemaValidator();
const validateContextSnapshot = createContextSnapshotValidator();
const validateContextEvent = createContextEventValidator();

interface ParsedSseEvent {
  id?: string;
  event?: string;
  data?: string;
}

export function parseSseEvent(eventText: string): ParsedSseEvent {
  const result: ParsedSseEvent = {};
  const dataLines: string[] = [];

  for (const line of eventText.split("\n")) {
    const trimmed = line.replace(/\r$/, "");
    if (trimmed.startsWith("id:")) {
      result.id = trimmed.slice(3).trim();
    } else if (trimmed.startsWith("event:")) {
      result.event = trimmed.slice(6).trim();
    } else if (trimmed.startsWith("data:")) {
      dataLines.push(trimmed.slice(5).trimStart());
    }
  }

  if (dataLines.length > 0) {
    result.data = dataLines.join("\n");
  }

  return result;
}

export { buildStateContextPrompt } from "./cockpit-context";

// Epoch updates do not require snapshots; source-health changes do.
function isSourceHealthStatus(frame: StreamFrame): boolean {
  return (
    frame.type === "status" &&
    (frame.payload.kind === "source_connected" ||
      frame.payload.kind === "source_stale")
  );
}

export function normalizeUnifiedState(
  state: Record<string, unknown>,
): UnifiedState {
  // The HTTP response matches UnifiedState directly: comms is absent (not null)
  // when VAICOM has never connected, and typed when present.
  const raw = state as unknown as UnifiedState;
  return { ...raw, comms: raw.comms ?? undefined };
}

export class CoreStateClient {
  private latestContext: ContextSnapshot | null = null;
  private contextEventSequence: number | null = null;
  private baseUrl: string;
  private token: string | null;
  private state: UnifiedState;
  private eventBuffer: BufferedEvent[] = [];
  private lastSeq: number | null = null;
  private request: http.ClientRequest | null = null;
  private synchronized = false;
  private snapshotRequest: http.ClientRequest | null = null;
  private bufferedFrames: { frame: StreamFrame; sequence: number | null }[] =
    [];
  private explicitToken = false;
  private connected = false;
  private readonly backoff = new ReconnectBackoff({
    logger: log,
    // 10s stability gate (#87): flapping SSE reconnects within the window
    // preserve their escalated delay. A fresh stream must survive 10s
    // without a drop before markStable() resets currentDelay to baseMs.
    // See ReconnectBackoff.markStable for semantics.
    stabilityMs: 10_000,
  });
  private lastError: string | null = null;
  private lastErrorFatal = false;

  private stateChangeCallback: StateChangeCallback | null = null;
  private frameCallback: FrameCallback | null = null;
  private eventCallback: EventCallback | null = null;
  private connectionCallback: ConnectionCallback | null = null;

  constructor(baseUrl: string, options?: { token?: string | null }) {
    this.baseUrl = baseUrl;
    this.token = options?.token ?? null;
    this.explicitToken = options?.token != null;
    this.state = CoreStateClient.defaultState();
  }

  static defaultState(): UnifiedState {
    const source = (): SourceStatus => ({
      connected: false,
      stale: true,
      epoch: 0,
    });
    return {
      version: UNIFIED_STATE_VERSION,
      revision: 0,
      status: {
        dcs_bios: source(),
        vaicom_state: source(),
        vaicom_events: source(),
        dcs_lua: source(),
        rio: source(),
      },
      snapshot: {
        phase: "",
        phase_confidence: 0,
      },
      bios: {},
      gauges: {
        source: null,
        outputs: [],
        unavailable_reason: "No telemetry received",
      },
      lua: {},
      derived: {
        power_state: "unknown",
        phase: "",
        phase_confidence: 0,
      },
    };
  }

  getState(): Readonly<UnifiedState> {
    return this.state;
  }

  getRecentEvents(maxAgeMs?: number): readonly BufferedEvent[] {
    if (maxAgeMs === undefined) return this.eventBuffer;
    const cutoff = Date.now() - maxAgeMs;
    return this.eventBuffer.filter((e) => e.receivedAt >= cutoff);
  }

  isConnected(): boolean {
    return this.connected;
  }

  isSynchronized(): boolean {
    return this.connected && this.synchronized;
  }

  getStatus(): {
    connected: boolean;
    error: string | null;
    fatal: boolean;
  } {
    return {
      connected: this.connected,
      error: this.lastError,
      fatal: this.lastErrorFatal,
    };
  }

  getLastSeq(): number | null {
    return this.lastSeq;
  }

  onStateChanged(cb: StateChangeCallback): void {
    this.stateChangeCallback = cb;
  }

  onFrame(cb: FrameCallback): void {
    this.frameCallback = cb;
  }

  onEventReceived(cb: EventCallback): void {
    this.eventCallback = cb;
  }

  onConnectionChanged(cb: ConnectionCallback): void {
    this.connectionCallback = cb;
  }

  connect(): void {
    if (!this.explicitToken) this.token = reloadIpcToken();
    // Tear down any in-flight request from a prior lifecycle before starting
    // a new stream. Without this, a racing abortRequest could leak a
    // concurrent startStream() response when the prior request eventually
    // completes, producing two SSE streams and duplicated callbacks. Mirrors
    // the xai-realtime.ts teardown sequence.
    //
    // backoff.resume() cancels any pending reconnect timer as part of its
    // contract; it does NOT reset the stored delay, preserving exponential
    // backoff across a caller-driven reconnect mid-cycle. The stored delay
    // is only reset via (a) backoff.markStable() on the HTTP 200 success
    // path, (b) backoff.stop() in disconnect(), or (c) backoff.stop() in
    // markFatal().
    this.backoff.resume();
    this.abortRequest();

    // Reset fatal-latch state on every entry so manual reconnect after a
    // fatal works cleanly.
    this.lastErrorFatal = false;
    this.lastError = null;
    this.startStream();
  }

  disconnect(): void {
    this.backoff.stop();
    this.abortRequest();
    this.setConnected(false);
    this.lastError = null;
    this.lastErrorFatal = false;
  }

  private startStream(): void {
    // Defense-in-depth: scheduleStreamRetry()'s backoff callback calls this
    // directly (not via connect()), so a stray retry after fatal must not
    // re-enter the http stack. markFatal() calls backoff.stop() which
    // cancels the pending timer, so in practice this guard should never
    // fire — but a future code path change could regress it.
    if (this.lastErrorFatal) return;

    // Each stream owns its snapshot and buffered frames. Automatic retries
    // must discard an unfinished snapshot just like an explicit reconnect.
    this.abortRequest();

    const streamUrl = new URL("/v1/stream", this.baseUrl);
    const headers: Record<string, string> = {
      Accept: "text/event-stream",
      "Cache-Control": "no-cache",
    };

    if (this.lastSeq !== null) {
      headers["Last-Event-ID"] = String(this.lastSeq);
    }

    if (this.token) {
      headers.Authorization = `Bearer ${this.token}`;
    }

    log.info(
      { url: streamUrl.href, lastSeq: this.lastSeq },
      "Connecting to SSE stream",
    );

    // Capture the request in a local and use `req !== this.request` as a
    // stale-lifecycle identity guard in every handler. Without this, a late
    // event from a prior lifecycle (e.g. request.on('error') fired from a
    // destroy() in abortRequest(), or a res.on('end') queued before a
    // rapid reconnect) can mutate the new lifecycle's state — flipping
    // connected, arming ghost reconnect timers, or leaking frame callbacks
    // to a disconnected consumer. Mirrors the stale-guard pattern needed
    // because node:http does not surface per-request identity at emit time.
    const req = http.get(streamUrl, { headers }, (res) => {
      // Lifecycle race: the response callback can be queued before an
      // abortRequest() runs. Reject the response outright if we're no
      // longer the active request.
      if (req !== this.request) {
        res.destroy();
        return;
      }

      if (res.statusCode !== 200) {
        const status = res.statusCode ?? 0;
        // Call the shared classifier for the reason string (consistent log
        // format with xai-realtime), but use a caller-local fatal set.
        // Core returns HTTP 400 for transient SSE registration failures
        // (crates/kiki-api/src/server.rs:348-360), so we must NOT inherit
        // the classifier's 400/410 fatal defaults — only 401/403 are fatal
        // here. Auth middleware at server.rs:237-265 returns 401 only.
        const { reason } = classifyConnectionFailure({ status });
        let fatal = status === 401 || status === 403;

        // Token-rotation carve-out: on 401, reload the token once. If the
        // operator rotated the IPC token while rio was running, the file on
        // disk will differ from this.token — adopt the new value and retry
        // transiently rather than latching fatal. Only mark fatal when the
        // token is unchanged (genuine auth mismatch).
        if (fatal && status === 401 && !this.explicitToken) {
          const freshToken = reloadIpcToken();
          if (freshToken !== this.token) {
            log.warn(
              { status },
              "401 with stale token; reloading and retrying",
            );
            this.token = freshToken;
            fatal = false;
          }
        }

        if (fatal) {
          // Do NOT log.error here — markFatal() emits a single error log
          // with the classified reason (which already encodes the status,
          // e.g. "HTTP 401 Unauthorized"). Pre-logging would produce
          // duplicate error lines for a single fatal failure. Mirrors the
          // xai-realtime.ts:333-335 pattern.
          //
          // Ordering invariant: set the fatal latch BEFORE destroying the
          // response. res.destroy() may schedule a deferred 'error' or
          // 'close' emission on the underlying ClientRequest, which would
          // hit request.on('error') on the next tick. The fatal-latch guards
          // in those handlers rely on this.lastErrorFatal being true at the
          // time they run; calling markFatal() first guarantees that.
          this.markFatal(reason);
          res.destroy();
          return;
        }

        log.warn({ status, reason }, "Transient SSE error");
        // Fire setConnected(false) before scheduling the reconnect so a
        // previously-connected stream that hits a transient non-200 on
        // reconnect signals "disconnected" to consumers. Dedupe in
        // setConnected() makes this a no-op on the first-attempt-fail path.
        this.setConnected(false);
        res.destroy();
        this.scheduleStreamRetry();
        return;
      }

      this.setConnected(true);
      void this.fetchFullState();
      // Capture the 200-received timestamp in closure scope so end/error/
      // close handlers on this response can compute `connectedDurationMs`.
      // Closure (not instance field) survives the stale-lifecycle guard
      // `req !== this.request` check without cross-cycle contamination:
      // each successful 200 creates its own `connectedAt`, scoped to that
      // request's handlers. See #87 for the observability rationale.
      const connectedAt = Date.now();
      this.backoff.markStable();

      let buffer = "";
      res.setEncoding("utf-8");

      res.on("data", (chunk: string) => {
        if (req !== this.request || !this.connected || this.lastErrorFatal)
          return;
        buffer += chunk;
        if (buffer.length > 1024 * 1024) {
          req.destroy(new Error("SSE buffer limit"));
          return;
        }
        buffer = this.drainBuffer(buffer);
      });

      res.on("end", () => {
        if (req !== this.request) return;
        if (this.lastErrorFatal) return;
        log.info(
          { connectedDurationMs: Date.now() - connectedAt },
          "SSE stream ended",
        );
        this.setConnected(false);
        this.scheduleStreamRetry();
      });

      res.on("error", (err) => {
        if (req !== this.request) return;
        if (this.lastErrorFatal) return;
        log.error(
          { err, connectedDurationMs: Date.now() - connectedAt },
          "SSE stream error",
        );
        this.setConnected(false);
        this.scheduleStreamRetry();
      });

      res.on("close", () => {
        if (req !== this.request) return;
        if (this.lastErrorFatal) return;
        // 'close' normally fires after 'end' or 'error' — those handlers already
        // ran setConnected(false), so this short-circuits. The guard only falls
        // through in the half-close case where neither 'end' nor 'error' preceded
        // 'close' and connected is still true (e.g., server-side hard reset that
        // the HTTP parser does not surface). The backoff pending-timer dedup
        // would also catch the double-fire, but this avoids a misleading
        // "half-close detected" warn log on the normal close-after-end path.
        if (!this.connected) return;
        log.warn(
          { connectedDurationMs: Date.now() - connectedAt },
          "SSE response closed without end or error (half-close detected)",
        );
        this.setConnected(false);
        this.scheduleStreamRetry();
      });
    });

    this.request = req;

    req.on("error", (err) => {
      if (req !== this.request) return;
      if (this.lastErrorFatal) return;
      log.error({ err }, "Connection error");
      this.setConnected(false);
      this.scheduleStreamRetry();
    });
  }

  private markFatal(reason: string): void {
    // Idempotent: a racing second event (e.g., request.on('error') after
    // res.destroy(), or a stray duplicate fire) must not overwrite the
    // original reason, spam the error log, or re-mutate state. First fatal
    // wins.
    if (this.lastErrorFatal) return;

    this.backoff.stop();
    // Direct field mutation rather than setConnected(false): setConnected's
    // dedupe guard (if (this.connected === value) return) would skip firing
    // the callback when connected is already false (e.g., first-attempt-fail
    // path where we never opened the stream). Fire the callback explicitly
    // below so consumers reliably see the fatal transition.
    this.connected = false;
    this.synchronized = false;
    this.lastError = reason;
    this.lastErrorFatal = true;
    this.invalidateGaugeReadings("Core connection failed");
    log.error(
      { reason },
      "Fatal CoreStateClient connection error — reconnect loop abandoned",
    );
    if (this.connectionCallback) this.connectionCallback(false);
  }

  private drainBuffer(buffer: string): string {
    let idx = buffer.indexOf("\n\n");
    while (idx !== -1) {
      const eventText = buffer.slice(0, idx);
      buffer = buffer.slice(idx + 2);
      if (eventText.trim()) {
        this.processRawEvent(eventText);
      }
      idx = buffer.indexOf("\n\n");
    }
    return buffer;
  }

  private processRawEvent(eventText: string): void {
    const parsed = parseSseEvent(eventText);
    if (!parsed.data) return;

    let sequence: number | null = null;
    if (parsed.id !== undefined) {
      const seq = parseInt(parsed.id, 10);
      if (!Number.isNaN(seq)) {
        sequence = seq;
      }
    }

    let frame: StreamFrame;
    try {
      frame = JSON.parse(parsed.data) as StreamFrame;
    } catch (err) {
      log.error({ err }, "Failed to parse SSE data");
      return;
    }

    if (
      isSourceHealthStatus(frame) ||
      (frame.type === "status" && frame.payload.kind === "resync_required")
    ) {
      this.synchronized = false;
      this.invalidateGaugeReadings("Core state synchronization pending");
    }

    // Lifecycle is a barrier even while an older full-state response is in
    // flight. Fence the conversation before delivering any later data callback.
    if (frame.type === "event" && frame.payload.kind === "context_event") {
      this.applyContextEvent(frame);
    }

    if (this.frameCallback) {
      this.frameCallback(frame);
    }

    if (this.snapshotRequest) {
      if (this.bufferedFrames.length >= 512) {
        this.request?.destroy(new Error("State resync backlog limit"));
        return;
      }
      this.bufferedFrames.push({ frame, sequence });
    } else {
      this.handleFrame(frame);
      if (sequence !== null) this.lastSeq = sequence;
    }
  }

  private handleFrame(frame: StreamFrame): void {
    if (this.lastErrorFatal) return;
    if (
      this.latestContext &&
      (frame.type === "telemetry" || frame.type === "state")
    ) {
      if (!playerMatches(frame.binding, this.latestContext.binding)) return;
      if (
        frame.snapshot_seq !== null &&
        frame.snapshot_seq < this.state.revision
      )
        return;
    }
    switch (frame.type) {
      case "telemetry":
        this.handleTelemetry(frame);
        break;
      case "state":
        if (frame.payload.kind === "comms") {
          this.handleCommsState(frame);
        }
        // dcs_bios_delta frames are per-client subscription payloads;
        // they do not carry comms data and must not wipe comms state.
        break;
      case "event":
        this.handleEvent(frame);
        break;
      case "status":
        this.handleStatus(frame);
        break;
    }
  }

  private handleTelemetry(frame: TelemetryFrame): void {
    const p = frame.payload;

    this.state.bios = p.bios;
    this.state.gauges = p.gauges ?? {
      source: null,
      outputs: [],
      unavailable_reason: "Core did not provide reconstructed readings",
    };
    this.state.lua = p.lua;
    this.state.derived = p.derived;
    // Mirror derived.phase into snapshot.phase so the SnapshotResponse
    // shape served by `/v1/state` stays in sync after streaming updates.
    // Both fields hold the same PascalCase FlightPhaseName string.
    this.state.snapshot.phase = p.derived.phase;
    this.state.snapshot.phase_confidence = p.derived.phase_confidence;

    this.state.revision = this.latestContext
      ? (frame.snapshot_seq ?? this.state.revision + 1)
      : this.state.revision + 1;
    this.notifyStateChange();
  }

  private handleCommsState(frame: StateFrame): void {
    if (frame.payload.kind !== "comms") return;
    const comms = frame.payload.comms;

    // null comms means server-side serialization failure — keep previous state
    // rather than wiping known-good comms data on a transient error.
    if (!comms) {
      if (comms === null) {
        log.warn(
          "Received null comms in state frame (server serialization error); ignoring",
        );
      }
      return;
    }

    // Stream frame comms payload has the same wire shape as UnifiedState.comms
    // (both produced by Rust comms_response_data()). Loose stream-frame schema
    // typing is tracked in docs/tech-debt/stream-comms-schema-loose-typing.md.
    this.state.comms = {
      ...(comms.roster_observed === undefined
        ? {}
        : { roster_observed: comms.roster_observed }),
      mission: comms.mission ?? {},
      player: comms.player ?? {},
      radios: comms.radios ?? [],
      recipients: comms.recipients ?? {},
    } as unknown as NonNullable<UnifiedState["comms"]>;

    this.state.revision = this.latestContext
      ? (frame.snapshot_seq ?? this.state.revision + 1)
      : this.state.revision + 1;
    this.notifyStateChange();
  }

  private handleEvent(frame: EventFrame): void {
    if (frame.payload.kind === "context_event") return;
    this.eventBuffer.push({ frame, receivedAt: Date.now() });

    while (this.eventBuffer.length > MAX_BUFFERED_EVENTS) {
      this.eventBuffer.shift();
    }

    if (this.eventCallback) {
      this.eventCallback(frame);
    }
  }

  private applyContextEvent(frame: EventFrame): void {
    const payload = frame.payload;
    const { kind: _kind, observed_at: _observed, ...envelope } = payload;
    if (!validateContextEvent(envelope)) return;
    // Radio and lifecycle publications share one context sequence. Advance it
    // for both, so interleaved radio captures do not look like missing snapshots.
    if ((payload.event as { kind?: string })?.kind === "radio") {
      const sequence = payload.event_sequence as number;
      if (
        payload.core_instance_id !==
          this.latestContext?.binding.core_instance_id ||
        (this.contextEventSequence !== null &&
          sequence <= this.contextEventSequence)
      )
        return;
      if (
        this.contextEventSequence !== null &&
        sequence !== this.contextEventSequence + 1
      ) {
        this.synchronized = false;
        void this.fetchFullState(frame.snapshot_seq ?? 0);
      }
      this.contextEventSequence = sequence;
      return;
    }
    const event = payload.event as
      | { kind?: unknown; snapshot?: unknown }
      | undefined;
    const sequence = payload.event_sequence;
    if (
      payload.version !== 1 ||
      !Number.isSafeInteger(sequence) ||
      (sequence as number) < 0 ||
      event?.kind !== "snapshot" ||
      !validateContextSnapshot(event.snapshot)
    )
      return;
    const snapshot = event.snapshot as ContextSnapshot;
    if (payload.core_instance_id !== snapshot.binding.core_instance_id) return;
    const previous = this.latestContext;
    if (
      previous?.binding.core_instance_id === snapshot.binding.core_instance_id
    ) {
      if (
        snapshot.binding.generation < previous.binding.generation ||
        (snapshot.binding.generation === previous.binding.generation &&
          snapshot.binding.player_revision <
            previous.binding.player_revision) ||
        (this.contextEventSequence !== null &&
          (sequence as number) <= this.contextEventSequence)
      )
        return;
      if (
        this.contextEventSequence !== null &&
        sequence !== this.contextEventSequence + 1
      ) {
        this.synchronized = false;
        void this.fetchFullState(frame.snapshot_seq ?? 0);
      }
    }
    this.contextEventSequence = sequence as number;
    this.latestContext = snapshot;
    if (!playerMatches(previous?.binding, snapshot.binding)) {
      const empty = CoreStateClient.defaultState();
      this.state = {
        ...empty,
        revision: frame.snapshot_seq ?? this.state.revision,
        context: snapshot,
      };
      this.eventBuffer = [];
    } else {
      this.state.context = snapshot;
      if (previous?.reference_revision !== snapshot.reference_revision) {
        this.state.comms = undefined;
      }
      this.state.revision = Math.max(
        this.state.revision,
        frame.snapshot_seq ?? 0,
      );
    }
    for (const source of snapshot.sources) {
      if (source.source_id in this.state.status) {
        const key = source.source_id as keyof UnifiedState["status"];
        this.state.status[key] = {
          ...this.state.status[key],
          connected: source.connected,
          stale: source.stale,
        };
      }
    }
    this.notifyStateChange();
  }

  private handleStatus(frame: StatusFrame): void {
    const { kind, source, message } = frame.payload;
    const healthBarrier = isSourceHealthStatus(frame);
    const isNoisy = healthBarrier || kind === "source_epoch_changed";
    const statusMsg =
      `Status: ${kind}` +
      (source ? ` (${source})` : "") +
      (message ? ` — ${message}` : "");
    if (isNoisy) {
      log.debug(statusMsg);
    } else {
      log.info(statusMsg);
    }

    if (kind === "resync_required" || healthBarrier) {
      log.info("Resync required — fetching full state");
      this.fetchFullState(frame.snapshot_seq ?? 0).catch((err) => {
        log.error({ err }, "Resync fetch failed");
      });
    }
  }

  private fetchFullState(minimumRevision = 0): Promise<void> {
    if (this.snapshotRequest) return Promise.resolve();
    this.synchronized = false;
    this.invalidateGaugeReadings("Core state synchronization pending");
    const stream = this.request;
    // Receipt before this request is a coverage barrier even when a source
    // changes with wall-clock time without advancing the world-model revision.
    const coveredBarrierFrames = new Set(
      this.bufferedFrames.map(({ frame }) => frame),
    );
    const headers: Record<string, string> = {};
    if (this.token) headers.Authorization = `Bearer ${this.token}`;
    return new Promise((resolve) => {
      const req = http.get(
        new URL("/v1/state", this.baseUrl),
        { headers },
        (res) => {
          let body = "";
          res.setEncoding("utf-8");
          res.on("data", (chunk: string) => {
            body += chunk;
            if (body.length > 4 * 1024 * 1024)
              req.destroy(new Error("Snapshot limit exceeded"));
          });
          res.on("end", () => {
            if (
              req !== this.snapshotRequest ||
              stream !== this.request ||
              !this.connected ||
              this.lastErrorFatal
            ) {
              resolve();
              return;
            }
            this.snapshotRequest = null;
            try {
              if (res.statusCode !== 200)
                throw new Error(`Snapshot HTTP ${res.statusCode}`);
              const raw = JSON.parse(body) as Record<string, unknown>;
              if (!validateSnapshot(raw))
                throw new Error("Invalid Core snapshot");
              const snapshot = normalizeUnifiedState(raw);
              if (snapshot.revision < minimumRevision)
                throw new Error("Core snapshot predates source transition");
              const snapshotRevision = snapshot.revision;
              // Reconcile known later source transitions before publishing any
              // snapshot or draining telemetry/events to consumers. Retain the
              // queue and its acknowledgement barrier for the next snapshot.
              const requiredRevision = this.bufferedFrames.reduce(
                (revision, { frame }) =>
                  isSourceHealthStatus(frame) ||
                  (frame.type === "status" &&
                    frame.payload.kind === "resync_required")
                    ? Math.max(revision, frame.snapshot_seq ?? 0)
                    : revision,
                snapshotRevision,
              );
              const snapshotCoversBarrier = (frame: StreamFrame): boolean => {
                if (frame.type !== "status") return true;
                const healthBarrier = isSourceHealthStatus(frame);
                if (!healthBarrier && frame.payload.kind !== "resync_required")
                  return true;
                if ((frame.snapshot_seq ?? 0) > snapshotRevision) return false;
                if (coveredBarrierFrames.has(frame)) return true;
                if (!healthBarrier || frame.snapshot_seq == null) return false;
                if (frame.snapshot_seq < snapshotRevision) return true;
                const source = frame.payload.source;
                const status =
                  snapshot.status[source as keyof typeof snapshot.status];
                if (!status) return false;
                switch (frame.payload.kind) {
                  case "source_stale":
                    return status.stale;
                  case "source_connected":
                    return status.connected && !status.stale;
                  default:
                    return false;
                }
              };
              if (
                this.bufferedFrames.some(
                  ({ frame }) => !snapshotCoversBarrier(frame),
                )
              ) {
                void this.fetchFullState(requiredRevision);
                resolve();
                return;
              }
              const newest = this.latestContext;
              // Context-only sources have no generic health status frame. A
              // snapshot must cover their latest accepted health observation,
              // without making ordinary telemetry progress a resync barrier.
              const uncoveredContextHealth = this.bufferedFrames.some(
                ({ frame }) => {
                  if (
                    !newest ||
                    frame.type !== "event" ||
                    frame.payload.kind !== "context_event" ||
                    coveredBarrierFrames.has(frame) ||
                    (frame.snapshot_seq != null &&
                      frame.snapshot_seq < snapshotRevision)
                  )
                    return false;
                  const event = frame.payload.event as
                    | { snapshot?: unknown }
                    | undefined;
                  if (event?.snapshot !== newest) return false;
                  const sources = snapshot.context?.sources;
                  return (
                    !sources ||
                    sources.length !== newest.sources.length ||
                    newest.sources.some(
                      (source) =>
                        !sources.some(
                          (candidate) =>
                            candidate.source_id === source.source_id &&
                            candidate.connected === source.connected &&
                            candidate.stale === source.stale,
                        ),
                    )
                  );
                },
              );
              if (
                newest &&
                (uncoveredContextHealth ||
                  !snapshot.context ||
                  snapshot.context.binding.core_instance_id !==
                    newest.binding.core_instance_id ||
                  snapshot.context.binding.generation <
                    newest.binding.generation ||
                  (snapshot.context.binding.generation ===
                    newest.binding.generation &&
                    snapshot.context.binding.player_revision <
                      newest.binding.player_revision) ||
                  snapshot.context.reference_revision <
                    newest.reference_revision)
              ) {
                void this.fetchFullState(
                  Math.max(requiredRevision, this.state.revision),
                );
                resolve();
                return;
              }
              this.state = snapshot;
              if (snapshot.context) this.latestContext = snapshot.context;
              const frames = this.bufferedFrames;
              this.bufferedFrames = [];
              for (const entry of frames) {
                // Consumer callbacks can initiate another synchronization.
                // Preserve its barrier and acknowledgement order during drain.
                if (this.snapshotRequest) {
                  this.bufferedFrames.push(entry);
                  continue;
                }
                const { frame, sequence } = entry;
                // Every buffered synchronization status is represented by this
                // snapshot; replay only ordinary statuses and newer state.
                // Applied lane progress does not expand snapshot coverage.
                if (
                  frame.type === "event" ||
                  (frame.type === "status" &&
                    !isSourceHealthStatus(frame) &&
                    frame.payload.kind !== "resync_required") ||
                  (frame.snapshot_seq ?? 0) > snapshotRevision
                )
                  this.handleFrame(frame);
                // Older state frames are already represented by the snapshot;
                // transient events are acknowledged only after delivery.
                if (sequence !== null) this.lastSeq = sequence;
              }
              this.synchronized = !this.snapshotRequest;
              this.notifyStateChange();
            } catch (error) {
              log.error({ err: error }, "State resync failed");
              this.request?.destroy(new Error("State resync failed"));
            }
            resolve();
          });
          res.on("error", failSnapshot);
          res.on("aborted", () =>
            failSnapshot(new Error("Snapshot response aborted")),
          );
          res.on("close", () =>
            failSnapshot(
              new Error("Snapshot response closed before completion"),
            ),
          );
        },
      );
      const failSnapshot = (error: Error): void => {
        // A successful end or a replacement stream has already released
        // ownership. Late close/error events must not invalidate its state.
        if (this.snapshotRequest === req) {
          this.snapshotRequest = null;
          req.destroy();
          if (stream === this.request) {
            this.bufferedFrames = [];
            this.setConnected(false);
            stream?.destroy(error);
            this.scheduleStreamRetry();
          }
        }
        resolve();
      };
      this.snapshotRequest = req;
      req.setTimeout(5000, () => failSnapshot(new Error("Snapshot timeout")));
      req.on("error", failSnapshot);
      req.on("close", () =>
        failSnapshot(new Error("Snapshot request closed before completion")),
      );
    });
  }

  /**
   * Single source of truth for arming a stream-retry after a transient
   * failure. Called from all five transient paths in startStream()
   * (non-200, end, error, close half-close, req error). Delegates timer
   * lifecycle, dedup, escalation, and jitter to ReconnectBackoff; owns
   * only the site-specific concern of reloading the IPC token and
   * invoking startStream() on fire.
   */
  private scheduleStreamRetry(): void {
    this.backoff.schedule(() => {
      // Re-read token in case it was written after initial startup.
      // reloadIpcToken() can throw on a transient file-read failure; the
      // backoff's try/catch around fn absorbs the throw and reschedules
      // with the already-escalated delay.
      if (!this.explicitToken) this.token = reloadIpcToken();
      this.startStream();
    });
  }

  private abortRequest(): void {
    this.invalidateGaugeReadings("Core connection is restarting");
    this.synchronized = false;
    this.bufferedFrames = [];
    const snapshot = this.snapshotRequest;
    this.snapshotRequest = null;
    snapshot?.destroy();
    if (this.request) {
      // Detach all listeners BEFORE destroy so any deferred 'error'/'close'
      // emitted by the destroyed ClientRequest cannot re-enter scheduleStreamRetry
      // or setConnected via the stale error handler. Add a no-op 'error'
      // listener before destroy to absorb the abort-induced async 'error'
      // that node:http emits on next tick — without this, an unhandled
      // 'error' event would crash the process. Mirrors the xai-realtime.ts
      // pattern at :281-285 for ws terminate-during-CONNECTING teardown.
      //
      // Nulling this.request immediately after destroy is what makes the
      // stale-lifecycle `req !== this.request` guards in startStream() work:
      // any handler that survives this teardown (e.g. the res data/end/error
      // closures, which we cannot reach from here because res is scoped
      // inside the http.get callback) will observe this.request !== req
      // and early-return.
      this.request.removeAllListeners();
      this.request.on("error", () => {});
      this.request.destroy();
      this.request = null;
    }
  }

  private setConnected(value: boolean): void {
    // Post-fatal latch: once the client is fatally failed, nothing may flip
    // connected back to true. A stray frame arriving in the data handler
    // between markFatal() and res.destroy() taking effect must not re-signal
    // "connected" to consumers. Fatal → false is still allowed for cleanup.
    if (this.lastErrorFatal && value === true) return;
    if (!value) this.invalidateGaugeReadings("Core connection lost");
    if (this.connected === value) return;
    if (!value) this.synchronized = false;
    this.connected = value;
    if (this.connectionCallback) {
      this.connectionCallback(value);
    }
  }

  private invalidateGaugeReadings(reason: string): void {
    const gauges = this.state.gauges;
    if (
      !gauges?.outputs.some(
        (output) => output.reading != null || output.categorical_state != null,
      )
    )
      return;
    this.state.gauges = {
      ...gauges,
      unavailable_reason: reason,
      outputs: gauges.outputs.map((output) => ({
        ...output,
        reading: null,
        categorical_state: null,
        reading_bracket: null,
        status: "unavailable",
        reason,
      })),
    };
    this.notifyStateChange();
  }

  private notifyStateChange(): void {
    if (this.stateChangeCallback) {
      this.stateChangeCallback(this.state);
    }
  }
}
