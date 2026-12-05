import { Channel } from "@tauri-apps/api/core";
import { create } from "zustand";
import type { CommsChangedPayload } from "../contracts/CommsChangedPayload";
import type { RadioRecord } from "../contracts/generated-types";
import { invokeCommand } from "./invoke";
import { currentNativeDocumentId } from "./nativeStateObservation";
import type { CallabilityEntry } from "./testRecognitionApi";

export const integrationTargetChanged = "kiki-integration-target-changed";

interface SourceStatus {
  connected: boolean;
  stale: boolean;
}

export interface Activity {
  kind: string;
  observed_at?: string;
  trace_id?: string;
  session_id?: string;
  intent_id?: string;
  text?: string;
  raw_transcript?: string;
  recipient_class?: string;
  blocked_reason?: string | null;
  timestamp_ms?: number;
}

export interface DcsProjection {
  runtime_ready: boolean;
  state_unavailable?: boolean;
  core_instance_id?: string;
  mission_id?: string | null;
  status?: Record<string, SourceStatus>;
  observations?: Record<
    string,
    {
      interrupted_at_ms: number | null;
      last: Record<
        string,
        {
          received_at_ms: number;
          game_time?: { elapsed_s: number; mission_start_s?: number };
        }
      >;
      pending_missing_sequences: number;
      confirmed_missing_sequences: number;
      incomplete_frames: number;
      missing_chunks: number;
    }
  >;
  flight?: { phase: string; phase_confidence: number };
  comms?: CommsChangedPayload | null;
  audio?: {
    capture_active: boolean;
    device_name: string | null;
    rms_level?: number;
    dropped_drain_chunks: number;
    dropped_drain_chunks_16k: number;
    error_flag: boolean;
    last_error: string | null;
    mixer_error_flag: boolean;
    mixer_last_error: string | null;
  };
  processes?: { name: string; state: unknown }[];
  ptt?: { active_channel: string | null };
  recent_radio?: RadioRecord[];
  telemetry?: Record<string, unknown> | null;
  capabilities?: CallabilityEntry[];
  actions?: Activity[];
  voice?: Activity[];
  transcript?: {
    speaker: string | null;
    text: string;
    timestamp: number;
    is_final: boolean | null;
  }[];
}

interface HistoryEntry<T> {
  id: string;
  source: string;
  data: T;
}

interface History<T> {
  availability:
    | "complete_for_request"
    | "truncated"
    | "unavailable"
    | "unknown";
  entries: HistoryEntry<T>[];
}

type Status = "hydrating" | "current" | "stale" | "unavailable";
type Message =
  | {
      kind: "state";
      status: Status;
      runtime: string | null;
      state: DcsProjection | null;
    }
  | {
      kind: "history";
      runtime: string;
      core: string;
      mission: string | null;
      radio: History<RadioRecord> | null;
      actions: History<Activity> | null;
    };

interface Observation {
  status: Status;
  recovery: "select-local-integration" | null;
  runtime: string | null;
  state: DcsProjection | null;
  radio: HistoryEntry<RadioRecord>[];
  history: History<RadioRecord>["availability"];
  actionHistory: History<Activity> | null;
}

const initial: Observation = {
  status: "unavailable",
  recovery: null,
  runtime: null,
  state: null,
  radio: [],
  history: "unavailable",
  actionHistory: null,
};

export const useDcsObservation = create<Observation>(() => initial);

function mergeRadio(
  existing: HistoryEntry<RadioRecord>[],
  incoming: HistoryEntry<RadioRecord>[],
) {
  const entries = new Map(
    existing.map((entry) => [JSON.stringify([entry.source, entry.id]), entry]),
  );
  for (const entry of incoming) {
    const key = JSON.stringify([entry.source, entry.id]);
    if (!entries.has(key)) entries.set(key, entry);
  }
  return [...entries.values()]
    .sort((a, b) => b.data.capture_sequence - a.data.capture_sequence)
    .slice(0, 100);
}

