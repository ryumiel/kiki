import { useCallback, useEffect, useState } from "react";
import * as settingsApi from "../../core/settingsApi";
import { showToast } from "../../stores/toastStore";
import { VrOverlaySettings } from "./VrOverlaySettings";

interface SettingsTabProps {
  onAgentRestart: () => void;
}

interface Settings {
  dcs: {
    install_path: string | null;
    saved_games_path: string | null;
    auto_detect: boolean;
  };
  services: {
    auto_start: boolean;
    start_on_boot: boolean;
  };
  audio: {
    input_device?: string | null;
    output_device?: string | null;
    input_volume?: number | null;
    output_volume?: number | null;
    agent_volume?: number | null;
    sfx_volume?: number | null;
    system_volume?: number | null;
  } | null;
  xai?: {
    voice?: string | null;
    model?: string | null;
  };
  ptt: unknown;
}

import type { ConfigKeyInfo } from "../../core/settingsApi";

type GroupedKeys = Record<string, ConfigKeyInfo[]>;

interface DcsPathEditorProps {
  configKey: ConfigKeyInfo;
  editValue: string;
  setEditValue: (val: string) => void;
}

function DcsPathEditor({
  configKey,
  editValue,
  setEditValue,
}: DcsPathEditorProps) {
  const [detectedPath, setDetectedPath] = useState<string | null>(null);

  const detectPaths = async () => {
    try {
      const result = await settingsApi.detectDcsPaths();
      if (configKey.key === "dcs.install-path") {
        setDetectedPath(result.install_path);
      } else {
        setDetectedPath(result.saved_games_path);
      }
    } catch (e) {
      console.error("DCS detection failed:", e);
      setDetectedPath(null);
    }
  };

  return (
    <div
      style={{
        display: "flex",
        flexDirection: "column",
        gap: "8px",
        flex: 1,
      }}
    >
      <input
        type="text"
        value={editValue}
        onChange={(e) => setEditValue(e.target.value)}
        style={{
          padding: "6px 8px",
          borderRadius: "4px",
          border: "1px solid var(--accent)",
          backgroundColor: "var(--bg-primary)",
          color: "var(--text-primary)",
          fontSize: "0.875rem",
        }}
      />
      {detectedPath && (
        <div style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>
          Auto-detected: {detectedPath}
        </div>
      )}
      <button
        type="button"
        onClick={detectPaths}
        style={{
          padding: "4px 8px",
          fontSize: "0.75rem",
          borderRadius: "4px",
          border: "1px solid var(--accent)",
          backgroundColor: "var(--bg-secondary)",
          color: "var(--text-primary)",
          cursor: "pointer",
        }}
      >
        Re-detect
      </button>
    </div>
  );
}

