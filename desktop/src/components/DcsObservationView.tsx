import { useEffect, useMemo, useState } from "react";
import {
  type Activity,
  ensureDcsObservation,
  startDcsObservation,
  useDcsObservation,
} from "../core/dcsObservation";

import {
  type LogMessage,
  updateTranscriptMessages,
} from "../lib/transcript-dedup";
import { CallabilityView } from "./views/CallabilityView";
import { RadioPanel } from "./views/RadioPanelView";

const sourceLabels: Record<string, string> = {
  dcs_bios: "DCS-BIOS",
  vaicom_state: "VAICOM state",
  vaicom_events: "VAICOM events",
  dcs_lua: "DCS Lua",
  rio: "Rio",
};

const activityLabels: Record<string, string> = {
  tool_queued: "Queued",
  tool_dispatched: "Dispatched",
  tool_completed: "Completed",
  tool_blocked: "Blocked",
  recognition_final: "Recognized",
  recognition_partial: "Recognizing",
};

function actionId(entry: Activity) {
  return JSON.stringify([entry.trace_id, entry.intent_id, entry.kind]);
}

function activityText(entry: Activity) {
  return [
    activityLabels[entry.kind] ?? entry.kind,
    entry.intent_id,
    entry.raw_transcript ?? entry.text,
    entry.recipient_class,
    entry.blocked_reason,
    entry.trace_id,
    entry.observed_at ??
      (entry.timestamp_ms
        ? new Date(entry.timestamp_ms).toLocaleTimeString()
        : null),
  ]
    .filter(Boolean)
    .join(" · ");
}

