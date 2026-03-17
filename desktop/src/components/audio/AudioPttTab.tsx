import { listen } from "@tauri-apps/api/event";
import React, {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import * as audioApi from "../../core/audioApi";
import type {
  AircraftSummary,
  AircraftTxSlotDef,
  CapturedBinding,
  PttTxSlot,
} from "../../core/pttApi";
import * as pttApi from "../../core/pttApi";
import * as settingsApi from "../../core/settingsApi";
import { useAutoSave } from "../../hooks/useAutoSave";
import { showToast } from "../../stores/toastStore";
import { useUiStore } from "../../stores/uiStore";
import { useWorldStore } from "../../stores/worldStore";

interface Settings {
  audio: {
    input_device: string | null;
    output_device: string | null;
    input_volume: number;
    output_volume: number;
    agent_volume?: number;
    sfx_volume?: number;
    system_volume?: number;
  };
  xai?: {
    voice?: string;
  };
}

export function AudioPttTab() {
  const pttState = useWorldStore((s) => s.pttState);
  const audioHealth = useWorldStore((s) => s.audioHealth);
  const inputDevices = useUiStore((s) => s.inputDevices);
  const outputDevices = useUiStore((s) => s.outputDevices);
  const selectedDevice = useUiStore((s) => s.selectedDevice);
  const setSelectedDevice = useUiStore((s) => s.setSelectedDevice);
  const selectedOutputDevice = useUiStore((s) => s.selectedOutputDevice);
  const setSelectedOutputDevice = useUiStore((s) => s.setSelectedOutputDevice);
  const devPttOverrides = useUiStore((s) => s.devPttOverrides);

  // Derive AudioCaptureStatus from audioHealth push events
  const audioCaptureStatus = audioHealth
    ? {
        is_running: audioHealth.is_running,
        is_ptt_active: audioHealth.is_ptt_active,
        device_name: audioHealth.device_name,
      }
    : null;

  const [inputVolume, setInputVolume] = useState(70);
  const [outputVolume, setOutputVolume] = useState(80);
  const [agentVolume, setAgentVolume] = useState(100);
  const [sfxVolume, setSfxVolume] = useState(100);
  const [systemVolume, setSystemVolume] = useState(100);
  const [sampleError, setSampleError] = useState<string | null>(null);
  const [isLoaded, setIsLoaded] = useState(false);
  const [fullSettings, setFullSettings] = useState<Settings | null>(null);

  useEffect(() => {
    settingsApi
      .getSettings<Settings>()
      .then((settings) => {
        if (settings.audio) {
          // Migration guard: if value > 1.0, it was saved from buggy UI in 0-100 scale
          const rawIn = settings.audio.input_volume ?? 0.7;
          const rawOut = settings.audio.output_volume ?? 0.8;
          setInputVolume(
            rawIn > 1.0 ? Math.round(rawIn) : Math.round(rawIn * 100),
          );
          setOutputVolume(
            rawOut > 1.0 ? Math.round(rawOut) : Math.round(rawOut * 100),
          );

          setAgentVolume(
            Math.round((settings.audio.agent_volume ?? 1.0) * 100),
          );
          setSfxVolume(Math.round((settings.audio.sfx_volume ?? 1.0) * 100));
          setSystemVolume(
            Math.round((settings.audio.system_volume ?? 1.0) * 100),
          );
        }
        setFullSettings(settings);
        setIsLoaded(true);
      })
      .catch((e) => {
        console.error("Failed to load settings:", e);
        showToast("error", "Failed to load audio settings");
      });
  }, []);

  // Build auto-save data object from current state
  const autoSaveData = useMemo(
    () => ({
      inputVolume,
      outputVolume,
      agentVolume,
      sfxVolume,
      systemVolume,
      selectedDevice,
      selectedOutputDevice,
    }),
    [
      inputVolume,
      outputVolume,
      agentVolume,
      sfxVolume,
      systemVolume,
      selectedDevice,
      selectedOutputDevice,
    ],
  );

  useAutoSave(
    async (_data) => {
      const settings =
        fullSettings ?? (await settingsApi.getSettings<Settings>());
      const updated: Settings = {
        ...settings,
        audio: {
          input_device: selectedDevice,
          output_device: selectedOutputDevice,
          input_volume: inputVolume / 100,
          output_volume: outputVolume / 100,
          agent_volume: agentVolume / 100,
          sfx_volume: sfxVolume / 100,
          system_volume: systemVolume / 100,
        },
      };
      await settingsApi.saveSettings(updated);
      setFullSettings(updated);
    },
    autoSaveData,
    { enabled: isLoaded, debounceMs: 1000 },
  );

  // Audio level is pushed via audio-health event (10Hz when active) — no polling needed
  const audioLevel = audioHealth?.rms_level ?? 0;

  const handlePlaySample = async () => {
    setSampleError(null);
    try {
      const settings = await settingsApi.getSettings<Settings>();
      const voiceId = settings.xai?.voice ?? "Sal";
      await audioApi.playVoiceSample(voiceId, selectedOutputDevice);
    } catch (e) {
      const errorMsg = String(e);
      setSampleError(errorMsg);
      setTimeout(() => setSampleError(null), 10000);
    }
  };

  const handleStartCapture = async () => {
    try {
      await audioApi.startAudioCapture(selectedDevice);
    } catch (e) {
      console.error("Failed to start audio capture:", e);
      showToast("error", "Failed to start audio capture");
    }
  };

  const handleStopCapture = async () => {
    try {
      await audioApi.stopAudioCapture();
    } catch (e) {
      console.error("Failed to stop audio capture:", e);
      showToast("error", "Failed to stop audio capture");
    }
  };

  const handleStartListening = async (channel: PttTxSlot) => {
    try {
      await pttApi.startPttListening(channel);
    } catch (e) {
      console.error("Failed to start PTT listening:", e);
      showToast("error", "Failed to start PTT listening");
    }
  };

  const handleClearBinding = async (channel: PttTxSlot) => {
    try {
      await pttApi.setPttBinding(channel, null, selectedAircraft ?? undefined);
      if (selectedAircraft) loadAircraftData(selectedAircraft);
    } catch (e) {
      console.error("Failed to clear PTT binding:", e);
      showToast("error", "Failed to clear PTT binding");
    }
  };

  const handleOutputDeviceChange = async (deviceId: string) => {
    setSelectedOutputDevice(deviceId);
    try {
      await audioApi.setOutputDevice(deviceId);
    } catch (e) {
      console.error("Failed to set output device:", e);
      showToast("error", "Failed to set output device");
    }
  };

  const handleLaneVolumeChange = async (
    lane: "agent" | "sfx" | "system",
    value: number,
  ) => {
    if (lane === "agent") setAgentVolume(value);
    if (lane === "sfx") setSfxVolume(value);
    if (lane === "system") setSystemVolume(value);

    try {
      await audioApi.setLaneVolume(lane, value / 100.0);
    } catch (e) {
      console.error(`Failed to set ${lane} volume:`, e);
      showToast("error", `Failed to update ${lane} volume`);
    }
  };

  // Aircraft & dynamic TX slot state
  const [availableAircraft, setAvailableAircraft] = useState<AircraftSummary[]>(
    [],
  );
  const [selectedAircraft, setSelectedAircraft] = useState<string | null>(null);
  const [txSlots, setTxSlots] = useState<AircraftTxSlotDef[]>([]);
  const [aircraftBindings, setAircraftBindings] = useState<
    Record<string, pttApi.PttBinding>
  >({});

  // Load available aircraft on mount
  useEffect(() => {
    pttApi
      .getAvailableAircraft()
      .then((aircraft) => {
        setAvailableAircraft(aircraft);
        if (aircraft.length > 0 && !selectedAircraft) {
          setSelectedAircraft(aircraft[0].id);
        }
      })
      .catch((e) => console.error("Failed to load aircraft list:", e));
  }, [selectedAircraft]);

  // Load TX slots and bindings when aircraft changes
  const loadAircraftData = useCallback((aircraftId: string) => {
    pttApi
      .getAircraftTxSlots(aircraftId)
      .then(setTxSlots)
      .catch((e) => console.error("Failed to load TX slots:", e));
    pttApi
      .getAircraftPttBindings(aircraftId)
      .then(setAircraftBindings)
      .catch((e) => console.error("Failed to load aircraft bindings:", e));
  }, []);

  useEffect(() => {
    if (selectedAircraft) {
      loadAircraftData(selectedAircraft);
    }
  }, [selectedAircraft, loadAircraftData]);

  // Track selectedAircraft in a ref so the captured-binding listener always
  // sees the latest value without needing to re-subscribe on every change.
  const selectedAircraftRef = useRef(selectedAircraft);
  selectedAircraftRef.current = selectedAircraft;

  // Listen for ptt-binding-captured events and re-save with the correct aircraftId.
  // This ensures per-aircraft persistence even when DCS is not running.
  useEffect(() => {
    let cancelled = false;
    const setup = listen<CapturedBinding>(
      "ptt-binding-captured",
      async (event) => {
        if (cancelled) return;
        const { channel, binding } = event.payload;
        const aircraft = selectedAircraftRef.current;
        if (aircraft) {
          try {
            await pttApi.setPttBinding(channel, binding, aircraft);
            loadAircraftData(aircraft);
          } catch (e) {
            console.error(
              "Failed to persist captured binding for aircraft:",
              e,
            );
          }
        }
      },
    );
    return () => {
      cancelled = true;
      setup.then((unlisten) => unlisten());
      // Cancel listening mode if component unmounts while listening
      pttApi.stopPttListening().catch(() => {});
    };
  }, [loadAircraftData]);

  return (
    <div className="tab-content audio-tab">
      <div className="panel">
        <h2>Audio Devices</h2>
        <div className="form-group" style={{ marginBottom: "15px" }}>
          <label
            htmlFor="audio-input-device"
            style={{ display: "block", marginBottom: "5px" }}
          >
            Input Device
          </label>
          <select
            id="audio-input-device"
            value={selectedDevice || ""}
            onChange={(e) => setSelectedDevice(e.target.value || null)}
            style={{
              width: "100%",
              padding: "8px",
              borderRadius: "4px",
              border: "1px solid #555",
              backgroundColor: "#2a2a2a",
              color: "#fff",
            }}
          >
            {inputDevices.map((device) => (
              <option key={device.id} value={device.id}>
                {device.name} {device.is_default ? "(Default)" : ""}
              </option>
            ))}
          </select>
        </div>

        <div className="form-group" style={{ marginBottom: "15px" }}>
          <label
            htmlFor="audio-input-volume"
            style={{ display: "block", marginBottom: "5px" }}
          >
            Input Volume
          </label>
          <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
            <input
              id="audio-input-volume"
              type="range"
              min="0"
              max="100"
              value={inputVolume}
              onChange={(e) => setInputVolume(Number(e.target.value))}
              style={{ flex: 1 }}
            />
            <span style={{ minWidth: "40px", textAlign: "right" }}>
              {inputVolume}%
            </span>
          </div>
          {audioCaptureStatus?.is_running && (
            <div
              style={{
                width: "100%",
                height: "8px",
                backgroundColor: "#333",
                borderRadius: "4px",
                marginTop: "8px",
              }}
            >
              <div
                style={{
                  width: `${Math.min(audioLevel * 100, 100)}%`,
                  height: "100%",
                  backgroundColor: "var(--success, #4caf50)",
                  transition: "width 0.1s",
                  borderRadius: "4px",
                }}
              />
            </div>
          )}
        </div>

        <div className="form-group" style={{ marginBottom: "15px" }}>
          <label
            htmlFor="audio-output-device"
            style={{ display: "block", marginBottom: "5px" }}
          >
            Output Device
          </label>
          <select
            id="audio-output-device"
            value={selectedOutputDevice || ""}
            onChange={(e) => handleOutputDeviceChange(e.target.value)}
            style={{
              width: "100%",
              padding: "8px",
              borderRadius: "4px",
              border: "1px solid #555",
              backgroundColor: "#2a2a2a",
              color: "#fff",
            }}
          >
            {outputDevices.map((device) => (
              <option key={device.id} value={device.id}>
                {device.name} {device.is_default ? "(Default)" : ""}
              </option>
            ))}
          </select>
        </div>

        <div className="form-group" style={{ marginBottom: "15px" }}>
          <label
            htmlFor="audio-output-volume"
            style={{ display: "block", marginBottom: "5px" }}
          >
            Output Volume
          </label>
          <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
            <input
              id="audio-output-volume"
              type="range"
              min="0"
              max="100"
              value={outputVolume}
              onChange={(e) => setOutputVolume(Number(e.target.value))}
              style={{ flex: 1 }}
            />
            <span style={{ minWidth: "40px", textAlign: "right" }}>
              {outputVolume}%
            </span>
          </div>
          <button
            type="button"
            className="control-btn"
            onClick={handlePlaySample}
            disabled={!selectedOutputDevice}
            style={{
              marginTop: "8px",
              width: "100%",
              padding: "6px",
              cursor: "pointer",
            }}
          >
            Play Sample
          </button>
          {sampleError && (
            <div
              style={{ color: "#f44336", fontSize: "12px", marginTop: "4px" }}
            >
              {sampleError}
            </div>
          )}
        </div>

        <div
          style={{
            marginTop: "20px",
            marginBottom: "20px",
            padding: "15px",
            backgroundColor: "#252525",
            borderRadius: "8px",
          }}
        >
          <h3 style={{ marginTop: 0, marginBottom: "15px" }}>Volume</h3>

          <div style={{ marginBottom: "15px" }}>
            <label
              htmlFor="audio-agent-volume"
              style={{ display: "block", marginBottom: "5px" }}
            >
              Agent Voice
            </label>
            <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
              <input
                id="audio-agent-volume"
                type="range"
                min="0"
                max="100"
                value={agentVolume}
                onChange={(e) =>
                  handleLaneVolumeChange("agent", Number(e.target.value))
                }
                style={{ flex: 1 }}
              />
              <span style={{ minWidth: "40px", textAlign: "right" }}>
                {agentVolume}%
              </span>
            </div>
          </div>

          <div style={{ marginBottom: "15px" }}>
            <label
              htmlFor="audio-sfx-volume"
              style={{ display: "block", marginBottom: "5px" }}
            >
              SFX
            </label>
            <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
              <input
                id="audio-sfx-volume"
                type="range"
                min="0"
                max="100"
                value={sfxVolume}
                onChange={(e) =>
                  handleLaneVolumeChange("sfx", Number(e.target.value))
                }
                style={{ flex: 1 }}
              />
              <span style={{ minWidth: "40px", textAlign: "right" }}>
                {sfxVolume}%
              </span>
            </div>
          </div>

          <div style={{ marginBottom: "15px" }}>
            <label
              htmlFor="audio-system-volume"
              style={{ display: "block", marginBottom: "5px" }}
            >
              System
            </label>
            <div style={{ display: "flex", alignItems: "center", gap: "10px" }}>
              <input
                id="audio-system-volume"
                type="range"
                min="0"
                max="100"
                value={systemVolume}
                onChange={(e) =>
                  handleLaneVolumeChange("system", Number(e.target.value))
                }
                style={{ flex: 1 }}
              />
              <span style={{ minWidth: "40px", textAlign: "right" }}>
                {systemVolume}%
              </span>
            </div>
          </div>
        </div>

        <div className="status-grid" style={{ marginBottom: "15px" }}>
          <div className="status-item">
            <span className="label">Capture Status</span>
            <span
              className={`value ${audioCaptureStatus?.is_running ? "ok" : "stopped"}`}
            >
              {audioCaptureStatus?.is_running ? "Running" : "Stopped"}
            </span>
          </div>
          {audioCaptureStatus?.is_running && (
            <div className="status-item">
              <span className="label">Active Device</span>
              <span className="value">
                {audioCaptureStatus.device_name || "Unknown"}
              </span>
            </div>
          )}
          <div className="status-item">
            <span className="label">PTT Active</span>
            <span
              className={`value ${audioCaptureStatus?.is_ptt_active ? "ok" : "stopped"}`}
            >
              {audioCaptureStatus?.is_ptt_active ? "Yes" : "No"}
            </span>
          </div>
        </div>

        <div className="button-group" style={{ display: "flex", gap: "10px" }}>
          <button
            type="button"
            className="control-btn start"
            onClick={handleStartCapture}
            disabled={audioCaptureStatus?.is_running}
            style={{ opacity: audioCaptureStatus?.is_running ? 0.6 : 1 }}
          >
            Start Capture
          </button>
          <button
            type="button"
            className="control-btn stop"
            onClick={handleStopCapture}
            disabled={!audioCaptureStatus?.is_running}
            style={{ opacity: !audioCaptureStatus?.is_running ? 0.6 : 1 }}
          >
            Stop Capture
          </button>
        </div>
      </div>

      <div className="panel" style={{ marginTop: "20px" }}>
        <h2>Push-To-Talk Bindings</h2>

        <div className="form-group" style={{ marginBottom: "15px" }}>
          <label
            htmlFor="audio-selected-aircraft"
            style={{ display: "block", marginBottom: "5px" }}
          >
            Aircraft
          </label>
          <select
            id="audio-selected-aircraft"
            value={selectedAircraft || ""}
            onChange={(e) => setSelectedAircraft(e.target.value || null)}
            style={{
              width: "100%",
              padding: "8px",
              borderRadius: "4px",
              border: "1px solid #555",
              backgroundColor: "#2a2a2a",
              color: "#fff",
            }}
          >
            {availableAircraft.map((a) => (
              <option key={a.id} value={a.id}>
                {a.display_name}
              </option>
            ))}
          </select>
        </div>

        {pttState?.is_listening && (
          <div
            style={{
              padding: "15px",
              backgroundColor: "rgba(255, 193, 7, 0.2)",
              border: "1px solid #ffc107",
              borderRadius: "4px",
              marginBottom: "15px",
              textAlign: "center",
            }}
          >
            Listening for input... Press any joystick button.
          </div>
        )}

        <div
          className="ptt-grid"
          style={{
            display: "grid",
            gridTemplateColumns: "1fr 2fr 100px",
            gap: "10px",
            alignItems: "center",
          }}
        >
          <div
            className="grid-header"
            style={{
              fontWeight: "bold",
              borderBottom: "1px solid #444",
              paddingBottom: "5px",
            }}
          >
            TX Slot
          </div>
          <div
            className="grid-header"
            style={{
              fontWeight: "bold",
              borderBottom: "1px solid #444",
              paddingBottom: "5px",
            }}
          >
            Binding
          </div>
          <div
            className="grid-header"
            style={{
              fontWeight: "bold",
              borderBottom: "1px solid #444",
              paddingBottom: "5px",
            }}
          >
            Actions
          </div>

          {txSlots.map(({ slot, label }) => {
            const binding =
              aircraftBindings[slot] ?? pttState?.bindings?.[slot];
            const isListening = pttState?.listening_channel === slot;
            const isActive =
              pttState?.active_channel === slot || devPttOverrides[slot];

            return (
              <React.Fragment key={slot}>
                <div
                  className={`channel-label ${isActive ? "active-channel" : ""}`}
                  style={{
                    color: isActive ? "#4caf50" : "#ccc",
                    fontWeight: isActive ? "bold" : "normal",
                  }}
                >
                  {slot} ({label}) {isActive && "(TX)"}
                </div>
                <div
                  className="channel-binding"
                  style={{
                    fontFamily: "monospace",
                    color: binding ? "#fff" : "#666",
                    fontStyle: binding ? "normal" : "italic",
                  }}
                >
                  {isListening
                    ? "Listening..."
                    : binding?.display_name || "No binding"}
                </div>
                <div
                  className="channel-actions"
                  style={{ display: "flex", gap: "5px" }}
                >
                  {!binding ? (
                    <button
                      type="button"
                      className="control-btn small"
                      onClick={() => handleStartListening(slot)}
                      disabled={pttState?.is_listening}
                      style={{ padding: "2px 8px", fontSize: "12px" }}
                    >
                      Bind
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="control-btn small stop"
                      onClick={() => handleClearBinding(slot)}
                      style={{ padding: "2px 8px", fontSize: "12px" }}
                    >
                      Clear
                    </button>
                  )}
                </div>
              </React.Fragment>
            );
          })}
        </div>
      </div>
    </div>
  );
}
