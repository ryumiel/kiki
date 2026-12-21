import { useState } from "react";
import type {
  Activity,
  DcsProjection,
  useDcsObservation,
} from "../core/dcsObservation";
import { CallabilityPanel } from "./views/CallabilityPanel";
import { RadioPanel } from "./views/RadioPanel";
import "./DcsObservationScreen.css";

const sourceLabels: Record<string, string> = {
  dcs_bios: "DCS-BIOS",
  vaicom_state: "VAICOM state",
  vaicom_events: "VAICOM events",
  dcs_lua: "DCS Lua",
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

function localTime(value: unknown) {
  if (typeof value !== "number" || !Number.isFinite(value))
    return "time unavailable";
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? "time unavailable"
    : date.toLocaleTimeString([], {
        hour: "2-digit",
        minute: "2-digit",
        second: "2-digit",
      });
}

function formatGameTime(time?: {
  elapsed_s: number;
  mission_start_s?: number;
}) {
  if (!time || !Number.isFinite(time.elapsed_s) || time.elapsed_s < 0)
    return null;
  const elapsed = ` · Mission elapsed: ${time.elapsed_s} s`;
  const start = time.mission_start_s;
  if (start === undefined || !Number.isFinite(start) || start < 0)
    return elapsed;
  const second = Math.floor(
    ((start % 86400) + (time.elapsed_s % 86400)) % 86400,
  );
  const clock = [
    Math.floor(second / 3600),
    Math.floor(second / 60) % 60,
    second % 60,
  ]
    .map((n) => String(n).padStart(2, "0"))
    .join(":");
  return `${elapsed} · Game clock: ${clock}`;
}

function activityTime(entry: Activity, recovered: boolean) {
  if (recovered) return `Local log time: ${localTime(entry.timestamp_ms)}`;
  const value = entry.observed_at;
  const parts =
    typeof value === "string" &&
    value.match(
      /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.\d+)?(Z|[+-]\d{2}:\d{2})$/,
    );
  if (!parts) return "Observed: time unavailable";
  const [, year, month, day, hour, minute, second, zone] = parts;
  const monthNumber = Number(month);
  const days = new Date(Date.UTC(Number(year), monthNumber, 0)).getUTCDate();
  const offset = zone === "Z" ? [0, 0] : zone.slice(1).split(":").map(Number);
  if (
    monthNumber < 1 ||
    monthNumber > 12 ||
    Number(day) < 1 ||
    Number(day) > days ||
    Number(hour) > 23 ||
    Number(minute) > 59 ||
    Number(second) > 59 ||
    offset[0] > 23 ||
    offset[1] > 59
  )
    return "Observed: time unavailable";
  const timestamp = Date.parse(value as string);
  if (!Number.isFinite(timestamp)) return "Observed: time unavailable";
  return `Observed: ${new Date(timestamp).toISOString().replace(/\.\d{3}Z$/, "Z")}`;
}

function activityText(entry: Activity) {
  return [
    activityLabels[entry.kind] ?? entry.kind,
    entry.intent_id,
    entry.raw_transcript ?? entry.text,
    entry.recipient_class,
    entry.blocked_reason,
    entry.trace_id,
  ]
    .filter(Boolean)
    .join(" · ");
}

function sourceState(source: { connected: boolean; stale: boolean }) {
  if (source.stale) return "Stale";
  return source.connected ? "Connected" : "Disconnected";
}

function observationStatus(
  status: DcsObservationScreenProps["observation"]["status"],
  state: DcsProjection | null,
  needsTarget: boolean,
  sourceStates: string[],
) {
  if (status === "hydrating") return "Loading DCS observation…";
  if (status === "stale") return "DCS observation is stale.";
  if (status === "unavailable")
    return needsTarget
      ? "Choose the local Integration used for DCS observation."
      : "Local Integration disconnected or unavailable.";
  if (!state?.runtime_ready)
    return "Integration connected. DCS runtime unavailable.";
  if (state.state_unavailable)
    return "Integration connected. DCS state unavailable.";
  if (!sourceStates.length)
    return "DCS observation current. DCS source health unknown.";
  if (sourceStates.some((source) => source !== "Connected"))
    return "DCS observation current. DCS data degraded.";
  return "DCS observation current. Reported DCS sources healthy.";
}

