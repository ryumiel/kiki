import { useEffect, useState } from "react";
import { ClientView } from "./components/ClientView";
import { DeploymentSettings } from "./components/DeploymentSettings";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { IntentTestingTab } from "./components/intents/IntentTestingTab";
import { GlobalHeader } from "./components/layout/GlobalHeader";
import { GlobalStatusBar } from "./components/layout/GlobalStatusBar";
import { MainLayout } from "./components/layout/MainLayout";
import { Sidebar } from "./components/layout/Sidebar";
import { StateViewerModal } from "./components/StateViewerModal";
import { ToastContainer } from "./components/toast/ToastContainer";
import { ActionFeedbackView } from "./components/views/ActionFeedbackView";
import { CallabilityView } from "./components/views/CallabilityView";
import { DashboardView } from "./components/views/DashboardView";
import { LaunchReadinessView } from "./components/views/LaunchReadinessView";
import { RadioPanelView } from "./components/views/RadioPanelView";
import { SessionTimelineView } from "./components/views/SessionTimelineView";
import { SettingsView } from "./components/views/SettingsView";
import { SystemHealthView } from "./components/views/SystemHealthView";
import { TelemetryView } from "./components/views/TelemetryView";
import { TranscriptView } from "./components/views/TranscriptView";
import { VoiceHudView } from "./components/views/VoiceHudView";
import { type BootstrapSnapshot, getBootstrap } from "./core/deploymentApi";
import * as processApi from "./core/processApi";
import { useConnectionStore } from "./stores/connectionStore";
import { useSessionStore } from "./stores/sessionStore";
import { showToast } from "./stores/toastStore";
import { useUiStore } from "./stores/uiStore";
import { useWorldStore } from "./stores/worldStore";
import "./App.css";

