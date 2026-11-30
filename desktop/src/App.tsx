import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import {
  ClientView,
  type ProtectedConnectActivity,
} from "./components/ClientView";
import { DcsObservationView } from "./components/DcsObservationView";
import { DeploymentSettings } from "./components/DeploymentSettings";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { FrontendShell } from "./components/FrontendShell";
import { IntentTestingTab } from "./components/intents/IntentTestingTab";
import { GlobalHeader } from "./components/layout/GlobalHeader";
import { GlobalStatusBar } from "./components/layout/GlobalStatusBar";
import { MainLayout } from "./components/layout/MainLayout";
import { Sidebar } from "./components/layout/Sidebar";
import { StateViewerModal } from "./components/StateViewerModal";
import { ConversationPromptSettings } from "./components/settings/ConversationPromptSettings";
import {
  createProviderApplyStore,
  SettingsNavigation,
  type SettingsSection,
} from "./components/settings/SettingsNavigation";
import { ToastContainer } from "./components/toast/ToastContainer";
import { ActionFeedbackView } from "./components/views/ActionFeedbackView";
import { DashboardView } from "./components/views/DashboardView";
import { LaunchReadinessView } from "./components/views/LaunchReadinessView";
import { Phrasebook } from "./components/views/Phrasebook";
import { RadioPanelView } from "./components/views/RadioPanelView";
import {
  RioProviderControls,
  useRioProcessFeed,
} from "./components/views/RioProviderControls";
import { SessionTimelineView } from "./components/views/SessionTimelineView";
import { SettingsView } from "./components/views/SettingsView";
import { SystemHealthView } from "./components/views/SystemHealthView";
import { TelemetryView } from "./components/views/TelemetryView";
import { TranscriptView } from "./components/views/TranscriptView";
import { VoiceHudView } from "./components/views/VoiceHudView";
import {
  integrationTargetChanged,
  refreshDcsTarget,
  retireDcsDocument,
} from "./core/dcsObservation";
import {
  type BootstrapSnapshot,
  connectClient,
  type FrontendView,
  getBootstrap,
  getClientForegroundActivity,
  getFrontendPreferences,
  saveFrontendView,
  selectLocalIntegrationTarget,
} from "./core/deploymentApi";
import { nativeStateObservation } from "./core/nativeStateObservation";
import * as processApi from "./core/processApi";
import { useSettingsSession } from "./core/useSettingsSession";
import { useConnectionStore } from "./stores/connectionStore";
import { useConnectivityStore } from "./stores/connectivityStore";
import { useFlightStore } from "./stores/flightStore";
import { useSessionStore } from "./stores/sessionStore";
import { showToast } from "./stores/toastStore";
import { useUiStore } from "./stores/uiStore";
import { useWorldStore } from "./stores/worldStore";
import "./App.css";

