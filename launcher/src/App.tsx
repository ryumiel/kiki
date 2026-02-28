import { useState, useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { Overlay } from "./components/overlay";
import { IntentTestingTab } from "./components/intents/IntentTestingTab";
import { StateViewerModal } from "./components/StateViewerModal";
import * as coreApi from "./core/coreApi";
import * as audioApi from "./core/audioApi";
import * as pttApi from "./core/pttApi";
import * as processApi from "./core/processApi";
import { getNextMsgId, updateTranscriptMessages } from "./lib/transcript-dedup";
import type { LogMessage, TranscriptPayload } from "./lib/transcript-dedup";
import type { UnifiedState } from "./core/coreApi";
import type { AudioDevice, AudioCaptureStatus } from "./core/audioApi";
import type { PttTxSlot, PttState } from "./core/pttApi";
import type { ProcessStatus } from "./core/processApi";
import { GlobalHeader } from "./components/layout/GlobalHeader";
import { Sidebar, ViewTab } from "./components/layout/Sidebar";
import { GlobalStatusBar } from "./components/layout/GlobalStatusBar";
import { MainLayout } from "./components/layout/MainLayout";
import { DashboardView } from "./components/views/DashboardView";
import { TranscriptView } from "./components/views/TranscriptView";
import { TelemetryView } from "./components/views/TelemetryView";
import { SettingsView } from "./components/views/SettingsView";
import { VoiceHudView } from "./components/views/VoiceHudView";
import { RadioPanelView } from "./components/views/RadioPanelView";
import { ActionFeedbackView } from "./components/views/ActionFeedbackView";
import { SystemHealthView } from "./components/views/SystemHealthView";
import { useUxEvents } from "./hooks/useUxEvents";
import { usePttSession } from "./hooks/usePttSession";
import { useRecognitionPartials } from "./hooks/useRecognitionPartials";
import "./App.css";

function App() {
  const [activeTab, setActiveTab] = useState<ViewTab>("dashboard");

  // UX event hooks — lifted to App level so subscriptions survive tab switches
  const uxEvents = useUxEvents();
  const pttSession = usePttSession();
  const partialText = useRecognitionPartials();
  const [overlayState, setOverlayState] = useState<{message: string, timestamp: number, duration?: number} | null>(null);
  const [messages, setMessages] = useState<LogMessage[]>([]);
  const [agentStatus, setAgentStatus] = useState<"idle" | "listening" | "processing" | "responding">("idle");

  useEffect(() => {
    let cancelled = false;
    const unlisteners: (() => void)[] = [];

    const safeSubscribe = <T,>(
      eventName: string,
      handler: (event: { payload: T }) => void,
    ) => {
      listen<T>(eventName, (event) => {
        if (!cancelled) handler(event);
      }).then(unlisten => {
        if (cancelled) {
          unlisten();
        } else {
          unlisteners.push(unlisten);
        }
      });
    };

    safeSubscribe<{message: string, duration?: number}>('overlay-trigger', (event) => {
      setOverlayState({
        message: event.payload.message,
        duration: event.payload.duration,
        timestamp: Date.now()
      });
      
      setMessages(prev => {
        const newMsg: LogMessage = {
          id: getNextMsgId(),
          timestamp: Date.now(),
          speaker: "System",
          text: event.payload.message,
          isFinal: true
        };
        const updated = [...prev, newMsg];
        if (updated.length > 100) updated.shift();
        return updated;
      });
    });

    safeSubscribe<TranscriptPayload>('transcript-event', (event) => {
      setMessages(prev => updateTranscriptMessages(prev, event.payload));
    });

    safeSubscribe<{ state: "idle" | "listening" | "processing" | "responding" }>('agent-status', (event) => {
      const { state } = event.payload;
      setAgentStatus(state);
      
      setMessages(prev => {
        const updated = [...prev];
        const lastMsg = updated[updated.length - 1];
        
        if (lastMsg?.isStatus) {
            updated.pop();
        }

        if (state === "listening") {
            updated.push({
                id: getNextMsgId(),
                timestamp: Date.now(),
                speaker: "System",
                text: "Listening...",
                isFinal: false,
                isStatus: true
            });
        } else if (state === "processing") {
             updated.push({
                id: getNextMsgId(),
                timestamp: Date.now(),
                speaker: "Jarvis",
                text: "Thinking...",
                isFinal: false,
                isStatus: true
            });
        } else if (state === "responding") {
            const currentLast = updated[updated.length - 1];
            if (!currentLast || currentLast.speaker !== "Jarvis" || currentLast.isStatus) {
                 updated.push({
                    id: getNextMsgId(),
                    timestamp: Date.now(),
                    speaker: "Jarvis",
                    text: "Responding...",
                    isFinal: false,
                    isStatus: true
                });
            }
        }
        
        if (updated.length > 100) updated.shift();
        return updated;
      });
    });

    return () => {
      cancelled = true;
      unlisteners.forEach(u => u());
    };
  }, []);


  const [processStatus, setProcessStatus] = useState<ProcessStatus[]>([]);
  const [loading, setLoading] = useState(true);
  
  const [inputDevices, setInputDevices] = useState<AudioDevice[]>([]);
  const [selectedDevice, setSelectedDevice] = useState<string | null>(null);
  const [outputDevices, setOutputDevices] = useState<AudioDevice[]>([]);
  const [selectedOutputDevice, setSelectedOutputDevice] = useState<string | null>(null);
  const [audioCaptureStatus, setAudioCaptureStatus] = useState<AudioCaptureStatus | null>(null);
  const [pttState, setPttState] = useState<PttState | null>(null);
  const [coreState, setCoreState] = useState<UnifiedState | null>(null);
  const [coreConnected, setCoreConnected] = useState(false);
  const [appVersion, setAppVersion] = useState("");
  const [appMode, setAppMode] = useState("");
  const [stateViewerOpen, setStateViewerOpen] = useState(false);
  const [stateViewerData, setStateViewerData] = useState<Record<string, unknown> | null>(null);
  const [copyFeedback, setCopyFeedback] = useState("Copy JSON");

  // Dev controls: simulate holding PTT buttons via UI toggles
  const [devPttOverrides, setDevPttOverrides] = useState<Record<PttTxSlot, boolean>>({
    TX1: false,
    TX2: false,
    TX3: false,
    TX4: false,
  });

  useEffect(() => {
    const interval = setInterval(async () => {
      try {
        const status = await processApi.getProcessStatus();
        setProcessStatus(status);
      } catch (e) {
        console.error("Failed to get process status:", e);
      }
    }, 2000);
    return () => clearInterval(interval);
  }, []);

  useEffect(() => {
    let cancelled = false;

    const pollCoreApi = async () => {
      try {
        const [health, state] = await Promise.all([
          coreApi.getHealth(),
          coreApi.getState(),
        ]);
        if (cancelled) return;
        void health;
         setCoreState(state);
        setCoreConnected(true);
      } catch {
        if (cancelled) return;
        setCoreConnected(false);
        setCoreState(null);
      }
    };

    pollCoreApi();
    const interval = setInterval(pollCoreApi, 2000);
    return () => {
      cancelled = true;
      clearInterval(interval);
    };
  }, []);

  useEffect(() => {
    async function loadData() {
      try {
        const [devices, outDevices] = await Promise.all([
          audioApi.getInputDevices(),
          audioApi.getOutputDevices(),
        ]);
        setInputDevices(devices);
        const defaultDevice = devices.find((d: AudioDevice) => d.is_default);
        if (defaultDevice) {
          setSelectedDevice(defaultDevice.id);
        }

        setOutputDevices(outDevices);
        const defaultOutput = outDevices.find((d: AudioDevice) => d.is_default);
        if (defaultOutput) {
          setSelectedOutputDevice(defaultOutput.id);
        }
      } catch (e) {
        console.error("Failed to load data:", e);
      } finally {
        setLoading(false);
      }
    }
    loadData();
  }, []);

  useEffect(() => {
    if (activeTab !== "settings" && activeTab !== "comms" && activeTab !== "telemetry") return;
    
    const interval = setInterval(async () => {
      try {
        const [captureStatus, ptt] = await Promise.all([
          audioApi.getAudioCaptureStatus(),
          pttApi.getPttState(),
        ]);
        setAudioCaptureStatus(captureStatus);
        setPttState(ptt);

        const captured = await pttApi.pollCapturedBinding();
        if (captured) {
          await pttApi.setPttBinding(captured.channel, captured.binding);
          const updatedPtt = await pttApi.getPttState();
          setPttState(updatedPtt);
        }
      } catch (e) {
        console.error("Failed to get audio/PTT status:", e);
      }
    }, 200);
    return () => clearInterval(interval);
  }, [activeTab]);

  useEffect(() => {
    const fetchVersionAndMode = async () => {
      try {
        const version = await getVersion();
        setAppVersion(version);
      } catch (e) {
        console.error("Failed to get app version:", e);
        setAppVersion("");
      }

      try {
        const mode = await processApi.getAppMode();
        setAppMode(mode);
      } catch (e) {
        console.error("Failed to get app mode:", e);
        setAppMode("");
      }
    };

    fetchVersionAndMode();
  }, []);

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

  const toggleDevPtt = async (channel: PttTxSlot) => {
    const isCurrentlyPressed = devPttOverrides[channel];
    const newState = !isCurrentlyPressed;
    setDevPttOverrides(prev => ({
      ...prev,
      [channel]: newState
    }));
    try {
      await pttApi.simulatePtt(channel, newState);
    } catch (e) {
      console.error("Failed to simulate PTT:", e);
    }
  };

  if (loading) {
    return <div className="loading-screen">Loading Jarvis...</div>;
  }

  return (
    <MainLayout
      header={
        <GlobalHeader
          appVersion={appVersion}
          appMode={appMode}
          coreConnected={coreConnected}
          coreState={coreState}
        />
      }
      sidebar={<Sidebar activeTab={activeTab} setActiveTab={setActiveTab} />}
      footer={<GlobalStatusBar pttState={pttState} agentStatus={agentStatus} />}
    >
      {activeTab === "dashboard" && (
        <DashboardView
          coreState={coreState}
          coreConnected={coreConnected}
          processStatus={processStatus}
          setMessages={setMessages}
          getNextMsgId={getNextMsgId}
        />
      )}
      {activeTab === "settings" && (
        <SettingsView
          onAgentRestart={async () => { 
            try {
              await processApi.restartAgent();
            } catch (e) {
              console.error("Failed to restart agent:", e);
            }
          }}
          inputDevices={inputDevices}
          outputDevices={outputDevices}
          selectedDevice={selectedDevice}
          setSelectedDevice={setSelectedDevice}
          selectedOutputDevice={selectedOutputDevice}
          setSelectedOutputDevice={setSelectedOutputDevice}
          audioCaptureStatus={audioCaptureStatus}
          pttState={pttState}
          setPttState={setPttState}
          devPttOverrides={devPttOverrides}
          toggleDevPtt={toggleDevPtt}
        />
      )}
      {activeTab === "comms" && (
        <TranscriptView
          messages={messages}
          agentConnected={coreState?.status?.agent?.connected ?? false}
          agentStatus={agentStatus}
          devPttOverrides={devPttOverrides}
          toggleDevPtt={toggleDevPtt}
        />
      )}
      {activeTab === "telemetry" && (
        <TelemetryView
          coreState={coreState}
          coreConnected={coreConnected}
          openStateViewer={openStateViewer}
          copyStateToClipboard={copyStateToClipboard}
          copyFeedback={copyFeedback}
        />
      )}
      {activeTab === "voice-hud" && (
        <VoiceHudView uxEvents={uxEvents} pttSession={pttSession} partialText={partialText} />
      )}
      {activeTab === "radio-panel" && <RadioPanelView coreState={coreState} />}
      {activeTab === "action-feedback" && <ActionFeedbackView uxEvents={uxEvents} />}
      {activeTab === "system-health" && <SystemHealthView />}
      {activeTab === "intents" && <IntentTestingTab />}

      {overlayState && (
        <Overlay 
          message={overlayState.message} 
          duration={overlayState.duration} 
          timestamp={overlayState.timestamp} 
        />
      )}
      <StateViewerModal
        isOpen={stateViewerOpen}
        onClose={() => setStateViewerOpen(false)}
        data={stateViewerData}
      />
    </MainLayout>
  );
}

export default App;
