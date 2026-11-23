import { useState } from "react";
import { createRoot } from "react-dom/client";
import { ConversationView } from "../src/components/ConversationView";
import { conversationDisplay } from "../src/components/conversationDisplay";
import {
  type ConversationScenarioId,
  conversationScenario,
  conversationScenarioIds,
} from "./conversationScenarios";
import "./conversation.css";

function Scenario({ id }: { id: ConversationScenarioId }) {
  const [state, setState] = useState(() => conversationScenario(id));
  const [endpoint, setEndpoint] = useState(state.client.endpoint);
  const [settings, setSettings] = useState<number | null>(null);
  const [dismissing, setDismissing] = useState<number | null>(null);
  const [events, setEvents] = useState<string[]>([]);
  const record = (event: string) =>
    setEvents((previous) => [...previous, event].slice(-20));
  const client = state.paused ? null : state.client;
  return (
    <>
      <ConversationView
        {...conversationDisplay(client, false, true, {
          connecting: false,
          pressing: state.pressing,
          starting: state.starting,
          observation: state.paused ? "paused" : undefined,
        })}
        transcript={state.client.transcript}
        transcriptSource="scenario"
        endpoint={endpoint}
        eligible
        connecting={false}
        starting={state.starting}
        error={state.error}
        recovery={
          <div className="client-recovery" role="status">
            {state.recovery}
          </div>
        }
        settings={settings}
        dismissing={dismissing}
        onEndpointChange={setEndpoint}
        onConnect={() => record("connect")}
        onStart={() => record("start")}
        onEnd={() => record("end")}
        onPress={(gesture) => {
          record(`press:${gesture}`);
          setState((previous) => ({ ...previous, pressing: true }));
        }}
        onRelease={(gesture) => {
          record(`release:${gesture ?? "blur"}`);
          setState((previous) => ({ ...previous, pressing: false }));
        }}
        onOpenSettings={() => {
          record("open");
          setSettings((previous) => (previous ?? 0) + 1);
        }}
        onCloseSettings={() => {
          record("will-dismiss");
          setDismissing(settings);
        }}
        onDidDismiss={() => {
          record("did-dismiss");
          setSettings(null);
          setDismissing(null);
        }}
        settingsBody={<p>Scenario settings. No native resources are opened.</p>}
      />
      <aside className="conversation-tools" aria-label="Scenario controls">
        <output aria-label="Intent log">{events.join(" | ")}</output>
        <button
          type="button"
          onClick={() =>
            setState((previous) => ({
              ...previous,
              client: {
                ...previous.client,
                transcript: previous.client.transcript.map(
                  (entry, index, entries) =>
                    index === entries.length - 1
                      ? {
                          ...entry,
                          text: `${entry.text} Streaming replacement.`,
                        }
                      : entry,
                ),
              },
            }))
          }
        >
          Stream replacement
        </button>
        <button
          type="button"
          onClick={() =>
            setState((previous) => ({
              ...previous,
              client: {
                ...previous.client,
                transcript: previous.client.transcript.slice(-2),
              },
            }))
          }
        >
          Retain latest two
        </button>
      </aside>
    </>
  );
}

function Preview() {
  const requested = new URLSearchParams(location.search).get("scenario");
  const [id, setId] = useState<ConversationScenarioId>(
    conversationScenarioIds.find((value) => value === requested) ?? "idle",
  );
  const [reset, setReset] = useState(0);
  return (
    <>
      <nav className="conversation-picker" aria-label="Conversation preview">
        <label>
          Scenario{" "}
          <select
            value={id}
            onChange={(event) => {
              const next = conversationScenarioIds.find(
                (value) => value === event.target.value,
              );
              if (next) setId(next);
            }}
          >
            {conversationScenarioIds.map((value) => (
              <option key={value}>{value}</option>
            ))}
          </select>
        </label>
        <button type="button" onClick={() => setReset((value) => value + 1)}>
          Reset scenario
        </button>
        <span>Presentation only</span>
      </nav>
      <Scenario key={`${id}:${reset}`} id={id} />
    </>
  );
}
const root = document.getElementById("root");
if (!root) throw new Error("Missing preview root");
createRoot(root).render(<Preview />);
