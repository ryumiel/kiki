import { useState, useEffect } from "react";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getVersion } from "@tauri-apps/api/app";
import { Overlay } from "./components/overlay";
import { IntentTestingTab } from "./components/intents/IntentTestingTab";
import { StateViewerModal } from "./components/StateViewerModal";
import * as coreApi from "./core/coreApi";
import { getNextMsgId, updateTranscriptMessages } from "./lib/transcript-dedup";
import type { LogMessage, TranscriptPayload } from "./lib/transcript-dedup";
import type { UnifiedState } from "./core/coreApi";
import { GlobalHeader } from "./components/layout/GlobalHeader";
import { Sidebar, ViewTab } from "./components/layout/Sidebar";
import { GlobalStatusBar } from "./components/layout/GlobalStatusBar";
import { MainLayout } from "./components/layout/MainLayout";
import { DashboardView } from "./components/views/DashboardView";
import { TranscriptView } from "./components/views/TranscriptView";
import { TelemetryView } from "./components/views/TelemetryView";
import { SettingsView } from "./components/views/SettingsView";
import "./App.css";

export interface AudioDevice {
  id: string;
  name: string;
  is_default: boolean;
}

export interface AudioCaptureStatus {
  is_running: boolean;
  is_ptt_active: boolean;
  device_name: string | null;
}

// ── PTT Types ──

export type PttChannel = 
  | "Radio1"
  | "Radio2"
  | "Ics"
  | "JarvisDirect"
  | "ReservedMp";

export interface JoystickButton {
  device_uuid: string | null;
  device_name: string;
  button_code: number;
}

export interface PttBinding {
  button: JoystickButton;
  display_name: string;
}

export interface PttState {
  active_channel: PttChannel | null;
  bindings: Record<PttChannel, PttBinding>;
  is_listening: boolean;
  listening_channel: PttChannel | null;
}

export interface CapturedBinding {
  channel: PttChannel;
  binding: PttBinding;
}

export interface ProcessStatus {
  name: string;
  state: "Stopped" | "Starting" | "Running" | "Stopping" | { Failed: string };
  pid: number | null;
  uptime_seconds: number | null;
}

function App() {
  const [activeTab, setActiveTab] = useState<ViewTab>("dashboard");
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
  const [devPttOverrides, setDevPttOverrides] = useState<Record<PttChannel, boolean>>({
    Radio1: false,
    Radio2: false,
    Ics: false,
    JarvisDirect: false,
    ReservedMp: false,
  });

  useEffect(() => {
    const interval = setInterval(async () => {
      try {
        const status = await invoke<ProcessStatus[]>("get_process_status");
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
          invoke<AudioDevice[]>("get_input_devices"),
          invoke<AudioDevice[]>("get_output_devices"),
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
          invoke<AudioCaptureStatus>("get_audio_capture_status"),
          invoke<PttState>("get_ptt_state"),
        ]);
        setAudioCaptureStatus(captureStatus);
        setPttState(ptt);
        
        const captured = await invoke<CapturedBinding | null>("poll_captured_binding");
        if (captured) {
          await invoke("set_ptt_binding", { channel: captured.channel, binding: captured.binding });
          const updatedPtt = await invoke<PttState>("get_ptt_state");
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
        const mode = await invoke<string>("get_app_mode");
        setAppMode(mode);
      } catch (e) {
        console.error("Failed to get app mode:", e);
        setAppMode("");
      }
    };

    fetchVersionAndMode();
  }, []);

  const formatUptime = (seconds: number) => {
    const h = Math.floor(seconds / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    const s = seconds % 60;
    if (h > 0) return `${h}h ${m}m ${s}s`;
    return `${m}m ${s}s`;
  };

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

  const toggleDevPtt = async (channel: PttChannel) => {
    const isCurrentlyPressed = devPttOverrides[channel];
    const newState = !isCurrentlyPressed;
    setDevPttOverrides(prev => ({
      ...prev,
      [channel]: newState
    }));
    try {
      await invoke("simulate_ptt", { channel, pressed: newState });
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
              await invoke("restart_agent");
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
