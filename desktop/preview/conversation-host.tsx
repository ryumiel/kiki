import { invoke } from "@tauri-apps/api/core";
import { useEffect, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import {
  conversationTransport,
  invoke as mockedInvoke,
} from "../test-support/conversationTransport";
import "./conversation.css";

async function mountHost() {
  const root = document.getElementById("root");
  if (!root) throw new Error("Missing harness root");
  // Other preview servers share this directory but do not install the IPC aliases.
  // Reject before importing any production owner, even inside a native webview.
  if (invoke !== mockedInvoke) {
    root.textContent =
      "Conversation host harness requires its mocked transport configuration.";
    return;
  }
  const { ClientView } = await import("../src/components/ClientView");
  const { nativeStateObservation } = await import(
    "../src/core/nativeStateObservation"
  );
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
  createRoot(root).render(<Host />);
}
void mountHost();
