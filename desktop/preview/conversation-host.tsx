import { useEffect, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { ClientView } from "../src/components/ClientView";
import { nativeStateObservation } from "../src/core/nativeStateObservation";
import { conversationTransport } from "../test-support/conversationTransport";
import "./conversation.css";

function Host() {
  const log = useSyncExternalStore(
    conversationTransport.subscribe,
    conversationTransport.log,
  );
  useEffect(() => {
    nativeStateObservation.setEligible(true);
    return () => nativeStateObservation.setEligible(false);
  }, []);
  return (
    <>
      <ClientView
        bootstrap={{
          current_mode: "rio_client",
          pending_restart_mode: null,
          restart_required: false,
          error: null,
          config_path: "ios-client-only",
        }}
        onBootstrap={() => {
          throw new Error("Unexpected bootstrap mutation");
        }}
        eligible
        surfaceVisible
        desktopFrontend={false}
        connection={{ pending: false, error: null }}
        onConnect={async () => {
          throw new Error("Connect is outside this bounded harness");
        }}
        retryObservation={() => nativeStateObservation.retry()}
        clearConnectError={() => {}}
      />
      <aside className="conversation-tools">
        <output aria-label="Transport log">{log}</output>
        <button type="button" onClick={conversationTransport.providerReady}>
          Provider ready
        </button>
      </aside>
    </>
  );
}
const root = document.getElementById("root");
if (!root) throw new Error("Missing harness root");
createRoot(root).render(<Host />);
