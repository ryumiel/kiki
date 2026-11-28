import { useState } from "react";
import { createRoot } from "react-dom/client";
import { DcsObservationScreen } from "../src/components/DcsObservationScreen";
import {
  type DcsScenarioId,
  dcsScenario,
  dcsScenarioIds,
} from "./dcs-scenarios";
import "../src/App.css";
import "../src/components/FrontendShell.css";
import "./preview.css";

function Scenario({ id }: { id: DcsScenarioId }) {
  const [observation] = useState(() => dcsScenario(id));
  const [intent, setIntent] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);
  return (
    <>
      <output aria-label="Preview intent">{intent}</output>
      <DcsObservationScreen
        observation={observation}
        copyFeedback={feedback}
        onRetry={() =>
          setIntent("Preview retry requested; no observation started.")
        }
        onChooseSource={() => setIntent("Preview source selection requested.")}
        onCopy={(_, label) =>
          setFeedback(
            `Preview ${label.toLowerCase()} copy requested; clipboard unchanged.`,
          )
        }
        onClearCopy={() => setFeedback(null)}
      />
    </>
  );
}
function Preview() {
  const query = new URLSearchParams(location.search);
  const requested = query.get("scenario");
  const [scenario, setScenario] = useState<DcsScenarioId>(
    dcsScenarioIds.find((id) => id === requested) ?? "current",
  );
  const [host, setHost] = useState(
    query.get("host") === "integration" ? "integration" : "frontend",
  );
  const [reset, setReset] = useState(0);
  return (
    <main className="runtime-preview">
      <h1>DCS observation preview</h1>
      <p>
        Static presentation only. Host styling does not prove attachment, source
        fencing or native effects.
      </p>
      <label>
        Scenario{" "}
        <select
          aria-label="Scenario"
          value={scenario}
          onChange={(e) => {
            const next = dcsScenarioIds.find((id) => id === e.target.value);
            if (next) setScenario(next);
          }}
        >
          {dcsScenarioIds.map((id) => (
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
          <option value="frontend">Frontend</option>
          <option value="integration">Integration</option>
        </select>
      </label>
      <button type="button" onClick={() => setReset((value) => value + 1)}>
        Reset scenario
      </button>
      <div
        className={host === "frontend" ? "frontend-observation" : "tab-content"}
        data-preview-host={host}
      >
        <Scenario key={`${host}:${scenario}:${reset}`} id={scenario} />
      </div>
    </main>
  );
}
const root = document.getElementById("root");
if (!root) throw new Error("Missing preview root");
createRoot(root).render(<Preview />);