function RuntimeApp({
  bootstrap,
  onBootstrap,
}: {
  bootstrap: BootstrapSnapshot;
  onBootstrap: (next: BootstrapSnapshot) => void;
}) {
  const { initialize: initConnection } = useConnectionStore();
  const { coreState } = useWorldStore();
  const { initialize: initSession } = useSessionStore();
  const {
    activeTab,
    setActiveTab,
    loading,
    stateViewerOpen,
    setStateViewerOpen,
    stateViewerData,
    setStateViewerData,
    copyFeedback,
    setCopyFeedback,
    initialize: initUi,
  } = useUiStore();

  useEffect(() => {
    let cancelled = false;
    const unlisteners: (() => void)[] = [];

    initConnection()
      .then((cleanup) => {
        if (cancelled) {
          cleanup();
        } else {
          unlisteners.push(cleanup);
        }
      })
      .catch((e) => {
        console.error("Failed to initialize connection store:", e);
        showToast("error", "Failed to initialize connection store");
      });
    initSession()
      .then((cleanup) => {
        if (cancelled) {
          cleanup();
        } else {
          unlisteners.push(cleanup);
        }
      })
      .catch((e) => {
        console.error("Failed to initialize session store:", e);
        showToast("error", "Failed to initialize session store");
      });
    initUi();

    return () => {
      cancelled = true;
      unlisteners.forEach((u) => {
        u();
      });
    };
  }, [initConnection, initSession, initUi]);

  const openStateViewer = () => {
    setStateViewerData(coreState as Record<string, unknown> | null);
    setStateViewerOpen(true);
  };

  const copyStateToClipboard = async () => {
    try {
      await navigator.clipboard.writeText(JSON.stringify(coreState, null, 2));
      setCopyFeedback("Copied!");
      setTimeout(() => setCopyFeedback("Copy JSON"), 2000);
    } catch {
      setCopyFeedback("Failed to copy");
      setTimeout(() => setCopyFeedback("Copy JSON"), 2000);
    }
  };

  if (loading) {
    return <div className="loading-screen">Loading Kiki...</div>;
  }

  return (
    <MainLayout
      header={<GlobalHeader />}
      sidebar={<Sidebar activeTab={activeTab} setActiveTab={setActiveTab} />}
      footer={<GlobalStatusBar />}
    >
      {activeTab === "dashboard" && (
        <ErrorBoundary viewName="Dashboard">
          <DashboardView />
        </ErrorBoundary>
      )}
      {activeTab === "settings" && (
        <ErrorBoundary viewName="Settings">
          <SettingsView
            bootstrap={bootstrap}
            onBootstrap={onBootstrap}
            onRioRestart={async () => {
              try {
                await processApi.restartRio();
              } catch (e) {
                console.error("Failed to restart Rio:", e);
                showToast("error", "Failed to restart Rio");
              }
            }}
          />
        </ErrorBoundary>
      )}
      {activeTab === "comms" && (
        <ErrorBoundary viewName="Comms">
          <TranscriptView />
        </ErrorBoundary>
      )}
      {activeTab === "telemetry" && (
        <ErrorBoundary viewName="Telemetry">
          <TelemetryView
            openStateViewer={openStateViewer}
            copyStateToClipboard={copyStateToClipboard}
            copyFeedback={copyFeedback}
          />
        </ErrorBoundary>
      )}
      {activeTab === "voice-hud" && (
        <ErrorBoundary viewName="Voice HUD">
          <VoiceHudView />
        </ErrorBoundary>
      )}
      {activeTab === "radio-panel" && (
        <ErrorBoundary viewName="Radio Panel">
          <RadioPanelView />
        </ErrorBoundary>
      )}
      {activeTab === "action-feedback" && (
        <ErrorBoundary viewName="Action Feedback">
          <ActionFeedbackView />
        </ErrorBoundary>
      )}
      {activeTab === "system-health" && (
        <ErrorBoundary viewName="System Health">
          <SystemHealthView />
        </ErrorBoundary>
      )}
      {activeTab === "launch-readiness" && (
        <ErrorBoundary viewName="Launch Readiness">
          <LaunchReadinessView />
        </ErrorBoundary>
      )}
      {activeTab === "session-timeline" && (
        <ErrorBoundary viewName="Session Timeline">
          <SessionTimelineView />
        </ErrorBoundary>
      )}
      {activeTab === "callability" && (
        <ErrorBoundary viewName="Callability">
          <CallabilityView />
        </ErrorBoundary>
      )}
      {activeTab === "intents" && (
        <ErrorBoundary viewName="Intents">
          <IntentTestingTab />
        </ErrorBoundary>
      )}

      <ToastContainer />
      <StateViewerModal
        isOpen={stateViewerOpen}
        onClose={() => setStateViewerOpen(false)}
        data={stateViewerData}
      />
    </MainLayout>
  );
}

function App() {
  const [bootstrap, setBootstrap] = useState<BootstrapSnapshot | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    void getBootstrap()
      .then((snapshot) => {
        if (active) setBootstrap(snapshot);
      })
      .catch((e) => {
        if (active) setLoadError(String(e));
      });
    return () => {
      active = false;
    };
  }, []);
  if (loadError)
    return (
      <main role="alert">
        Cannot load desktop bootstrap: {loadError}. Check the desktop
        configuration and restart Kiki.
      </main>
    );
  if (!bootstrap) return <main>Loading desktop configuration…</main>;
  if (bootstrap.error || !bootstrap.current_mode)
    return (
      <main role="alert">
        <h1>Desktop configuration error</h1>
        <p>{bootstrap.error}</p>
        <p>Configuration: {bootstrap.config_path}</p>
        <DeploymentSettings bootstrap={bootstrap} onChange={setBootstrap} />
      </main>
    );
  if (bootstrap.current_mode === "rio_client")
    return <ClientView bootstrap={bootstrap} onBootstrap={setBootstrap} />;
  return <RuntimeApp bootstrap={bootstrap} onBootstrap={setBootstrap} />;
}

export default App;
