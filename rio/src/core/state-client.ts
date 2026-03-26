import http from "node:http";
import type {
  EventFrame,
  SourceStatus,
  StateFrame,
  StatusFrame,
  StreamFrame,
  TelemetryFrame,
  UnifiedState,
} from "../contracts/generated-types";
import { createLogger } from "../logging";
import { reloadIpcToken } from "../transport/token";

export type {
  ArmamentState,
  CommsRadio,
  DcsBiosDeltaOp,
  DeltaChecksum,
  EngineData,
  EngineState,
  EventFrame,
  FlightControlsState,
  FlightPhaseName,
  FuelState,
  GearState,
  IdentityState,
  KinematicsState,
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
  TelemetryPhase,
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
const RECONNECT_BASE_MS = 3000;
const RECONNECT_MAX_MS = 30000;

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

export function buildStateContextPrompt(state: Readonly<UnifiedState>): string {
  const parts: string[] = [];

  const { phase, phase_confidence, kinematics } = state.snapshot;
  if (phase !== "unknown") {
    parts.push(
      `Flight phase: ${phase} (confidence: ${(phase_confidence * 100).toFixed(0)}%)`,
    );
  }

  const alt = kinematics.altitude_ft;
  const ip = state.instrument_panel;
  const panelIas =
    ip && "aircraft" in ip && ip.aircraft === "F-14"
      ? (ip.ias_kts ?? undefined)
      : undefined;
  const speed = kinematics.ias_kts ?? panelIas;
  const heading = kinematics.heading_rad;
  if (alt !== undefined || speed !== undefined || heading !== undefined) {
    const kinParts: string[] = [];
    if (alt !== undefined) kinParts.push(`alt ${alt}ft`);
    if (speed !== undefined) kinParts.push(`${speed}kts`);
    if (heading !== undefined) kinParts.push(`hdg ${heading}°`);
    parts.push(`Aircraft state: ${kinParts.join(", ")}`);
  }

  if (state.comms) {
    const { player, radios, recipients } = state.comms;
    if (player.callsign) {
      parts.push(`Player callsign: ${player.callsign}`);
    }
    if (radios.length > 0) {
      const radioInfo = radios
        .map((r, i) => `Radio ${i + 1}: ${r.frequencyMhz} MHz`)
        .join(", ");
      parts.push(radioInfo);
    }
    const rcptCount = Object.values(recipients).reduce(
      (sum, arr) => sum + (arr ? arr.length : 0),
      0,
    );
    if (rcptCount > 0) {
      parts.push(`Available recipients: ${rcptCount}`);
    }
  }

  if (state.identity?.aircraft_type) {
    parts.push(`Aircraft type: ${state.identity.aircraft_type}`);
  }

  if (state.power_state && state.power_state !== "unknown") {
    parts.push(
      state.power_state === "unpowered"
        ? "Power state: COLD & DARK (aircraft unpowered)"
        : "Power state: running",
    );
  }

  if (state.engine) {
    const engParts: string[] = [];
    if (state.engine.left?.rpm_pct != null) {
      engParts.push(`L-RPM ${state.engine.left.rpm_pct.toFixed(0)}%`);
    }
    if (state.engine.right?.rpm_pct != null) {
      engParts.push(`R-RPM ${state.engine.right.rpm_pct.toFixed(0)}%`);
    }
    if (state.engine.left?.tit_c != null) {
      engParts.push(`L-TIT ${state.engine.left.tit_c.toFixed(0)}°C`);
    }
    if (state.engine.right?.tit_c != null) {
      engParts.push(`R-TIT ${state.engine.right.tit_c.toFixed(0)}°C`);
    }
    if (engParts.length > 0) {
      parts.push(`Engines: ${engParts.join(", ")}`);
    }
  }

  if (state.fuel) {
    const fuelParts: string[] = [];
    if (state.fuel.total_lbs != null) {
      fuelParts.push(`${state.fuel.total_lbs.toFixed(0)} lbs`);
    }
    const ip = state.instrument_panel;
    if (ip && "aircraft" in ip && ip.aircraft === "F-14" && ip.warn_bingo) {
      fuelParts.push("BINGO");
    }
    if (fuelParts.length > 0) {
      parts.push(`Fuel: ${fuelParts.join(", ")}`);
    }
  }

  const sources = state.status;
  const connected: string[] = [];
  if (sources.dcsBios.connected) connected.push("DCS-BIOS");
  if (sources.vaicomState.connected) connected.push("VAICOM");
  if (connected.length > 0) {
    parts.push(`Data sources: ${connected.join(", ")}`);
  }

  if (parts.length === 0) return "";
  return `Current DCS state:\n${parts.join("\n")}`;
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
  private baseUrl: string;
  private token: string | null;
  private state: UnifiedState;
  private eventBuffer: BufferedEvent[] = [];
  private lastSeq: number | null = null;
  private request: http.ClientRequest | null = null;
  private connected = false;
  private shouldReconnect = true;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private reconnectDelay = RECONNECT_BASE_MS;

  private stateChangeCallback: StateChangeCallback | null = null;
  private frameCallback: FrameCallback | null = null;
  private eventCallback: EventCallback | null = null;
  private connectionCallback: ConnectionCallback | null = null;

  constructor(
    baseUrl: string = "http://127.0.0.1:7201",
    options?: { token?: string | null },
  ) {
    this.baseUrl = baseUrl;
    this.token = options?.token ?? null;
    this.state = CoreStateClient.defaultState();
  }

  static defaultState(): UnifiedState {
    const source = (): SourceStatus => ({
      connected: false,
      stale: true,
      epoch: 0,
    });
    return {
      version: "1.0.0",
      revision: 0,
      status: {
        dcsBios: source(),
        vaicomState: source(),
        vaicomEvents: source(),
        dcsLua: source(),
        rio: source(),
      },
      snapshot: {
        kinematics: {},
        phase: "unknown",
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
    this.shouldReconnect = true;
    this.startStream();
  }

  disconnect(): void {
    this.shouldReconnect = false;
    this.clearReconnectTimer();
    this.abortRequest();
    this.setConnected(false);
  }

  private startStream(): void {
    const streamUrl = new URL("/v1/stream", this.baseUrl);
    const headers: Record<string, string> = {
      Accept: "text/event-stream",
      "Cache-Control": "no-cache",
    };

    if (this.lastSeq !== null) {
      headers["Last-Event-ID"] = String(this.lastSeq);
    }

    if (this.token) {
      headers["Authorization"] = `Bearer ${this.token}`;
    }

    log.info(
      { url: streamUrl.href, lastSeq: this.lastSeq },
      "Connecting to SSE stream",
    );

    this.request = http.get(streamUrl, { headers }, (res) => {
      if (res.statusCode !== 200) {
        log.error({ statusCode: res.statusCode }, "HTTP error from SSE stream");
        res.destroy();
        this.scheduleReconnect();
        return;
      }

      this.setConnected(true);
      this.reconnectDelay = RECONNECT_BASE_MS;

      let buffer = "";
      res.setEncoding("utf-8");

      res.on("data", (chunk: string) => {
        buffer += chunk;
        buffer = this.drainBuffer(buffer);
      });

      res.on("end", () => {
        log.info("SSE stream ended");
        this.setConnected(false);
        this.scheduleReconnect();
      });

      res.on("error", (err) => {
        log.error({ err }, "SSE stream error");
        this.setConnected(false);
        this.scheduleReconnect();
      });
    });

    this.request.on("error", (err) => {
      log.error({ err }, "Connection error");
      this.setConnected(false);
      this.scheduleReconnect();
    });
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

    if (parsed.id !== undefined) {
      const seq = parseInt(parsed.id, 10);
      if (!Number.isNaN(seq)) {
        this.lastSeq = seq;
      }
    }

    let frame: StreamFrame;
    try {
      frame = JSON.parse(parsed.data) as StreamFrame;
    } catch (err) {
      log.error({ err }, "Failed to parse SSE data");
      return;
    }

    if (this.frameCallback) {
      this.frameCallback(frame);
    }

    this.handleFrame(frame);
  }

  private handleFrame(frame: StreamFrame): void {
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

    this.state.snapshot.kinematics = p.kinematics;
    this.state.controls = p.controls;
    this.state.armament = p.armament;
    this.state.instrument_panel = p.instrument_panel;
    this.state.snapshot.phase = p.phase.name;
    // Use phase.confidence over the redundant top-level phase_confidence
    this.state.snapshot.phase_confidence = p.phase.confidence;
    this.state.engine = p.engine;
    this.state.fuel = p.fuel;
    this.state.identity = p.identity;
    this.state.power_state = p.power_state;

    this.state.revision++;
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
      mission: comms.mission ?? {},
      player: comms.player ?? {},
      radios: comms.radios ?? [],
      recipients: comms.recipients ?? {},
    } as unknown as NonNullable<UnifiedState["comms"]>;

    this.state.revision++;
    this.notifyStateChange();
  }

  private handleEvent(frame: EventFrame): void {
    this.eventBuffer.push({ frame, receivedAt: Date.now() });

    while (this.eventBuffer.length > MAX_BUFFERED_EVENTS) {
      this.eventBuffer.shift();
    }

    if (this.eventCallback) {
      this.eventCallback(frame);
    }
  }

  private handleStatus(frame: StatusFrame): void {
    const { kind, source, message } = frame.payload;
    const isNoisy =
      kind === "source_epoch_changed" ||
      kind === "source_stale" ||
      kind === "source_connected";
    const statusMsg =
      `Status: ${kind}` +
      (source ? ` (${source})` : "") +
      (message ? ` — ${message}` : "");
    if (isNoisy) {
      log.debug(statusMsg);
    } else {
      log.info(statusMsg);
    }

    if (kind === "resync_required") {
      log.info("Resync required — fetching full state");
      this.fetchFullState().catch((err) => {
        log.error({ err }, "Resync fetch failed");
      });
    }
  }

  private fetchFullState(): Promise<void> {
    const stateUrl = new URL("/v1/state", this.baseUrl);
    const fetchHeaders: Record<string, string> = {};
    if (this.token) {
      fetchHeaders["Authorization"] = `Bearer ${this.token}`;
    }

    return new Promise((resolve) => {
      http
        .get(stateUrl, { headers: fetchHeaders }, (res) => {
          if (res.statusCode !== 200) {
            log.error(
              { statusCode: res.statusCode },
              "GET /v1/state returned HTTP error",
            );
            resolve();
            return;
          }

          let body = "";
          res.setEncoding("utf-8");
          res.on("data", (chunk: string) => {
            body += chunk;
          });
          res.on("end", () => {
            try {
              const fullState = normalizeUnifiedState(
                JSON.parse(body) as Record<string, unknown>,
              );
              this.state = fullState;
              this.notifyStateChange();
              log.info({ revision: fullState.revision }, "Full state synced");
            } catch (err) {
              log.error({ err }, "Failed to parse /v1/state response");
            }
            resolve();
          });
          res.on("error", () => resolve());
        })
        .on("error", (err) => {
          log.error({ err }, "Error fetching /v1/state");
          resolve();
        });
    });
  }

  private scheduleReconnect(): void {
    if (!this.shouldReconnect) return;
    this.clearReconnectTimer();

    const delay = this.reconnectDelay;
    this.reconnectDelay = Math.min(this.reconnectDelay * 1.5, RECONNECT_MAX_MS);

    log.info({ delayMs: delay }, "Reconnecting");
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      // Re-read token in case it was written after initial startup
      this.token = reloadIpcToken();
      this.startStream();
    }, delay);
  }

  private clearReconnectTimer(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
  }

  private abortRequest(): void {
    if (this.request) {
      this.request.destroy();
      this.request = null;
    }
  }

  private setConnected(value: boolean): void {
    if (this.connected === value) return;
    this.connected = value;
    if (this.connectionCallback) {
      this.connectionCallback(value);
    }
  }

  private notifyStateChange(): void {
    if (this.stateChangeCallback) {
      this.stateChangeCallback(this.state);
    }
  }
}