function RuntimeApp({
  bootstrap,
  onBootstrap,
  surfaceVisible,
}: {
  bootstrap: BootstrapSnapshot;
  surfaceVisible: boolean;
  onBootstrap: (next: BootstrapSnapshot) => void;
}) {
  useRioProcessFeed();
  const { initialize: initConnection, coreConnected } = useConnectionStore();
  const rosterSource = useConnectivityStore(
    (s) => s.connectivity?.vaicom_state,
  );
  const comms = useFlightStore((s) => s.comms);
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
      sidebar={
        <Sidebar
          activeTab={activeTab}
          setActiveTab={setActiveTab}
          surfaceVisible={surfaceVisible}
        />
      }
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
            active={surfaceVisible}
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
          <Phrasebook
            comms={
              rosterSource?.connected && !rosterSource.stale ? comms : null
            }
            connected={surfaceVisible && coreConnected}
          />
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

// Connect outlives a mounted view. Only its confirmed native outcome releases
// the coordinator, and the successor can display that same result.
let connectState = { pending: false, error: null as string | null };
const connectListeners = new Set<() => void>();
function publishConnect(pending: boolean, error: string | null = null) {
  connectState = { pending, error };
  for (const listener of connectListeners) listener();
}
function subscribeConnect(listener: () => void) {
  connectListeners.add(listener);
  return () => {
    connectListeners.delete(listener);
  };
}
async function connect(
  endpoint: string,
  release: () => Promise<unknown>,
  activity?: ProtectedConnectActivity,
) {
  const settled = nativeStateObservation.beginConnect();
  if (!settled) return false;
  publishConnect(true);
  let error: string | null = null;
  try {
    let foregroundActivity = activity?.captured;
    if (activity) {
      if (!activity.isCurrent()) return false;
      const captured =
        foregroundActivity ?? (await getClientForegroundActivity());
      if (captured === null || !activity.isCurrent()) return false;
      foregroundActivity = captured;
    }
    // Exact cleanup can fail while the native worker still owns retirement.
    // Connect itself confirms whether the old transport can be replaced.
    await release().catch(() => {});
    if (activity && !activity.isCurrent()) return false;
    await connectClient(endpoint, foregroundActivity);
    return true;
  } catch (cause) {
    error = String(cause);
    return false;
  } finally {
    settled();
    publishConnect(false, error);
  }
}

function LocalIntegrationSelection() {
  const [open, setOpen] = useState(false);
  const [selecting, setSelecting] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const openRef = useRef(false);
  const presentation = useRef(0);
  const pending = useRef<number | null>(null);
  const openingSuspended = useCallback(() => pending.current !== null, []);
  const { view, retire, resume } = useSettingsSession(
    open,
    true,
    true,
    openingSuspended,
  );
  async function select() {
    if (!view?.presentation || pending.current !== null) return;
    const generation = presentation.current;
    pending.current = generation;
    setSelecting(true);
    try {
      const result = await selectLocalIntegrationTarget(view.presentation);
      if (!openRef.current || presentation.current !== generation) return;
      setMessage(
        result.selected
          ? "Local Integration selected."
          : "Local Integration unavailable.",
      );
      if (result.changed) {
        openRef.current = false;
        retire();
        setOpen(false);
      }
    } catch (error) {
      if (openRef.current && presentation.current === generation) {
        setMessage(String(error));
        openRef.current = false;
        retire();
        setOpen(false);
      }
    } finally {
      pending.current = null;
      setSelecting(false);
      if (openRef.current) resume();
    }
  }
  function showSelection() {
    if (!openRef.current) {
      openRef.current = true;
      presentation.current += 1;
      setOpen(true);
    }
  }
  function toggleSelection() {
    if (!openRef.current) {
      showSelection();
      return;
    }
    presentation.current += 1;
    openRef.current = false;
    retire();
    setOpen(false);
  }
  return (
    <>
      <DcsObservationView onChooseSource={showSelection} />
      <section aria-label="DCS observation source">
        <button type="button" onClick={toggleSelection}>
          {open ? "Close source selection" : "Change observation source"}
        </button>
        {open && (
          <div>
            <button
              type="button"
              disabled={!view?.presentation || selecting}
              onClick={() => void select()}
            >
              Select local Integration
            </button>
            {view?.error && <p role="status">{view.error}</p>}
          </div>
        )}
        {message && <p role="status">{message}</p>}
      </section>
    </>
  );
}

function WindowsFrontendPromptSettings() {
  const [open, setOpen] = useState(false);
  const { view } = useSettingsSession(open, true);
  return (
    <>
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
        {open ? "Close conversation prompts" : "Conversation prompts"}
      </button>
      {open && view?.presentation && (
        <ConversationPromptSettings
          key={view.presentation}
          session={view.presentation}
        />
      )}
      {open && view?.error && (
        <p role="status">Local conversation settings are unavailable.</p>
      )}
    </>
  );
}

function NativeConversation({
  bootstrap,
  onBootstrap,
  visible,
  desktopFrontend,
}: {
  bootstrap: BootstrapSnapshot;
  onBootstrap: (next: BootstrapSnapshot) => void;
  visible: boolean;
  desktopFrontend: boolean;
}) {
  const iosClient = bootstrap.config_path === "ios-client-only";
  // A visible iOS WebView can begin a new document without DOM focus.
  const [foreground, setForeground] = useState(
    () => !document.hidden && (iosClient || document.hasFocus()),
  );
  const eligible = visible && foreground;
  const connection = useSyncExternalStore(subscribeConnect, () => connectState);
  useEffect(() => {
    const blur = () => setForeground(false);
    const focus = () => {
      setForeground(!document.hidden);
      if (visible && !document.hidden) nativeStateObservation.retry();
    };
    let wasHidden = document.hidden;
    const visibility = () => {
      const hidden = document.hidden;
      if (iosClient || hidden || wasHidden) setForeground(!hidden);
      wasHidden = hidden;
    };
    if (!iosClient) window.addEventListener("blur", blur);
    window.addEventListener("focus", focus);
    document.addEventListener("visibilitychange", visibility);
    if (iosClient) visibility();
    return () => {
      window.removeEventListener("blur", blur);
      window.removeEventListener("focus", focus);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [iosClient, visible]);
  useEffect(() => {
    nativeStateObservation.setEligible(eligible);
    return () => nativeStateObservation.setEligible(false);
  }, [eligible]);
  return (
    <ClientView
      bootstrap={bootstrap}
      onBootstrap={onBootstrap}
      eligible={eligible}
      surfaceVisible={visible}
      desktopFrontend={desktopFrontend}
      connection={connection}
      onConnect={connect}
      retryObservation={nativeStateObservation.retry}
      clearConnectError={() => {
        if (!connectState.pending && connectState.error) publishConnect(false);
      }}
    />
  );
}

function App({
  integrationSettingsLayout = "sections",
}: {
  integrationSettingsLayout?: "sections" | "shortcuts";
} = {}) {
  const [providerApply] = useState(() =>
    createProviderApplyStore(() => processApi.getProcessStatus()),
  );
  const [section, select] = useState<SettingsSection>("Audio & speech");
  const [frontendView, setFrontendView] = useState<FrontendView | null>();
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
  const fixedFrontend = /(^|[\\/])frontend\.json$/.test(
    bootstrap?.config_path ?? "",
  );
  useEffect(() => {
    if (!fixedFrontend) return;
    let active = true;
    getFrontendPreferences()
      .then((preferences) => {
        if (active) setFrontendView(preferences.last_view);
      })
      .catch(() => {
        if (active) setFrontendView(null);
      });
    return () => {
      active = false;
    };
  }, [fixedFrontend]);
  const canObserveDcs =
    fixedFrontend && bootstrap?.current_mode === "rio_client";
  useEffect(() => {
    if (!canObserveDcs) return;
    window.addEventListener(integrationTargetChanged, refreshDcsTarget);
    window.addEventListener("pagehide", retireDcsDocument);
    return () => {
      window.removeEventListener(integrationTargetChanged, refreshDcsTarget);
      window.removeEventListener("pagehide", retireDcsDocument);
      retireDcsDocument();
    };
  }, [canObserveDcs]);
  if (loadError)
    return (
      <main role="alert">
        Cannot load desktop bootstrap: {loadError}. Check the desktop
        configuration and restart Kiki.
      </main>
    );
  if (!bootstrap || (fixedFrontend && frontendView === undefined))
    return <main>Loading desktop configuration…</main>;
  if (bootstrap.error || !bootstrap.current_mode)
    return (
      <main role="alert">
        <h1>Desktop configuration error</h1>
        <p>{bootstrap.error}</p>
        <p>Configuration: {bootstrap.config_path}</p>
        <p>
          Correct the configuration file at the path above, then restart Kiki.
        </p>
      </main>
    );
  const clientMode = bootstrap.current_mode === "rio_client";
  const appleClient =
    bootstrap.config_path === "ios-client-only" ||
    /^(Mac|iPhone|iPad|iPod)/.test(navigator.platform);
  const windowsClient = /^Win/.test(navigator.platform);
  const native =
    clientMode && appleClient
      ? { kind: "configured" as const }
      : {
          kind: "unavailable" as const,
          reason: appleClient
            ? "Native conversation requires Rio client mode."
            : windowsClient
              ? "For DCS voice on Windows, open Kiki Integration. Integration handles capture, push-to-talk and playback. Rio runs the voice provider selected in Integration under Settings → AI provider."
              : "Native conversation is unavailable on this platform.",
        };
  let observation: ReactNode;
  if (canObserveDcs) {
    observation = windowsClient ? (
      <LocalIntegrationSelection />
    ) : (
      <DcsObservationView />
    );
  }
  return (
    <FrontendShell
      native={native}
      observation={observation}
      initialView={frontendView ?? undefined}
      onViewChange={fixedFrontend ? saveFrontendView : undefined}
      conversation={(visible) => (
        <NativeConversation
          bootstrap={bootstrap}
          onBootstrap={setBootstrap}
          visible={visible}
          desktopFrontend={fixedFrontend}
        />
      )}
      unavailableSettings={
        clientMode && !appleClient ? (
          windowsClient && fixedFrontend ? (
            <WindowsFrontendPromptSettings />
          ) : (
            <DeploymentSettings bootstrap={bootstrap} onChange={setBootstrap} />
          )
        ) : undefined
      }
      runtimeTools={
        clientMode
          ? undefined
          : (visible) => (
              <SettingsNavigation.Provider
                value={
                  integrationSettingsLayout === "sections"
                    ? {
                        providerApply,
                        section,
                        select,
                        ProviderControls: windowsClient
                          ? RioProviderControls
                          : undefined,
                      }
                    : null
                }
              >
                <RuntimeApp
                  bootstrap={bootstrap}
                  onBootstrap={setBootstrap}
                  surfaceVisible={visible}
                />
              </SettingsNavigation.Provider>
            )
      }
    />
  );
}

export default App;