export function applyDcsObservation(
  previous: Observation,
  message: Message,
): Observation {
  if (message.kind === "history") {
    if (
      previous.status !== "current" ||
      previous.runtime !== message.runtime ||
      previous.state?.core_instance_id !== message.core ||
      previous.state?.mission_id !== message.mission
    )
      return previous;
    return {
      ...previous,
      radio: mergeRadio(previous.radio, message.radio?.entries ?? []),
      history: message.radio?.availability ?? "unavailable",
      actionHistory: message.actions,
    };
  }
  const current = message.status === "current" ? message.state : null;
  const sameSource = Boolean(
    current &&
      previous.runtime === message.runtime &&
      previous.state?.mission_id === current.mission_id &&
      previous.state?.core_instance_id === current.core_instance_id,
  );
  const source = current?.core_instance_id;
  const radio = source
    ? (current.recent_radio ?? []).map((entry) => ({
        id: entry.record_id,
        source,
        data: entry,
      }))
    : [];
  return {
    ...initial,
    status: message.status,
    runtime: current ? message.runtime : null,
    state: current,
    radio: mergeRadio(sameSource ? previous.radio : [], radio),
    history: sameSource ? previous.history : initial.history,
    actionHistory: sameSource ? previous.actionHistory : null,
  };
}

// There is one attachment for the Frontend document. Views can unmount
// without dropping their shared observation or creating another subscription.
let active: {
  token: string;
  attempt: number;
  documentId: string | undefined;
} | null = null;
let nextAttempt = 0;
let attempted = false;
let pendingRead: Promise<Message[]> | null = null;

export function ensureDcsObservation() {
  if (!attempted) startDcsObservation();
}

export function refreshDcsTarget() {
  if (attempted) startDcsObservation();
}

export function retireDcsDocument() {
  attempted = false;
  stopDcsObservation();
}
export function stopDcsObservation() {
  const retired = active;
  active = null;
  useDcsObservation.setState(initial);
  if (retired) void invokeCommand("stop_frontend_dcs", retired).catch(() => {});
}

export function startDcsObservation() {
  stopDcsObservation();
  attempted = true;
  // The native command uses a UUID only as an opaque attempt token.
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  const hex = Array.from(bytes, (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
  const token = [
    hex.slice(0, 8),
    hex.slice(8, 12),
    hex.slice(12, 16),
    hex.slice(16, 20),
    hex.slice(20),
  ].join("-");
  const attempt = ++nextAttempt;
  const documentId = currentNativeDocumentId();
  active = { token, attempt, documentId };
  useDcsObservation.setState({ ...initial, status: "hydrating" });
  const finish = (recovery: Observation["recovery"]) => {
    if (active?.token !== token) return;
    active = null;
    useDcsObservation.setState({ ...initial, recovery });
  };
  let reading = false;
  let dirty = false;
  const channel = new Channel<null>(() => {
    dirty = true;
    if (!reading) void read();
  });
  async function read() {
    reading = true;
    try {
      while (dirty && active?.token === token) {
        if (pendingRead) {
          await pendingRead.catch(() => {});
          continue;
        }
        dirty = false;
        const request = invokeCommand<Message[]>("read_frontend_dcs", {
          token,
        });
        pendingRead = request;
        try {
          const messages = await request;
          if (active?.token === token) {
            useDcsObservation.setState((previous) =>
              messages.reduce(applyDcsObservation, previous),
            );
          }
        } finally {
          pendingRead = null;
        }
      }
    } catch {
      if (active?.token === token) stopDcsObservation();
    } finally {
      reading = false;
    }
  }
  void invokeCommand("observe_frontend_dcs", {
    token,
    attempt,
    documentId,
    channel,
  }).then(
    () => finish(null),
    (error) =>
      finish(
        String(error) === "Select local Integration in Settings."
          ? "select-local-integration"
          : null,
      ),
  );
}
