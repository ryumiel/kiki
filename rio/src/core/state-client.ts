import http from "node:http";

export interface SourceEpoch {
  dcsBios: number;
  vaicom: number;
  dcsLua: number;
}

interface BaseFrame {
  schemaVersion: string;
  seq: number;
  snapshotSeq: number | null;
  observedAt: string | null;
  sourceEpoch: SourceEpoch;
}

export interface TelemetryPhase {
  name: string;
  confidence: number;
}

export interface TelemetryPayload {
  kinematics?: KinematicsState;
  engine?: EngineState;
  fuel?: FuelState;
  controls?: FlightControlsState;
  systems?: SystemsState;
  warnings?: WarningsState;
  armament?: ArmamentState;
  identity?: IdentityState;
  power_state?: PowerState;
  phase?: TelemetryPhase;
  phase_confidence?: number;
}

export interface TelemetryFrame extends BaseFrame {
  type: "telemetry";
  payload: TelemetryPayload;
}

export interface StateCommsFrame extends BaseFrame {
  type: "state";
  payload: {
    kind: "comms";
    comms: CommsState | null;
  };
}

export interface DcsBiosDeltaOp {
  op: "upsert" | "remove";
  id: string;
  value?: unknown;
}

export interface DeltaChecksum {
  algo: string;
  value: string;
}

export interface StateDeltaFrame extends BaseFrame {
  type: "state";
  payload: {
    kind: "dcs_bios_delta";
    version: string;
    aircraft: string;
    seq: number;
    snapshotSeq: number | null;
    epoch: number;
    observedAt: string | null;
    ops: DcsBiosDeltaOp[];
    checksum: DeltaChecksum | null;
  };
}

export type StateFrame = StateCommsFrame | StateDeltaFrame;

export interface EventFrame extends BaseFrame {
  type: "event";
  payload: {
    kind: string;
    observedAt: string;
    [key: string]: unknown;
  };
}

export type StatusKind =
  | "resync_required"
  | "source_connected"
  | "source_stale"
  | "source_epoch_changed";

export interface StatusFrame extends BaseFrame {
  type: "status";
  payload: {
    kind: StatusKind;
    source?: string;
    message?: string;
  };
}

export type StreamFrame =
  | TelemetryFrame
  | StateFrame
  | EventFrame
  | StatusFrame;

export interface SourceStatus {
  connected: boolean;
  stale: boolean;
  epoch: number;
  lastSeenAt: string | null;
}

export interface CommsRadio {
  frequencyMhz: number;
  [key: string]: unknown;
}

export interface Recipient {
  id_: number;
  [key: string]: unknown;
}

export interface CommsState {
  mission: Record<string, unknown>;
  player: Record<string, unknown>;
  radios: CommsRadio[];
  recipients: Record<string, Recipient[]>;
}

export interface EngineData {
  rpm_pct?: number | null;
  tit_c?: number | null;
  ff_kgs?: number | null;
  rpm_indicated?: number | null;
  tit_indicated?: number | null;
  nozzle_pos?: number | null;
  afterburner_zone?: number | null;
  afterburner_l?: boolean | null;
  afterburner_r?: boolean | null;
}

export interface EngineState {
  left?: EngineData;
  right?: EngineData;
}

export interface FuelState {
  total_lbs?: number | null;
  internal_kg?: number | null;
  external_kg?: number | null;
  bingo_lbs?: number | null;
  warn_bingo?: boolean | null;
  warn_fuel_low_l?: boolean | null;
  warn_fuel_low_r?: boolean | null;
}

export interface SystemsState {
  hyd_press_comb?: number | null;
  hyd_press_fly?: number | null;
  gen_l_sw?: boolean | null;
  gen_r_sw?: boolean | null;
  emerg_gen_sw?: boolean | null;
  afcs_pitch?: boolean | null;
  afcs_roll?: boolean | null;
  master_caution?: boolean | null;
  master_arm?: boolean | null;
  gun_rate_high?: boolean | null;
  gun_rate_low?: boolean | null;
}

export interface IdentityState {
  aircraft_type?: string | null;
  pilot_name?: string | null;
  mission_start_s?: number | null;
}