export function SettingsTab({ onAgentRestart }: SettingsTabProps) {
  const [activeSubTab, setActiveSubTab] = useState<"general" | "vr">("general");
  const [configKeys, setConfigKeys] = useState<ConfigKeyInfo[]>([]);
  const [editingKey, setEditingKey] = useState<string | null>(null);
  const [editValue, setEditValue] = useState<string>("");
  const [loading, setLoading] = useState<boolean>(true);
  const [error, setError] = useState<string | null>(null);

  const loadConfig = useCallback(async () => {
    try {
      const [allKeys, settings] = await Promise.all([
        settingsApi.getAllConfigKeys(),
        settingsApi.getSettings<Settings>(),
      ]);

      // Merge settings values into config keys
      const merged = allKeys.map((k) => {
        const copy = { ...k };
        if (copy.file === "settings") {
          const audio = settings.audio;
          if (copy.key === "audio.input-device")
            copy.current_value = audio?.input_device ?? null;
          if (copy.key === "audio.output-device")
            copy.current_value = audio?.output_device ?? null;
          if (copy.key === "audio.input-volume")
            copy.current_value =
              audio?.input_volume != null
                ? audio.input_volume.toString()
                : null;
          if (copy.key === "audio.output-volume")
            copy.current_value =
              audio?.output_volume != null
                ? audio.output_volume.toString()
                : null;
          if (copy.key === "audio.agent-volume")
            copy.current_value =
              audio?.agent_volume != null
                ? audio.agent_volume.toString()
                : null;
          if (copy.key === "audio.sfx-volume")
            copy.current_value =
              audio?.sfx_volume != null ? audio.sfx_volume.toString() : null;
          if (copy.key === "audio.system-volume")
            copy.current_value =
              audio?.system_volume != null
                ? audio.system_volume.toString()
                : null;
          if (copy.key === "dcs.install-path")
            copy.current_value = settings.dcs.install_path;
          if (copy.key === "dcs.saved-games-path")
            copy.current_value = settings.dcs.saved_games_path;
          if (copy.key === "dcs.auto-detect")
            copy.current_value = settings.dcs.auto_detect.toString();
          if (copy.key === "services.auto-start")
            copy.current_value = settings.services.auto_start.toString();
          if (copy.key === "services.start-on-boot")
            copy.current_value = settings.services.start_on_boot.toString();
          if (copy.key === "xai.voice")
            copy.current_value = settings.xai?.voice ?? null;
        }
        return copy;
      });

      setConfigKeys(merged);
      setLoading(false);
    } catch (e) {
      setError(String(e));
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    loadConfig();
  }, [loadConfig]);

  const groupedKeys: GroupedKeys = {
    "API Keys & Secrets": configKeys.filter((k) => k.secret),
    "Voice & Model": configKeys.filter(
      (k) =>
        (k.key.startsWith("xai.") || k.key.startsWith("livekit.")) && !k.secret,
    ),
    Network: configKeys.filter(
      (k) => k.key.startsWith("agent.") || k.key.startsWith("core."),
    ),
    "DCS Paths": configKeys.filter((k) => k.key.startsWith("dcs.")),
    Services: configKeys.filter((k) => k.key.startsWith("services.")),
  };

  const startEditing = (key: ConfigKeyInfo) => {
    setEditingKey(key.key);
    // For secrets, start with empty value (masked values aren't useful to edit)
    setEditValue(
      key.secret ? "" : key.current_value || key.default_value || "",
    );
  };

  const cancelEditing = () => {
    setEditingKey(null);
    setEditValue("");
  };

  const handleSave = async (key: ConfigKeyInfo) => {
    try {
      if (key.file === "env") {
        await settingsApi.setEnvValue(key.key, editValue);
        if (key.key === "xai.api-key") onAgentRestart();
      } else {
        // Settings file keys — read current, update specific field, save back
        const current = await settingsApi.getSettings<Settings>();
        const updated = { ...current };

        switch (key.key) {
          case "audio.input-device":
            updated.audio = {
              ...updated.audio,
              input_device: editValue || null,
            };
            break;
          case "audio.output-device":
            updated.audio = {
              ...updated.audio,
              output_device: editValue || null,
            };
            break;
          case "audio.input-volume":
            updated.audio = {
              ...updated.audio,
              input_volume: editValue ? parseFloat(editValue) : null,
            };
            break;
          case "audio.output-volume":
            updated.audio = {
              ...updated.audio,
              output_volume: editValue ? parseFloat(editValue) : null,
            };
            break;
          case "audio.agent-volume":
            updated.audio = {
              ...updated.audio,
              agent_volume: editValue ? parseFloat(editValue) : null,
            };
            break;
          case "audio.sfx-volume":
            updated.audio = {
              ...updated.audio,
              sfx_volume: editValue ? parseFloat(editValue) : null,
            };
            break;
          case "audio.system-volume":
            updated.audio = {
              ...updated.audio,
              system_volume: editValue ? parseFloat(editValue) : null,
            };
            break;
          case "dcs.install-path":
            updated.dcs = {
              ...updated.dcs,
              install_path: editValue || null,
            };
            break;
          case "dcs.saved-games-path":
            updated.dcs = {
              ...updated.dcs,
              saved_games_path: editValue || null,
            };
            break;
          case "dcs.auto-detect":
            updated.dcs = {
              ...updated.dcs,
              auto_detect: editValue === "true",
            };
            break;
          case "services.auto-start":
            updated.services = {
              ...updated.services,
              auto_start: editValue === "true",
            };
            break;
          case "services.start-on-boot":
            updated.services = {
              ...updated.services,
              start_on_boot: editValue === "true",
            };
            break;
          case "xai.voice":
            updated.xai = {
              ...updated.xai,
              voice: editValue || null,
            };
            break;
        }

        await settingsApi.saveSettings(updated);
      }

      setEditingKey(null);
      setEditValue("");
      await loadConfig();
      showToast("success", "Setting saved");
    } catch (e) {
      console.error("Failed to save:", e);
      showToast("error", "Failed to save setting");
    }
  };

  const handleKeyDown = (
    e: React.KeyboardEvent<HTMLInputElement | HTMLSelectElement>,
    key: ConfigKeyInfo,
  ) => {
    if (e.key === "Enter") handleSave(key);
    if (e.key === "Escape") cancelEditing();
  };

  const renderValue = (key: ConfigKeyInfo) => {
    if (key.current_value === null || key.current_value === "") {
      // Show default value if available and not a secret
      if (key.default_value && !key.secret) {
        return (
          <span style={{ color: "var(--text-secondary)" }}>
            {key.default_value}{" "}
            <span style={{ fontStyle: "italic" }}>(default)</span>
          </span>
        );
      }
      return (
        <span style={{ color: "var(--text-secondary)", fontStyle: "italic" }}>
          not set
        </span>
      );
    }
    if (key.value_type === "bool") {
      return (
        <span
          style={{
            color:
              key.current_value === "true"
                ? "var(--success)"
                : "var(--text-secondary)",
          }}
        >
          {key.current_value}
        </span>
      );
    }
    return <span>{key.current_value}</span>;
  };

  const renderEditor = (key: ConfigKeyInfo) => {
    // Voice dropdown for xai.voice
    if (key.key === "xai.voice") {
      const voices = [
        { id: "Ara", desc: "Warm, friendly" },
        { id: "Eve", desc: "Energetic, upbeat" },
        { id: "Leo", desc: "Authoritative, strong" },
        { id: "Rex", desc: "Confident, clear" },
        { id: "Sal", desc: "Smooth, balanced" },
      ];

      return (
        <select
          value={editValue}
          onChange={(e) => setEditValue(e.target.value)}
          style={{
            flex: 1,
            padding: "6px 8px",
            borderRadius: "4px",
            border: "1px solid var(--accent)",
            backgroundColor: "var(--bg-primary)",
            color: "var(--text-primary)",
            fontSize: "0.875rem",
          }}
        >
          {voices.map((v) => (
            <option key={v.id} value={v.id}>
              {v.id} — {v.desc}
            </option>
          ))}
        </select>
      );
    }

    if (key.key === "dcs.install-path" || key.key === "dcs.saved-games-path") {
      return (
        <DcsPathEditor
          configKey={key}
          editValue={editValue}
          setEditValue={setEditValue}
        />
      );
    }

    if (key.value_type === "bool") {
      return (
        <select
          value={editValue}
          onChange={(e) => setEditValue(e.target.value)}
          onKeyDown={(e) => handleKeyDown(e, key)}
          style={{
            flex: 1,
            padding: "6px 8px",
            borderRadius: "4px",
            border: "1px solid var(--accent)",
            backgroundColor: "var(--bg-primary)",
            color: "var(--text-primary)",
            fontSize: "0.875rem",
          }}
        >
          <option value="true">true</option>
          <option value="false">false</option>
        </select>
      );
    }

    return (
      <input
        type={key.secret ? "password" : "text"}
        value={editValue}
        onChange={(e) => setEditValue(e.target.value)}
        onKeyDown={(e) => handleKeyDown(e, key)}
        placeholder={key.secret ? "Enter new value..." : key.description}
        style={{
          flex: 1,
          padding: "6px 8px",
          borderRadius: "4px",
          border: "1px solid var(--accent)",
          backgroundColor: "var(--bg-primary)",
          color: "var(--text-primary)",
          fontSize: "0.875rem",
          outline: "none",
        }}
      />
    );
  };

  return (
    <div className="tab-content settings-tab">
      <div
        style={{
          display: "flex",
          borderBottom: "1px solid rgba(255,255,255,0.1)",
          marginBottom: "20px",
        }}
      >
        <button
          type="button"
          onClick={() => setActiveSubTab("general")}
          style={{
            padding: "10px 20px",
            background: "transparent",
            border: "none",
            borderBottom:
              activeSubTab === "general"
                ? "2px solid var(--accent)"
                : "2px solid transparent",
            color:
              activeSubTab === "general"
                ? "var(--text-primary)"
                : "var(--text-secondary)",
            cursor: "pointer",
            fontSize: "0.9rem",
            fontWeight: activeSubTab === "general" ? "bold" : "normal",
          }}
        >
          General
        </button>
        <button
          type="button"
          onClick={() => setActiveSubTab("vr")}
          style={{
            padding: "10px 20px",
            background: "transparent",
            border: "none",
            borderBottom:
              activeSubTab === "vr"
                ? "2px solid var(--accent)"
                : "2px solid transparent",
            color:
              activeSubTab === "vr"
                ? "var(--text-primary)"
                : "var(--text-secondary)",
            cursor: "pointer",
            fontSize: "0.9rem",
            fontWeight: activeSubTab === "vr" ? "bold" : "normal",
          }}
        >
          VR Overlay
        </button>
      </div>

      {activeSubTab === "vr" ? (
        <VrOverlaySettings />
      ) : (
        <>
          {loading && (
            <div
              className="panel"
              style={{ textAlign: "center", padding: "40px" }}
            >
              <span style={{ color: "var(--text-secondary)" }}>
                Loading configuration...
              </span>
            </div>
          )}
          {error && (
            <div
              className="panel"
              style={{
                borderLeft: "3px solid var(--error)",
                padding: "var(--spacing-md)",
              }}
            >
              <span style={{ color: "var(--error)" }}>Error: {error}</span>
            </div>
          )}
          {!loading && !error && (
            <div className="panel">
              <h2>Settings</h2>
              <p
                style={{
                  color: "var(--text-secondary)",
                  fontSize: "0.85rem",
                  marginBottom: "var(--spacing-lg)",
                  marginTop: 0,
                }}
              >
                Click any value to edit. Press Enter to save, Escape to cancel.
              </p>

              {Object.entries(groupedKeys).map(
                ([category, keys]) =>
                  keys.length > 0 && (
                    <div key={category} style={{ marginBottom: "28px" }}>
                      <h3
                        style={{
                          fontSize: "0.95rem",
                          color: "var(--accent)",
                          borderBottom: "1px solid rgba(255,255,255,0.08)",
                          paddingBottom: "var(--spacing-sm)",
                          marginBottom: "var(--spacing-sm)",
                          marginTop: 0,
                          textTransform: "uppercase",
                          letterSpacing: "0.05em",
                        }}
                      >
                        {category}
                      </h3>
                      {keys.map((key) => (
                        <div
                          key={key.key}
                          data-testid={`config-row-${key.key}`}
                          style={{
                            display: "flex",
                            alignItems: "center",
                            padding: "10px 0",
                            borderBottom: "1px solid rgba(255,255,255,0.03)",
                            gap: "var(--spacing-md)",
                          }}
                        >
                          {/* Key name + description */}
                          <div style={{ flex: "0 0 220px", minWidth: 0 }}>
                            <div
                              style={{
                                fontFamily: "monospace",
                                fontSize: "0.85rem",
                                color: "var(--text-primary)",
                              }}
                            >
                              {key.key}
                            </div>
                            <div
                              style={{
                                fontSize: "0.75rem",
                                color: "var(--text-secondary)",
                                marginTop: "2px",
                                whiteSpace: "nowrap",
                                overflow: "hidden",
                                textOverflow: "ellipsis",
                              }}
                              title={key.description}
                            >
                              {key.description}
                            </div>
                          </div>

                          {/* Value / Editor */}
                          <div
                            style={{
                              flex: 1,
                              display: "flex",
                              alignItems: "center",
                              gap: "8px",
                              minWidth: 0,
                            }}
                          >
                            {editingKey === key.key ? (
                              <>
                                {renderEditor(key)}
                                <button
                                  type="button"
                                  onClick={() => handleSave(key)}
                                  style={{
                                    padding: "4px 12px",
                                    fontSize: "0.8rem",
                                    backgroundColor: "var(--accent)",
                                    color: "#fff",
                                    border: "none",
                                    borderRadius: "4px",
                                    cursor: "pointer",
                                  }}
                                >
                                  Save
                                </button>
                                <button
                                  type="button"
                                  onClick={(e) => {
                                    e.stopPropagation();
                                    cancelEditing();
                                  }}
                                  style={{
                                    padding: "4px 12px",
                                    fontSize: "0.8rem",
                                    backgroundColor: "transparent",
                                    color: "var(--text-secondary)",
                                    border: "1px solid rgba(255,255,255,0.15)",
                                    borderRadius: "4px",
                                    cursor: "pointer",
                                  }}
                                >
                                  Cancel
                                </button>
                              </>
                            ) : (
                              <button
                                type="button"
                                onClick={() => startEditing(key)}
                                data-testid={`config-value-${key.key}`}
                                style={{
                                  appearance: "none",
                                  cursor: "pointer",
                                  padding: "4px 8px",
                                  borderRadius: "4px",
                                  fontFamily: "monospace",
                                  fontSize: "0.85rem",
                                  backgroundColor: "rgba(255,255,255,0.03)",
                                  border: "1px solid transparent",
                                  transition:
                                    "border-color 0.15s, background-color 0.15s",
                                  flex: 1,
                                  minWidth: 0,
                                  overflow: "hidden",
                                  textOverflow: "ellipsis",
                                  whiteSpace: "nowrap",
                                  textAlign: "left",
                                }}
                                onMouseEnter={(e) => {
                                  e.currentTarget.style.borderColor =
                                    "rgba(255,255,255,0.15)";
                                  e.currentTarget.style.backgroundColor =
                                    "rgba(255,255,255,0.06)";
                                }}
                                onMouseLeave={(e) => {
                                  e.currentTarget.style.borderColor =
                                    "transparent";
                                  e.currentTarget.style.backgroundColor =
                                    "rgba(255,255,255,0.03)";
                                }}
                                title="Click to edit"
                              >
                                {renderValue(key)}
                              </button>
                            )}
                          </div>

                          {/* Type badge */}
                          <div
                            style={{
                              flex: "0 0 auto",
                              fontSize: "0.7rem",
                              color: "var(--text-secondary)",
                              backgroundColor: "rgba(255,255,255,0.05)",
                              padding: "2px 8px",
                              borderRadius: "10px",
                              fontFamily: "monospace",
                            }}
                          >
                            {key.value_type}
                          </div>
                        </div>
                      ))}
                    </div>
                  ),
              )}
            </div>
          )}
        </>
      )}
    </div>
  );
}
