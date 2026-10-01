import { useEffect, useState } from "react";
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
  useEffect(() => {
    let active = true;
    void getClientSnapshot()
      .then((snapshot) => {
        if (active) setClient(snapshot);
      })
      .catch((e) => {
        if (active) setError(String(e));
      });
    return () => {
      active = false;
    };
  }, []);
  async function run(action: () => Promise<ClientSnapshot>) {
    try {
      setError(null);
      setClient(await action());
    } catch (e) {
      setError(String(e));
    }
  }
  return (
    <main className="tab-content client-view">
      <h1>Rio client</h1>
      <DeploymentSettings bootstrap={bootstrap} onChange={onBootstrap} />
      <p>Endpoint: {client?.endpoint ?? "Loading…"}</p>
      <p>
        Rio service: {client?.service_ready ? "ready" : "unavailable"}
        {"; "}
        authorization: {client?.authorized ? "authorized" : "unavailable"}
      </p>
      <p>
        Operation: {client?.operation_active ? "active" : "idle"}; provider:{" "}
        {client?.provider_ready ? "ready" : "unavailable"}
      </p>
      <p>
        Input device: {client?.input_ready ? "ready" : "unavailable"}; output
        device: {client?.output_ready ? "ready" : "unavailable"}
      </p>
      <p>Core actions: {client?.core_ready ? "ready" : "unavailable"}</p>
      <p>{client?.recovery ?? "Checking client state…"}</p>
      <div>
        <button
          type="button"
          disabled={
            !client ||
            bootstrap.restart_required ||
            !client.service_ready ||
            !client.authorized ||
            !client.provider_ready ||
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
          onClick={() => void run(endClient)}
        >
          End
        </button>
        <button
          type="button"
          disabled={
            !client?.operation_active ||
            bootstrap.restart_required ||
            !client.provider_ready ||
            !client.input_ready ||
            !client.output_ready
          }
          onPointerDown={() => void run(() => clientPtt(true))}
          onPointerUp={() => void run(() => clientPtt(false))}
          onPointerLeave={() => void run(() => clientPtt(false))}
          onKeyDown={(e) => {
            if (e.key === " " || e.key === "Enter")
              void run(() => clientPtt(true));
          }}
          onKeyUp={(e) => {
            if (e.key === " " || e.key === "Enter")
              void run(() => clientPtt(false));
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
      <p>
        Core and Rio runtime controls, patching, local capture, VR and intent
        testing are unavailable in Rio client mode.
      </p>
      {error && <p role="alert">{error}</p>}
    </main>
  );
}
