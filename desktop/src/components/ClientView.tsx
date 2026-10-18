import { useEffect, useRef, useState } from "react";
import {
  type BootstrapSnapshot,
  type ClientSnapshot,
  clientPtt,
  endClient,
  getClientSnapshot,
  selectClientDevice,
  startClient,
} from "../core/deploymentApi";
import { DeploymentSettings } from "./DeploymentSettings";

export function ClientView({
  bootstrap,
  onBootstrap,
}: {
  bootstrap: BootstrapSnapshot;
  onBootstrap: (next: BootstrapSnapshot) => void;
}) {
  const [client, setClient] = useState<ClientSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const refreshId = useRef(0);
  const refreshBusy = useRef(false);
  const commandId = useRef(0);
  const stateEpoch = useRef(0);
  const mounted = useRef(true);
  const held = useRef(false);
  useEffect(() => {
    let active = true;
    mounted.current = true;
    const refresh = () => {
      if (refreshBusy.current) return;
      refreshBusy.current = true;
      const current = ++refreshId.current;
      const epoch = stateEpoch.current;
      void getClientSnapshot()
        .then((snapshot) => {
          if (
            active &&
            current === refreshId.current &&
            epoch === stateEpoch.current
          ) {
            setClient(snapshot);
          }
        })
        .catch((e) => {
          if (active && current === refreshId.current) setError(String(e));
        })
        .finally(() => {
          refreshBusy.current = false;
        });
    };
    refresh();
    const timer = window.setInterval(refresh, 200);
    const release = () => {
      if (held.current) {
        held.current = false;
        void clientPtt(false).catch(() => {});
      }
    };
    window.addEventListener("blur", release);
    return () => {
      active = false;
      mounted.current = false;
      refreshId.current++;
      commandId.current++;
      window.clearInterval(timer);
      window.removeEventListener("blur", release);
      release();
    };
  }, []);
  async function run(action: () => Promise<ClientSnapshot>) {
    const current = ++commandId.current;
    try {
      setError(null);
      const snapshot = await action();
      if (mounted.current && current === commandId.current) {
        stateEpoch.current++;
        setClient(snapshot);
      }
    } catch (e) {
      if (mounted.current && current === commandId.current) {
        stateEpoch.current++;
        setError(String(e));
      }
    }
  }
  function ptt(pressed: boolean) {
    if (held.current === pressed) return;
    held.current = pressed;
    void run(() => clientPtt(pressed));
  }
  const mode =
    client?.service_ready &&
    client.authorized &&
    (((client.conversation_mode === "general" ||
      client.conversation_mode === "training") &&
      client.core_applicable === false) ||
      (client.conversation_mode === "dcs" && client.core_applicable === true))
      ? client.conversation_mode
      : null;
  const restartRequired =
    bootstrap.restart_required || client?.restart_required;
  return (
    <main className="tab-content client-view">
      <h1>Rio client</h1>
      <DeploymentSettings bootstrap={bootstrap} onChange={onBootstrap} />
      <p>Endpoint: {client?.endpoint ?? "Loading…"}</p>
      <p>
        Conversation mode:{" "}
        {mode === "training"
          ? "Training"
          : mode === "general"
            ? "General"
            : mode === "dcs"
              ? "DCS"
              : "Unknown — connect to a compatible Rio service"}
      </p>
      <p>
        Rio service: {client?.service_ready ? "ready" : "unavailable"}
        {"; "}
        authorization: {client?.authorized ? "authorized" : "unavailable"}
      </p>
      <p>
        Operation: {client?.operation_active ? "active" : "idle"}; provider:{" "}
        {client?.provider_ready
          ? "ready"
          : client?.operation_active
            ? "unavailable"
            : "not started"}
      </p>
      <p>
        Input device: {client?.input_ready ? "ready" : "unavailable"}; output
        device: {client?.output_ready ? "ready" : "unavailable"}
      </p>
      <p>
        Core actions:{" "}
        {mode === "general" || mode === "training"
          ? "not applicable"
          : mode === "dcs"
            ? client?.core_ready
              ? "ready"
              : "unavailable"
            : "unknown"}
      </p>
      <p>{client?.recovery ?? "Checking client state…"}</p>
      <div>
        <button
          type="button"
          disabled={
            !client ||
            !mode ||
            restartRequired ||
            !client.service_ready ||
            !client.authorized ||
            !client.input_ready ||
            !client.output_ready
          }
          onClick={() => void run(startClient)}
        >
          Start
        </button>
        <button
          type="button"
          disabled={!client}
          onClick={() => {
            ptt(false);
            void run(endClient);
          }}
        >
          End
        </button>
        <button
          type="button"
          disabled={
            !client?.operation_active ||
            !mode ||
            restartRequired ||
            !client.provider_ready ||
            !client.input_ready ||
            !client.output_ready
          }
          onPointerDown={() => ptt(true)}
          onPointerUp={() => ptt(false)}
          onPointerCancel={() => ptt(false)}
          onPointerLeave={() => ptt(false)}
          onBlur={() => ptt(false)}
          onKeyDown={(e) => {
            if (e.key === " " || e.key === "Enter") ptt(true);
          }}
          onKeyUp={(e) => {
            if (e.key === " " || e.key === "Enter") ptt(false);
          }}
        >
          PTT
        </button>
      </div>
      <label>
        Input device{" "}
        <select
          disabled={!client?.available_inputs.length || client.operation_active}
          value={client?.selected_input ?? ""}
          onChange={(e) =>
            void run(() => selectClientDevice("input", e.target.value))
          }
        >
          <option value="">Unavailable</option>
          {client?.available_inputs.map((name) => (
            <option key={name}>{name}</option>
          ))}
        </select>
      </label>
      <label>
        Output device{" "}
        <select
          disabled={
            !client?.available_outputs.length || client.operation_active
          }
          value={client?.selected_output ?? ""}
          onChange={(e) =>
            void run(() => selectClientDevice("output", e.target.value))
          }
        >
          <option value="">Unavailable</option>
          {client?.available_outputs.map((name) => (
            <option key={name}>{name}</option>
          ))}
        </select>
      </label>
      <section>
        <h2>Transcript</h2>
        {client?.transcript.length ? (
          <pre>{client.transcript.join("\n")}</pre>
        ) : (
          <p>No transcript</p>
        )}
      </section>
      {mode === "training" ? (
        <p>
          Fallon departure training. Start, then hold PTT and say “Begin the
          drill”. Request help or review at any time; End discards the drill. No
          Core or DCS actions.
        </p>
      ) : mode === "general" ? (
        <p>
          General conversation has no action tools and does not require Core or
          DCS.
        </p>
      ) : mode === "dcs" ? (
        <section>
          <h2>Observed actions</h2>
          {client?.observed_actions.length ? (
            <pre>{client.observed_actions.join("\n")}</pre>
          ) : (
            <p>
              No observed actions; Core readiness is independent of voice
              readiness.
            </p>
          )}
        </section>
      ) : null}
      <p>
        Core and Rio runtime controls, patching, local capture, VR and intent
        testing are unavailable in Rio client mode.
      </p>
      {error && <p role="alert">{error}</p>}
    </main>
  );
}
