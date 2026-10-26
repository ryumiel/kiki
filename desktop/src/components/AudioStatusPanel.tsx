import { useEffect, useState } from "react";
import type { AudioStatusSnapshot } from "../contracts/AudioStatusSnapshot";
import { observeAudioStatus } from "../core/audioStatusObservation";

const yesNo = (value: boolean | null) =>
  value == null ? "Unknown" : value ? "Yes" : "No";
const sessionLabels = {
  not_requested: "Not activated by Kiki",
  active_requested: "Active requested",
  interrupted: "Interrupted",
  unknown: "Unknown",
};
const engineLabels = {
  uninitialized: "Uninitialized",
  initialized: "Initialized",
  retired: "Retired",
};

export function AudioStatusPanel() {
  const [snapshot, setSnapshot] = useState<AudioStatusSnapshot | null>(null);
  const [state, setState] = useState("starting");
  useEffect(() => {
    let active = true;
    let stop = () => {};
    let generation = 0;
    const resync = () => {
      const current = ++generation;
      stop();
      stop = () => {};
      setSnapshot(null);
      if (document.hidden) {
        setState("paused");
        return;
      }
      setState("starting");
      stop = observeAudioStatus(
        (value) => {
          if (!active || current !== generation) return;
          setState(value.status);
          setSnapshot(value.status === "current" ? value : null);
        },
        () => {
          if (active && current === generation) {
            setSnapshot(null);
            setState("unavailable");
          }
        },
      );
    };
    resync();
    document.addEventListener("visibilitychange", resync);
    window.addEventListener("focus", resync);
    return () => {
      active = false;
      generation++;
      stop();
      document.removeEventListener("visibilitychange", resync);
      window.removeEventListener("focus", resync);
    };
  }, []);
  const status =
    state === "current"
      ? "Observing"
      : state === "paused"
        ? "Observation paused"
        : state === "unsupported"
          ? "Not supported on this platform"
          : state === "unavailable"
            ? "Observation unavailable"
            : "Waiting for observation";
  const routes = (values: string[] | null) =>
    values == null
      ? "Unknown"
      : values.length
        ? values.join(", ")
        : "None reported";
  return (
    <details className="client-audio-status">
      <summary>Audio status</summary>
      <p role="status">{status}</p>
      {snapshot && (
        <>
          <dl>
            <dt>Session</dt>
            <dd>
              {snapshot.session ? sessionLabels[snapshot.session] : "Unknown"}
            </dd>
            <dt>Input route</dt>
            <dd>{routes(snapshot.input_routes)}</dd>
            <dt>Output route</dt>
            <dd>{routes(snapshot.output_routes)}</dd>
            <dt>Output volume</dt>
            <dd>
              {snapshot.output_volume == null
                ? "Unknown"
                : `${Math.round(snapshot.output_volume * 100)}%`}
            </dd>
            <dt>Category</dt>
            <dd>
              {snapshot.category?.replace("AVAudioSessionCategory", "") ??
                "Unknown"}
            </dd>
            <dt>Mode</dt>
            <dd>
              {snapshot.mode?.replace("AVAudioSessionMode", "") ?? "Unknown"}
            </dd>
            <dt>Engine</dt>
            <dd>
              {snapshot.engine ? engineLabels[snapshot.engine] : "Unknown"}
            </dd>
            <dt>Engine running</dt>
            <dd>{yesNo(snapshot.engine_running)}</dd>
            <dt>Input Voice Processing</dt>
            <dd>{yesNo(snapshot.input_voice_processing)}</dd>
            <dt>Output Voice Processing</dt>
            <dd>{yesNo(snapshot.output_voice_processing)}</dd>
            <dt>VP input muted</dt>
            <dd>{yesNo(snapshot.input_muted)}</dd>
            <dt>Uplink AGC enabled</dt>
            <dd>{yesNo(snapshot.agc_enabled)}</dd>
          </dl>
          <p className="client-audio-note">
            System-reported state; routes and volume do not prove audibility.
            Mute is not hardware-off.
          </p>
          {snapshot.observed_at_ms != null && (
            <p className="client-audio-note">
              Observed {new Date(snapshot.observed_at_ms).toLocaleTimeString()}
            </p>
          )}
        </>
      )}
    </details>
  );
}
