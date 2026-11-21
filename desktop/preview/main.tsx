import { useState } from "react";
import { createRoot } from "react-dom/client";
import { AircraftPttView } from "../src/components/settings/AircraftPttView";
import {
  parseVolume,
  volumeDraft,
} from "../src/components/settings/AudioVolumes";
import {
  parseButton,
  type RawButtons,
} from "../src/components/settings/PttFields";
import { RuntimeSettingsView } from "../src/components/settings/RuntimeSettingsView";
import type { PttBindingConfig } from "../src/contracts/PttBindingConfig";
import type { PttTxSlot } from "../src/contracts/PttTxSlot";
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
  const [rawVolumes, setRawVolumes] = useState(() =>
    state.draft ? volumeDraft(state.draft.audio) : undefined,
  );
  const [aircraft, setAircraft] = useState<
    Partial<Record<PttTxSlot, PttBindingConfig>>
  >({});
  const [buttons, setButtons] = useState<RawButtons>({});
  const [globalButtons, setGlobalButtons] = useState<RawButtons>({});
  return (
    <>
      <RuntimeSettingsView
        {...state}
        rawVolumes={rawVolumes}
        rawButtons={globalButtons}
        onButtonChange={(slot, raw) => {
          setGlobalButtons((current) => ({ ...current, [slot]: raw }));
          const value = parseButton(raw);
          if (value !== null)
            setState((current) => {
              const binding = current.draft?.ptt.bindings[slot];
              return current.draft && binding
                ? {
                    ...current,
                    draft: {
                      ...current.draft,
                      ptt: {
                        ...current.draft.ptt,
                        bindings: {
                          ...current.draft.ptt.bindings,
                          [slot]: { ...binding, button_code: value },
                        },
                      },
                    },
                  }
                : current;
            });
        }}
        onVolumeChange={(field, raw) => {
          setRawVolumes((current) => current && { ...current, [field]: raw });
          const value = parseVolume(raw);
          if (value !== null)
            setState((current) =>
              current.draft
                ? {
                    ...current,
                    draft: {
                      ...current.draft,
                      audio: { ...current.draft.audio, [field]: value },
                    },
                  }
                : current,
            );
        }}
        onChange={(draft) => setState((current) => ({ ...current, draft }))}
        onReload={() => {
          const next = scenarioState(id);
          setState(next);
          setRawVolumes(next.draft ? volumeDraft(next.draft.audio) : undefined);
          setGlobalButtons({});
        }}
        onSave={() => setState((current) => ({ ...current, result: commit() }))}
        temporaryActions={
          id === "cleanup-unconfirmed" ? (
            <p role="status">Temporary cleanup is unconfirmed.</p>
          ) : undefined
        }
      />
      <section className="panel" aria-label="Aircraft PTT bindings">
        <h3>Aircraft PTT bindings</h3>
        <AircraftPttView
          aircraft="F-14"
          value={aircraft}
          disabled={false}
          rawButtons={buttons}
          onChange={setAircraft}
          onButtonChange={(slot, raw) => {
            setButtons((current) => ({ ...current, [slot]: raw }));
            const value = parseButton(raw);
            if (value !== null)
              setAircraft((current) =>
                current[slot]
                  ? {
                      ...current,
                      [slot]: { ...current[slot], button_code: value },
                    }
                  : current,
              );
          }}
        />
      </section>
    </>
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