export type PowerState = "unknown" | "unpowered" | "running" | null;

export interface GearState {
  lever_down: boolean;
  nose_down: boolean;
  left_down: boolean;
  right_down: boolean;
}

export interface KinematicsState {
  ias_kts?: number | null;
  altitude_ft?: number | null;
  vs_fpm?: number | null;
  aoa_deg?: number | null;
  mach_number?: number | null;
  tas_ms?: number | null;
  g_force?: number | null;
  heading_rad?: number | null;
  pitch_rad?: number | null;
  bank_rad?: number | null;
  slip_ball?: number | null;
  radar_alt_ft?: number | null;
}

export interface FlightControlsState {
  gear?: GearState | null;
  flaps_normalized?: number | null;
  hook_down?: boolean | null;
  speedbrake_normalized?: number | null;
  spoiler_il?: number | null;
  spoiler_ir?: number | null;
  wing_sweep_emergency?: number | null;
  weight_on_wheels?: boolean | null;
}

export interface WeaponStation {
  index: number;
  count: number;
  weapon_name?: string | null;
}

export interface ArmamentState {
  weapon_stations: WeaponStation[];
  cannon_shells?: number | null;
}

export interface WarningsState {
  warnings: Record<string, boolean>;
}

export interface SnapshotState {
  kinematics: KinematicsState;
  phase: string;
  phase_confidence: number;
}

export interface UnifiedState {
  version: string;
  revision: number;
  status: {
    dcsBios: SourceStatus;
    vaicomState: SourceStatus;
    vaicomEvents: SourceStatus;
    dcsLua: SourceStatus;
    agent: SourceStatus;
  };
  snapshot: SnapshotState;
  comms: CommsState | null;
  engine?: EngineState;
  fuel?: FuelState;
  controls?: FlightControlsState;
  systems?: SystemsState;
  warnings?: WarningsState;
  armament?: ArmamentState;
  identity?: IdentityState;
  power_state?: PowerState;
}

type RawUnifiedState = Omit<UnifiedState, "comms"> & {
  comms?: CommsState | null;
};

export interface BufferedEvent {
  frame: EventFrame;
  receivedAt: number;
}

export type StateChangeCallback = (state: Readonly<UnifiedState>) => void;
export type FrameCallback = (frame: StreamFrame) => void;
export type EventCallback = (event: EventFrame) => void;
export type ConnectionCallback = (connected: boolean) => void;