export interface DcsObservationScreenProps {
  observation: Pick<
    ReturnType<typeof useDcsObservation.getState>,
    "status" | "recovery" | "state" | "history" | "radio" | "actionHistory"
  >;
  copyFeedback: string | null;
  onRetry: () => void;
  onChooseSource?: () => void;
  onCopy: (value: unknown, label: "History" | "Telemetry") => void;
  onClearCopy: () => void;
}
/** Passive accepted projection/history presentation. */
export function DcsObservationScreen({
  observation,
  copyFeedback: copy,
  onRetry,
  onChooseSource,
  onCopy,
  onClearCopy,
}: DcsObservationScreenProps) {
  const { status, recovery, state, history, radio, actionHistory } =
    observation;
  const needsTarget =
    status === "unavailable" && recovery === "select-local-integration";
  const { rio, ...dcsSources } = state?.status ?? {};
  const sources = Object.entries(dcsSources).map(([name, source]) => {
    const observation = state?.observations?.[name];
    let health = sourceState(source);
    if (observation?.interrupted_at_ms != null) health = "Interrupted";
    else if (observation && name === "vaicom_events") health = "Connected";
    else if (observation && !Object.keys(observation.last).length)
      health = "Waiting";
    return { name, state: health, observation };
  });
  const [filter, setFilter] = useState("all");
  const [search, setSearch] = useState("");
  const actionIds = new Set((state?.actions ?? []).map(actionId));
  const activities = [
    ...(state?.voice ?? []).map((data) => ({ data, recovered: false })),
    ...(state?.actions ?? []).map((data) => ({ data, recovered: false })),
    ...(actionHistory?.entries
      .filter((entry) => !actionIds.has(actionId(entry.data)))
      .map((entry) => ({ data: entry.data, recovered: true })) ?? []),
  ];
  const match = (value: string) =>
    value.toLocaleLowerCase().includes(search.toLocaleLowerCase());
  const shownRadio = radio.filter((entry) => match(entry.data.text ?? ""));
  const shownTranscript = (state?.transcript ?? []).filter((entry) =>
    match(entry.text),
  );
  const shownActivities = activities.filter((entry) =>
    match(activityText(entry.data)),
  );
  const selectedRadio = filter === "all" || filter === "radio";
  const selectedConversation = filter === "all" || filter === "conversation";
  const selectedActivity = filter === "all" || filter === "activity";
  const retainedCount =
    (selectedRadio ? radio.length : 0) +
    (selectedConversation ? (state?.transcript?.length ?? 0) : 0) +
    (selectedActivity ? activities.length : 0);
  const shownCount =
    (selectedRadio ? shownRadio.length : 0) +
    (selectedConversation ? shownTranscript.length : 0) +
    (selectedActivity ? shownActivities.length : 0);
  const [tab, setTab] = useState<"status" | "history" | "diagnostics">(
    "status",
  );

  const commandAvailability = state?.capabilities ? (
    <CallabilityPanel entries={state.capabilities} />
  ) : (
    <p>Command availability could not be observed.</p>
  );

  return (
    <div className="dcs-observation-screen">
      <p role="status">
        {observationStatus(
          status,
          state,
          needsTarget,
          sources.map((source) => source.state),
        )}
      </p>
      {(status === "stale" || status === "unavailable") &&
        (needsTarget && onChooseSource ? (
          <button type="button" onClick={onChooseSource}>
            Choose observation source
          </button>
        ) : (
          <button type="button" onClick={onRetry}>
            Retry observation
          </button>
        ))}
      <nav aria-label="DCS views" className="frontend-navigation">
        <button
          type="button"
          aria-current={tab === "status" ? "page" : undefined}
          onClick={() => {
            onClearCopy();
            setTab("status");
          }}
        >
          Status
        </button>
        <button
          type="button"
          aria-current={tab === "history" ? "page" : undefined}
          onClick={() => {
            onClearCopy();
            setTab("history");
          }}
        >
          Conversation and history
        </button>
        <button
          type="button"
          aria-current={tab === "diagnostics" ? "page" : undefined}
          onClick={() => {
            onClearCopy();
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
            {sources.map(({ name, state, observation }) => (
              <div key={name}>
                <dt>{sourceLabels[name] ?? name}</dt>
                <dd>
                  {state}
                  {observation && (
                    <>
                      {observation.interrupted_at_ms != null && (
                        <div>
                          Interrupted at{" "}
                          {localTime(observation.interrupted_at_ms)}
                        </div>
                      )}
                      {Object.entries(observation.last).map(
                        ([kind, receipt]) => (
                          <div key={kind}>
                            Last {kind.replace(/_/g, " ")} received at{" "}
                            {localTime(receipt.received_at_ms)}
                            {formatGameTime(receipt.game_time)}
                          </div>
                        ),
                      )}
                      {observation.interrupted_at_ms == null &&
                        name === "vaicom_events" &&
                        !observation.last.radio && (
                          <div>Waiting for first radio call</div>
                        )}
                      {observation.interrupted_at_ms == null &&
                        name !== "vaicom_events" &&
                        !Object.keys(observation.last).length && (
                          <div>Waiting for first receipt</div>
                        )}
                      {observation.pending_missing_sequences > 0 && (
                        <div>
                          Awaiting late sequences:{" "}
                          {observation.pending_missing_sequences}
                        </div>
                      )}
                      {observation.confirmed_missing_sequences > 0 && (
                        <div>
                          Confirmed missing sequences:{" "}
                          {observation.confirmed_missing_sequences}
                        </div>
                      )}
                      {observation.incomplete_frames > 0 && (
                        <div>
                          Incomplete frames: {observation.incomplete_frames} ·
                          Missing chunks: {observation.missing_chunks}
                        </div>
                      )}
                    </>
                  )}
                </dd>
              </div>
            ))}
          </dl>
          <RadioPanel comms={state.comms ?? null} />
          <details>
            <summary>Command availability</summary>
            {commandAvailability}
          </details>
        </section>
      )}
      {tab === "status" && status === "current" && rio && (
        <p>Rio service: {sourceState(rio)}.</p>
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
              onCopy(
                {
                  radio: selectedRadio ? shownRadio : [],
                  conversation: selectedConversation ? shownTranscript : [],
                  activity: selectedActivity
                    ? shownActivities.map((entry) => entry.data)
                    : [],
                  coverage: {
                    ...(selectedRadio ? { radio: history } : {}),
                    ...(selectedConversation
                      ? { conversation: "unavailable" }
                      : {}),
                    ...(selectedActivity
                      ? {
                          actions: actionHistory?.availability ?? "unavailable",
                        }
                      : {}),
                  },
                },
                "History",
              )
            }
          >
            Copy visible history
          </button>
          {copy && <p role="status">{copy}</p>}
          <p>
            {shownCount} visible {shownCount === 1 ? "entry" : "entries"}
          </p>
          {search.length > 0 && retainedCount > 0 && shownCount === 0 && (
            <p>No matches in visible history</p>
          )}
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
                    {" · "}Core {entry.source} · Elapsed since ledger started:{" "}
                    {Number.isSafeInteger(entry.data.captured_mono_ms) &&
                    entry.data.captured_mono_ms >= 0
                      ? `${entry.data.captured_mono_ms} ms`
                      : "time unavailable"}{" "}
                    · Capture sequence:{" "}
                    {Number.isSafeInteger(entry.data.capture_sequence) &&
                    entry.data.capture_sequence >= 0
                      ? entry.data.capture_sequence
                      : "unavailable"}
                    {entry.data.received_at_unix_ms !== undefined &&
                      ` · Core received: ${localTime(entry.data.received_at_unix_ms)}`}
                    {formatGameTime(entry.data.game_time)}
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
                  {entry.speaker ?? "Unknown"} · {entry.text} · Last received
                  update: {localTime(entry.timestamp)}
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
                    : actionHistory?.availability === "complete_for_request"
                      ? "Action history loaded."
                      : "Action history unavailable."}
              </p>
              {shownActivities.map((entry, position) => (
                <p
                  key={JSON.stringify([
                    entry.data.session_id,
                    actionId(entry.data),
                    position,
                  ])}
                >
                  {activityText(entry.data)} ·{" "}
                  {activityTime(entry.data, entry.recovered)}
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
          {commandAvailability}
          {state?.telemetry ? (
            <>
              <button
                type="button"
                onClick={() => onCopy(state.telemetry, "Telemetry")}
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
    </div>
  );
}