export function DcsObservationView() {
  const status = useDcsObservation((store) => store.status);
  const error = useDcsObservation((store) => store.error);
  const state = useDcsObservation((store) => store.state);
  const history = useDcsObservation((store) => store.history);
  const radio = useDcsObservation((store) => store.radio);
  const actionHistory = useDcsObservation((store) => store.actionHistory);
  const [filter, setFilter] = useState("all");
  const [search, setSearch] = useState("");
  const transcript = useMemo(
    () =>
      (state?.transcript ?? []).reduce<LogMessage[]>(
        updateTranscriptMessages,
        [],
      ),
    [state?.transcript],
  );
  const actionIds = new Set((state?.actions ?? []).map(actionId));
  const activities = [
    ...(state?.voice ?? []),
    ...(state?.actions ?? []),
    ...(actionHistory?.entries
      .filter((entry) => !actionIds.has(actionId(entry.data)))
      .map((entry) => entry.data) ?? []),
  ];
  const match = (value: string) =>
    value.toLocaleLowerCase().includes(search.toLocaleLowerCase());
  const shownRadio = radio.filter((entry) => match(entry.data.text ?? ""));
  const shownTranscript = transcript.filter((entry) => match(entry.text));
  const shownActivities = activities.filter((entry) =>
    match(activityText(entry)),
  );
  useEffect(ensureDcsObservation, []);
  const [copy, setCopy] = useState<string | null>(null);
  const [tab, setTab] = useState<"status" | "history" | "diagnostics">(
    "status",
  );

  async function copyJson(value: unknown, label: string) {
    try {
      await navigator.clipboard.writeText(JSON.stringify(value, null, 2));
      setCopy(`${label} copied.`);
    } catch {
      setCopy(`Could not copy ${label.toLocaleLowerCase()}.`);
    }
  }
  return (
    <>
      <p role="status">
        {status === "hydrating"
          ? "Loading DCS observation…"
          : status === "stale"
            ? "DCS observation is stale."
            : status === "unavailable"
              ? (error ?? "Local Integration disconnected or unavailable.")
              : !state?.runtime_ready
                ? "Integration connected. DCS runtime unavailable."
                : state.state_unavailable
                  ? "Integration connected. DCS state unavailable."
                  : "DCS observation current."}
      </p>
      {(status === "stale" || status === "unavailable") && (
        <button type="button" onClick={startDcsObservation}>
          Retry observation
        </button>
      )}
      <nav aria-label="DCS views" className="frontend-navigation">
        <button
          type="button"
          aria-current={tab === "status" ? "page" : undefined}
          onClick={() => setTab("status")}
        >
          Status
        </button>
        <button
          type="button"
          aria-current={tab === "history" ? "page" : undefined}
          onClick={() => {
            setCopy(null);
            setTab("history");
          }}
        >
          Conversation and history
        </button>
        <button
          type="button"
          aria-current={tab === "diagnostics" ? "page" : undefined}
          onClick={() => {
            setCopy(null);
            setTab("diagnostics");
          }}
        >
          Diagnostics
        </button>
      </nav>
      {tab === "status" && state?.runtime_ready && !state.state_unavailable && (
        <section aria-label="DCS status">
          <dl>
            <dt>Flight phase</dt>
            <dd>{state.flight?.phase ?? "Unavailable"}</dd>
            <dt>Push-to-talk</dt>
            <dd>{state.ptt?.active_channel ?? "Idle"}</dd>
            {Object.entries(state.status ?? {}).map(([name, source]) => (
              <div key={name}>
                <dt>{sourceLabels[name] ?? name}</dt>
                <dd>
                  {source.stale
                    ? "Stale"
                    : source.connected
                      ? "Connected"
                      : "Disconnected"}
                </dd>
              </div>
            ))}
          </dl>
          <RadioPanel comms={state.comms ?? null} />
        </section>
      )}
      {tab === "history" && (
        <section aria-label="Conversation and history">
          <label>
            History category
            <select
              value={filter}
              onChange={(event) => setFilter(event.target.value)}
            >
              <option value="all">All entries</option>
              <option value="radio">Captured radio</option>
              <option value="conversation">Conversation</option>
              <option value="activity">Voice and action feedback</option>
            </select>
          </label>
          <label>
            Search history
            <input
              type="search"
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
          </label>
          <button
            type="button"
            disabled={!state?.runtime_ready}
            onClick={() =>
              void copyJson(
                {
                  radio:
                    filter === "all" || filter === "radio" ? shownRadio : [],
                  conversation:
                    filter === "all" || filter === "conversation"
                      ? shownTranscript
                      : [],
                  activity:
                    filter === "all" || filter === "activity"
                      ? shownActivities
                      : [],
                  coverage: {
                    radio: history,
                    actions: actionHistory?.availability ?? "unavailable",
                  },
                },
                "History",
              )
            }
          >
            Copy visible history
          </button>
          {copy && <p role="status">{copy}</p>}
          {(filter === "all" || filter === "radio") && (
            <>
              <h2>Captured radio</h2>
              <p>
                {history === "truncated"
                  ? "Only recent retained radio entries are shown."
                  : history === "unknown"
                    ? "Retained radio entries shown. History coverage is unknown."
                    : history === "unavailable"
                      ? "Radio history unavailable."
                      : "Radio history loaded."}
              </p>
              <ul>
                {shownRadio.map((entry) => (
                  <li key={JSON.stringify([entry.source, entry.id])}>
                    {entry.data.text ?? "Captured radio text unavailable."}
                  </li>
                ))}
              </ul>
            </>
          )}
          {(filter === "all" || filter === "conversation") && (
            <>
              <h2>Recent conversation</h2>
              <p>
                Recovered Rio and recognition transcript history unavailable.
              </p>
              {shownTranscript.map((entry, position) => (
                <p
                  key={JSON.stringify([
                    entry.timestamp,
                    entry.speaker,
                    position,
                  ])}
                >
                  {entry.speaker} · {entry.text}
                </p>
              ))}
            </>
          )}
          {(filter === "all" || filter === "activity") && (
            <>
              <h2>Recent voice and action feedback</h2>
              <p>
                {actionHistory?.availability === "truncated"
                  ? "Only correlated actions retained in the current session are shown."
                  : actionHistory?.availability === "unknown"
                    ? "Retained action coverage is unknown."
                    : "Action history unavailable."}
              </p>
              {shownActivities.map((entry, position) => (
                <p
                  key={JSON.stringify([
                    entry.session_id,
                    actionId(entry),
                    position,
                  ])}
                >
                  {activityText(entry)}
                </p>
              ))}
            </>
          )}
        </section>
      )}
      {tab === "diagnostics" && (
        <section aria-label="DCS diagnostics">
          <h2>Runtime diagnostics</h2>
          {state?.processes?.length ? (
            <ul>
              {state.processes.map((process) => (
                <li key={process.name}>
                  {process.name} ·{" "}
                  {typeof process.state === "string"
                    ? process.state
                    : JSON.stringify(process.state)}
                </li>
              ))}
            </ul>
          ) : (
            <p>Process status unavailable.</p>
          )}
          <p>
            {state?.audio?.error_flag
              ? (state.audio.last_error ?? "Audio capture reported an error.")
              : state?.audio
                ? state.audio.capture_active
                  ? "Audio capture active."
                  : "Audio capture idle."
                : "Audio health unavailable."}
          </p>
          {state?.audio && (
            <dl>
              <dt>Input device</dt>
              <dd>{state.audio.device_name ?? "Unavailable"}</dd>
              <dt>Input level</dt>
              <dd>{state.audio.rms_level?.toFixed(3) ?? "Unavailable"}</dd>
              <dt>Dropped audio chunks (24/16 kHz)</dt>
              <dd>
                {state.audio.dropped_drain_chunks ?? "—"} /{" "}
                {state.audio.dropped_drain_chunks_16k ?? "—"}
              </dd>
              {state.audio.mixer_error_flag && (
                <>
                  <dt>Mixer error</dt>
                  <dd>
                    {state.audio.mixer_last_error ?? "Mixer reported an error."}
                  </dd>
                </>
              )}
            </dl>
          )}
          <h3>Command availability</h3>
          {state?.capabilities ? (
            <CallabilityView projection={state.capabilities} />
          ) : (
            <p>Command availability could not be observed.</p>
          )}
          {state?.telemetry ? (
            <>
              <button
                type="button"
                onClick={() => void copyJson(state.telemetry, "Telemetry")}
              >
                Copy telemetry JSON
              </button>
              {copy && <p role="status">{copy}</p>}
              <details>
                <summary>Inspect telemetry</summary>
                <pre>{JSON.stringify(state.telemetry, null, 2)}</pre>
              </details>
            </>
          ) : (
            <p>Raw telemetry unavailable.</p>
          )}
        </section>
      )}
    </>
  );
}