const MAX_BUFFERED_EVENTS = 50;
const RECONNECT_BASE_MS = 3000;
const RECONNECT_MAX_MS = 30000;
const LOG_PREFIX = "[CoreStateClient]";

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
  const speed = kinematics.ias_kts;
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
      (sum, arr) => sum + arr.length,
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
    if (state.fuel.warn_bingo) {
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

export function normalizeUnifiedState(state: RawUnifiedState): UnifiedState {
  return {
    ...state,
    comms: state.comms ?? null,
  };
}

export class CoreStateClient {
  private baseUrl: string;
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

  constructor(baseUrl: string = "http://127.0.0.1:7201") {
    this.baseUrl = baseUrl;
    this.state = CoreStateClient.defaultState();
  }

  static defaultState(): UnifiedState {
    const source = (): SourceStatus => ({
      connected: false,
      stale: true,
      epoch: 0,
      lastSeenAt: null,
    });
    return {
      version: "1.0.0",
      revision: 0,
      status: {
        dcsBios: source(),
        vaicomState: source(),
        vaicomEvents: source(),
        dcsLua: source(),
        agent: source(),
      },
      snapshot: {
        kinematics: {},
        phase: "unknown",
        phase_confidence: 0,
      },
      comms: null,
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

    console.log(
      `${LOG_PREFIX} Connecting to ${streamUrl.href}` +
        (this.lastSeq !== null ? ` (Last-Event-ID: ${this.lastSeq})` : ""),
    );

    this.request = http.get(streamUrl, { headers }, (res) => {
      if (res.statusCode !== 200) {
        console.error(`${LOG_PREFIX} HTTP ${res.statusCode} from SSE stream`);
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
        console.log(`${LOG_PREFIX} SSE stream ended`);
        this.setConnected(false);
        this.scheduleReconnect();
      });

      res.on("error", (err) => {
        console.error(`${LOG_PREFIX} SSE stream error:`, err.message);
        this.setConnected(false);
        this.scheduleReconnect();
      });
    });

    this.request.on("error", (err) => {
      console.error(`${LOG_PREFIX} Connection error:`, err.message);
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
    } catch {
      console.error(`${LOG_PREFIX} Failed to parse SSE data`);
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

    if (p.kinematics && typeof p.kinematics === "object") {
      this.state.snapshot.kinematics = p.kinematics as KinematicsState;
    }
    if (p.controls && typeof p.controls === "object") {
      this.state.controls = p.controls as FlightControlsState;
    }
    if (p.armament && typeof p.armament === "object") {
      this.state.armament = p.armament as ArmamentState;
    }
    if (p.warnings && typeof p.warnings === "object") {
      this.state.warnings = p.warnings as WarningsState;
    }
    if (p.phase && typeof p.phase === "object" && "name" in p.phase) {
      this.state.snapshot.phase = p.phase.name;
      if (typeof p.phase.confidence === "number") {
        this.state.snapshot.phase_confidence = p.phase.confidence;
      }
    }
    if (typeof p.phase_confidence === "number") {
      this.state.snapshot.phase_confidence = p.phase_confidence;
    }

    if (p.engine && typeof p.engine === "object") {
      this.state.engine = p.engine as EngineState;
    }
    if (p.fuel && typeof p.fuel === "object") {
      this.state.fuel = p.fuel as FuelState;
    }
    if (p.systems && typeof p.systems === "object") {
      this.state.systems = p.systems as SystemsState;
    }
    if (p.identity && typeof p.identity === "object") {
      this.state.identity = p.identity as IdentityState;
    }
    if (typeof p.power_state === "string" || p.power_state === null) {
      this.state.power_state = p.power_state as PowerState;
    }

    this.state.revision++;
    this.notifyStateChange();
  }

  private handleCommsState(frame: StateFrame): void {
    if (frame.payload.kind !== "comms") return;
    const comms = frame.payload.comms;

    this.state.comms = comms
      ? {
          mission: comms.mission ?? {},
          player: comms.player ?? {},
          radios: comms.radios ?? [],
          recipients: comms.recipients ?? {},
        }
      : null;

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
    const log = isNoisy ? console.debug : console.log;
    log(
      `${LOG_PREFIX} Status: ${kind}` +
        (source ? ` (${source})` : "") +
        (message ? ` — ${message}` : ""),
    );

    if (kind === "resync_required") {
      console.log(`${LOG_PREFIX} Resync required — fetching full state`);
      this.fetchFullState().catch((err) => {
        console.error(`${LOG_PREFIX} Resync fetch failed:`, err);
      });
    }
  }

  private fetchFullState(): Promise<void> {
    const stateUrl = new URL("/v1/state", this.baseUrl);

    return new Promise((resolve) => {
      http
        .get(stateUrl, (res) => {
          if (res.statusCode !== 200) {
            console.error(
              `${LOG_PREFIX} GET /v1/state returned HTTP ${res.statusCode}`,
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
                JSON.parse(body) as RawUnifiedState,
              );
              this.state = fullState;
              this.notifyStateChange();
              console.log(
                `${LOG_PREFIX} Full state synced (revision ${fullState.revision})`,
              );
            } catch {
              console.error(`${LOG_PREFIX} Failed to parse /v1/state response`);
            }
            resolve();
          });
          res.on("error", () => resolve());
        })
        .on("error", (err) => {
          console.error(`${LOG_PREFIX} Error fetching /v1/state:`, err.message);
          resolve();
        });
    });
  }

  private scheduleReconnect(): void {
    if (!this.shouldReconnect) return;
    this.clearReconnectTimer();

    const delay = this.reconnectDelay;
    this.reconnectDelay = Math.min(this.reconnectDelay * 1.5, RECONNECT_MAX_MS);

    console.log(`${LOG_PREFIX} Reconnecting in ${delay}ms...`);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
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
