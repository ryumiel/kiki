import { useState } from "react";
import { createRoot } from "react-dom/client";
import { RuntimeSettingsView } from "../src/components/settings/RuntimeSettingsView";
import "../src/App.css";
import "../src/components/ClientView.css";
import "./preview.css";
import {
  commit,
  type ScenarioId,
  scenarioIds,
  scenarioState,
} from "./scenarios";

function Scenario({ id }: { id: ScenarioId }) {
  const [state, setState] = useState(() => scenarioState(id));
  return (
    <RuntimeSettingsView
      {...state}
      onChange={(draft) => setState((current) => ({ ...current, draft }))}
      onReload={() => setState(scenarioState(id))}
      onSave={() => setState((current) => ({ ...current, result: commit() }))}
    />
  );
}

function Preview() {
  const query = new URLSearchParams(location.search);
  const requested = query.get("scenario");
  const initial = scenarioIds.find((id) => id === requested) ?? "ready";
  const [scenario, setScenario] = useState<ScenarioId>(initial);
  const [host, setHost] = useState(
    query.get("host") === "frontend" ? "frontend" : "integration",
  );
  const [reset, setReset] = useState(0);
  return (
    <main className="runtime-preview">
      <h1>Runtime settings preview</h1>
      <p>
        Static presentation only. Host styling does not prove attachment,
        visibility or retirement.
      </p>
      <label>
        Scenario{" "}
        <select
          aria-label="Scenario"
          value={scenario}
          onChange={(e) => {
            const next = scenarioIds.find((id) => id === e.target.value);
            if (next) setScenario(next);
          }}
        >
          {scenarioIds.map((id) => (
            <option key={id}>{id}</option>
          ))}
        </select>
      </label>
      <label>
        Host{" "}
        <select
          aria-label="Host"
          value={host}
          onChange={(e) => setHost(e.target.value)}
        >
          <option value="integration">Integration</option>
          <option value="frontend">Frontend</option>
        </select>
      </label>
      <button type="button" onClick={() => setReset((value) => value + 1)}>
        Reset scenario
      </button>
      <div
        className={
          host === "frontend" ? "client-settings-body" : "settings-view"
        }
        data-preview-host={host}
      >
        <div className="settings-module">
          <h2>Settings</h2>
          <p>
            Saving configuration and applying it to the runtime are separate
            operations.
          </p>
          <Scenario key={`${host}:${scenario}:${reset}`} id={scenario} />
        </div>
      </div>
    </main>
  );
}

const root = document.getElementById("root");
if (!root) throw new Error("Missing preview root");
createRoot(root).render(<Preview />);
