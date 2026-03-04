import { useState, useEffect, useRef } from "react";
import { useDebouncedCallback } from "../../hooks/useDebounce";
import * as settingsApi from "../../core/settingsApi";
import * as vrApi from "../../core/vrApi";
import type { VrSettings, ZoneConfig, ProfileId, ProfileInfo } from "../../core/vrApi";
import { useAutoSave } from "../../hooks/useAutoSave";
import { showToast } from "../../stores/toastStore";

interface FullSettings {
  vr?: VrSettings;
  [key: string]: any;
}

const ZONES = [
  "top-left", "top-center", "top-right",
  "middle-left", "center", "middle-right",
  "bottom-left", "bottom-center", "bottom-right"
];

const PRESETS = [
  { id: "dark", label: "Dark Mode" },
  { id: "cockpit", label: "Cockpit Green" },
  { id: "high-contrast", label: "High Contrast" },
];

const FLIGHT_PHASES = [
  "Startup", "Taxi", "Takeoff", "Enroute",
  "Bfm", "Refuel", "Approach", "Landing", "Shutdown",
];

export function VrOverlaySettings() {
  const [settings, setSettings] = useState<VrSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [isLoaded, setIsLoaded] = useState(false);
  const [isLivePreview, setIsLivePreview] = useState(false);
  const [profiles, setProfiles] = useState<ProfileInfo[]>([]);
  const [activeProfileId, setActiveProfileId] = useState<ProfileId>("custom");
  const fullSettingsRef = useRef<FullSettings | null>(null);
  const savedSettingsRef = useRef<VrSettings | null>(null);
  const isLivePreviewRef = useRef(false);

  useEffect(() => {
    loadSettings();
  }, []);

  // Keep isLivePreviewRef in sync with state
  useEffect(() => {
    isLivePreviewRef.current = isLivePreview;
  }, [isLivePreview]);

  // Cleanup: revert to saved settings on unmount if live preview is active
  useEffect(() => {
    return () => {
      if (isLivePreviewRef.current && savedSettingsRef.current) {
        vrApi.updateVrPreview(savedSettingsRef.current).catch(
          (e) => console.error("[LivePreview] revert on unmount failed:", e)
        );
      }
    };
  }, []);

  const loadSettings = async () => {
    try {
      const [s, profileList] = await Promise.all([
        settingsApi.getSettings<FullSettings>(),
        vrApi.listVrProfiles().catch(() => [] as vrApi.ProfileInfo[]),
      ]);
      fullSettingsRef.current = s;
      setProfiles(profileList);

      const vrSettings = s.vr ?? {
        safe_zone_deg: 5.0,
        cylinder_radius_m: 1.5,
        cylinder_vertical_offset_m: 0.0,
        theme_preset: "dark",
        style_overrides: {
          subtitle_font_size: null, comms_font_size: null, checklist_font_size: null,
          padding_px: null, bg_color: null, text_color: null, border_color: null, opacity: null
        },
        subtitle: { enabled: true, anchor: "bottom-center", max_stack: 1, dismiss_ms: 5000, width_m: 1.05, depth_m: 0.20, slice_count: 8 },
        comms_card: { enabled: true, anchor: "bottom-left", max_stack: 2, dismiss_ms: 8000, width_m: 0.95, depth_m: 0.34, slice_count: 8 },
        checklist: { enabled: true, anchor: "middle-right", max_stack: 1, dismiss_ms: 0, width_m: 0.95, depth_m: 0.36, slice_count: 8 },
        dnd_phases: ["Approach", "Landing"],
      };

      setSettings(vrSettings);
      savedSettingsRef.current = vrSettings;

      // Detect active profile
      vrApi.getActiveVrProfile(vrSettings)
        .then(ap => setActiveProfileId(ap.id))
        .catch(() => setActiveProfileId("custom"));

      setLoading(false);
      setIsLoaded(true);
    } catch (e) {
      console.error("Failed to load settings", e);
      showToast("error", "Failed to load VR overlay settings");
      setLoading(false);
    }
  };

  const handleApplyProfile = async (profileId: ProfileId) => {
    if (!settings) return;
    try {
      const newSettings = await vrApi.applyVrProfile(profileId, settings);
      setSettings(newSettings);
      setActiveProfileId(profileId);
    } catch (e) {
      console.error("Failed to apply profile", e);
      showToast("error", "Failed to apply VR profile");
    }
  };

  // Auto-save: fires 500ms after settings change (once loaded)
  const { saving } = useAutoSave(
    async (currentSettings: VrSettings) => {
      const fs = fullSettingsRef.current;
      if (!fs) return;
      const updated = { ...fs, vr: currentSettings };
      await settingsApi.saveSettings(updated);
      fullSettingsRef.current = updated;
      savedSettingsRef.current = currentSettings;
    },
    settings as VrSettings,
    { enabled: isLoaded && settings !== null, debounceMs: 500 }
  );


  const handleToggleLivePreview = async () => {
    if (!isLivePreview) {
      // Turning ON
      setIsLivePreview(true);
      // Send current settings immediately
      if (settings) {
        vrApi.updateVrPreview(settings).catch((e) => {
          console.error("[LivePreview] initial update failed:", e);
          showToast("error", "Failed to update live preview");
        });
      }
      // Launch preview window if not already running
      if (!isLivePreviewRef.current) {
        // Note: isLivePreviewRef is synced via effect, but we set it here optimistically to avoid race
        isLivePreviewRef.current = true;
        vrApi.launchPreview().catch((e) => {
          console.error("[LivePreview] launch_preview failed:", e);
          showToast("error", "Failed to launch live preview");
          isLivePreviewRef.current = false;
        });
      }
    } else {
      // Turning OFF
      setIsLivePreview(false);
      // isLivePreviewRef will be updated by effect, but we can stop immediately
      vrApi.stopPreview().catch((e) => {
        console.error("[LivePreview] stop_preview failed:", e);
        showToast("error", "Failed to stop live preview");
      });
    }
  };

  const launchPreview = async () => {
    try {
      await vrApi.launchPreview();
    } catch (e) {
      console.error("Failed to launch preview", e);
      showToast("error", "Failed to launch preview window");
    }
  };

  const debouncedPreviewUpdate = useDebouncedCallback(
    (currentSettings: VrSettings) => {
      vrApi.updateVrPreview(currentSettings).catch((e) => {
        console.error("[LivePreview] update_vr_preview failed:", e);
        showToast("error", "Failed to update live preview");
      });
    },
    300
  );

  useEffect(() => {
    if (isLivePreview && settings) {
      debouncedPreviewUpdate(settings);
    }
  }, [settings, isLivePreview]);



  const updateWidget = (widget: "subtitle" | "comms_card" | "checklist", updates: Partial<ZoneConfig>) => {
    if (!settings) return;
    setSettings({
      ...settings,
      [widget]: { ...settings[widget], ...updates }
    });
  };

  const updateGlobal = (updates: Partial<VrSettings>) => {
    if (!settings) return;
    setSettings({ ...settings, ...updates });
  };


  if (loading || !settings) {
    return (
        <div style={{ padding: "40px", textAlign: "center", color: "var(--text-secondary)" }}>
            Loading configuration...
        </div>
    );
  }

  // --- Render Helpers ---

  const renderGrid = () => {
    return (
      <div style={{ 
          display: "grid", 
          gridTemplateColumns: "1fr 1fr 1fr", 
          gap: "8px", 
          width: "300px", 
          aspectRatio: "1/1",
          margin: "0 auto"
      }}>
        {ZONES.map(zone => {
            const isCenter = zone === "center";
            // Check usage
            const usedBy: string[] = [];
            if (settings.subtitle.enabled && settings.subtitle.anchor === zone) usedBy.push("Subtitle");
            if (settings.comms_card.enabled && settings.comms_card.anchor === zone) usedBy.push("Comms");
            if (settings.checklist.enabled && settings.checklist.anchor === zone) usedBy.push("Checklist");

            const isOccupied = usedBy.length > 0;
            const hasConflict = usedBy.length > 1;
            const isWarning = isCenter && isOccupied;

            return (
                <div key={zone} style={{
                    backgroundColor: isOccupied 
                        ? (hasConflict ? "rgba(255, 50, 50, 0.3)" : (isWarning ? "rgba(255, 165, 0, 0.2)" : "var(--accent-dim)")) 
                        : "rgba(255, 255, 255, 0.05)",
                    border: `1px solid ${isOccupied ? "var(--accent)" : "rgba(255, 255, 255, 0.1)"}`,
                    borderRadius: "4px",
                    display: "flex",
                    flexDirection: "column",
                    alignItems: "center",
                    justifyContent: "center",
                    fontSize: "0.7rem",
                    color: isOccupied ? "var(--text-primary)" : "var(--text-secondary)",
                    textAlign: "center",
                    padding: "4px"
                }}>
                    {usedBy.map(u => <div key={u}>{u}</div>)}
                    {isWarning && <div style={{color: "orange", marginTop: "2px"}}>⚠️ Blocked</div>}
                </div>
            );
        })}
      </div>
    );
  };

  const renderWidgetControl = (
      title: string, 
      widgetKey: "subtitle" | "comms_card" | "checklist", 
      config: ZoneConfig
  ) => {
    return (
        <div style={{ 
            backgroundColor: "rgba(255,255,255,0.03)", 
            padding: "16px", 
            borderRadius: "8px",
            marginBottom: "16px",
            borderLeft: config.enabled ? "3px solid var(--accent)" : "3px solid transparent"
        }}>
            <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "12px" }}>
                <div style={{ fontWeight: "bold", color: "var(--text-primary)" }}>{title}</div>
                <label style={{ display: "flex", alignItems: "center", gap: "8px", fontSize: "0.85rem", cursor: "pointer" }}>
                    <input 
                        type="checkbox" 
                        checked={config.enabled} 
                        onChange={e => updateWidget(widgetKey, { enabled: e.target.checked })} 
                    />
                    Enabled
                </label>
            </div>

            {config.enabled && (
                <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "16px" }}>
                    <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                        <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Zone</label>
                        <select 
                            value={config.anchor} 
                            onChange={e => updateWidget(widgetKey, { anchor: e.target.value })}
                            style={{ padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                        >
                            {ZONES.map(z => <option key={z} value={z}>{z}</option>)}
                        </select>
                    </div>

                    <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                        <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Max Stack (1-8)</label>
                        <input 
                            type="number" min="1" max="8" 
                            value={config.max_stack} 
                            onChange={e => updateWidget(widgetKey, { max_stack: parseInt(e.target.value) || 1 })}
                            style={{ padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                        />
                    </div>

                    <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                        <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Dismiss (ms, 0=sticky)</label>
                        <input 
                            type="number" min="0" step="500"
                            value={config.dismiss_ms} 
                            onChange={e => updateWidget(widgetKey, { dismiss_ms: parseInt(e.target.value) || 0 })}
                            style={{ padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                        />
                    </div>

                    <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                         <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Size (Width / Depth)</label>
                         <div style={{ display: "flex", gap: "8px" }}>
                            <div style={{flex: 1}}>
                                <input 
                                    type="range" min="0.5" max="2.0" step="0.05"
                                    value={config.width_m} 
                                    onChange={e => updateWidget(widgetKey, { width_m: parseFloat(e.target.value) })}
                                    style={{ width: "100%" }}
                                    title={`Width: ${config.width_m}m`}
                                />
                            </div>
                            <div style={{flex: 1}}>
                                <input 
                                    type="range" min="0.1" max="1.0" step="0.05"
                                    value={config.depth_m} 
                                    onChange={e => updateWidget(widgetKey, { depth_m: parseFloat(e.target.value) })}
                                    style={{ width: "100%" }}
                                    title={`Depth: ${config.depth_m}m`}
                                />
                            </div>
                         </div>
                    </div>
                </div>
            )}
        </div>
    );
  };

  return (
    <div style={{ paddingBottom: "40px" }}>
        <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", marginBottom: "20px" }}>
            <h2 style={{ margin: 0 }}>VR Overlay Config</h2>
            <div style={{ display: "flex", gap: "12px", alignItems: "center" }}>
                <button
                    onClick={handleToggleLivePreview}
                    style={{
                        backgroundColor: isLivePreview ? '#22c55e' : '#6b7280',
                        color: 'white',
                        padding: '8px 16px',
                        borderRadius: '6px',
                        border: 'none',
                        cursor: 'pointer',
                        fontWeight: 'bold',
                    }}
                >
                    Live Preview: {isLivePreview ? 'ON' : 'OFF'}
                </button>
                <button 
                    onClick={launchPreview}
                    style={{ 
                        padding: "8px 16px", 
                        borderRadius: "4px", 
                        backgroundColor: "var(--bg-secondary)", 
                        color: "var(--text-primary)", 
                        border: "1px solid var(--accent)",
                        cursor: "pointer" 
                    }}
                >
                    Launch Preview
                </button>
                <span style={{
                    fontSize: '12px',
                    whiteSpace: 'nowrap',
                    color: saving ? 'var(--text-secondary)' : '#22c55e',
                    minWidth: '60px',
                }}>
                    {saving ? 'Saving...' : '✓ Saved'}
                </span>
            </div>
        </div>

        <div style={{ display: "flex", gap: "24px", alignItems: "flex-start" }}>
            {/* Left Column: Visuals & Global */}
            <div style={{ flex: "0 0 320px" }}>
                <div style={{ 
                    backgroundColor: "rgba(0,0,0,0.2)", 
                    borderRadius: "8px", 
                    padding: "20px", 
                    marginBottom: "20px",
                    border: "1px solid rgba(255,255,255,0.05)"
                }}>
                    <div style={{ marginBottom: "16px", textAlign: "center", color: "var(--text-secondary)", fontSize: "0.8rem" }}>
                        ZONE VISUALIZER (Pilot View)
                    </div>
                    {renderGrid()}
                    <div style={{ marginTop: "12px", fontSize: "0.75rem", color: "var(--text-secondary)", textAlign: "center", fontStyle: "italic" }}>
                        "Center" blocks HUD/sight. Use with caution.
                    </div>
                </div>

                {/* Profile Selector */}
                {profiles.length > 0 && (
                    <div style={{
                        backgroundColor: "rgba(255,255,255,0.03)",
                        borderRadius: "8px",
                        padding: "16px",
                        marginBottom: "16px",
                    }}>
                        <h3 style={{ marginTop: 0, fontSize: "0.9rem", color: "var(--accent)", textTransform: "uppercase" }}>Profile</h3>
                        <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
                            {profiles.map(p => (
                                <button
                                    key={p.id}
                                    onClick={() => handleApplyProfile(p.id)}
                                    style={{
                                        padding: "6px 14px",
                                        borderRadius: "4px",
                                        border: `1px solid ${activeProfileId === p.id ? "var(--accent)" : "rgba(255,255,255,0.15)"}`,
                                        backgroundColor: activeProfileId === p.id ? "var(--accent-dim)" : "rgba(0,0,0,0.2)",
                                        color: activeProfileId === p.id ? "var(--accent)" : "var(--text-secondary)",
                                        cursor: p.id === "custom" ? "default" : "pointer",
                                        fontSize: "0.8rem",
                                        fontWeight: activeProfileId === p.id ? "bold" : "normal",
                                        opacity: p.id === "custom" && activeProfileId !== "custom" ? 0.5 : 1,
                                    }}
                                    disabled={p.id === "custom"}
                                    title={p.id === "custom" ? "Custom: modify zones directly" : `Apply ${p.label} profile`}
                                >
                                    {p.label}
                                    {activeProfileId === p.id && " ✓"}
                                </button>
                            ))}
                        </div>
                        <div style={{ marginTop: "8px", fontSize: "0.7rem", color: "var(--text-secondary)", fontStyle: "italic" }}>
                            Profiles configure zone layout. Your theme, colours, and cylinder settings are preserved.
                        </div>
                    </div>
                )}

                <div style={{
                    backgroundColor: "rgba(255,255,255,0.03)",
                    borderRadius: "8px",
                    padding: "16px"
                }}>
                    <h3 style={{ marginTop: 0, fontSize: "0.9rem", color: "var(--accent)", textTransform: "uppercase" }}>Global Settings</h3>
                    
                    <div style={{ marginBottom: "12px" }}>
                        <label style={{ display: "block", fontSize: "0.75rem", color: "var(--text-secondary)", marginBottom: "4px" }}>
                            Theme Preset
                        </label>
                        <select 
                            value={settings.theme_preset} 
                            onChange={e => updateGlobal({ theme_preset: e.target.value })}
                            style={{ width: "100%", padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                        >
                            {PRESETS.map(p => <option key={p.id} value={p.id}>{p.label}</option>)}
                        </select>
                    </div>

                    <div style={{ marginBottom: "12px" }}>
                        <label style={{ display: "flex", justifyContent: "space-between", fontSize: "0.75rem", color: "var(--text-secondary)", marginBottom: "4px" }}>
                            <span>Safe Zone</span>
                            <span>{settings.safe_zone_deg.toFixed(1)}°</span>
                        </label>
                        <input 
                            type="range" min="0" max="20" step="0.5"
                            value={settings.safe_zone_deg} 
                            onChange={e => updateGlobal({ safe_zone_deg: parseFloat(e.target.value) })}
                            style={{ width: "100%" }}
                        />
                    </div>

                    <div style={{ marginBottom: "12px" }}>
                        <label style={{ display: "flex", justifyContent: "space-between", fontSize: "0.75rem", color: "var(--text-secondary)", marginBottom: "4px" }}>
                            <span>Cylinder Radius</span>
                            <span>{settings.cylinder_radius_m.toFixed(1)}m</span>
                        </label>
                        <input 
                            type="range" min="0.5" max="3.5" step="0.1"
                            value={settings.cylinder_radius_m} 
                            onChange={e => updateGlobal({ cylinder_radius_m: parseFloat(e.target.value) })}
                            style={{ width: "100%" }}
                        />
                    </div>

                    <div style={{ marginBottom: "12px" }}>
                        <label style={{ display: "flex", justifyContent: "space-between", fontSize: "0.75rem", color: "var(--text-secondary)", marginBottom: "4px" }}>
                            <span>Vertical Offset</span>
                            <span>{settings.cylinder_vertical_offset_m.toFixed(2)}m</span>
                        </label>
                        <input
                            type="range" min="-1.2" max="1.2" step="0.05"
                            value={settings.cylinder_vertical_offset_m}
                            onChange={e => updateGlobal({ cylinder_vertical_offset_m: parseFloat(e.target.value) })}
                            style={{ width: "100%" }}
                        />
                    </div>
                </div>

                {/* DND Phase Gating */}
                <div style={{
                    backgroundColor: "rgba(255,255,255,0.03)",
                    borderRadius: "8px",
                    padding: "16px",
                    marginTop: "16px",
                }}>
                    <h3 style={{ marginTop: 0, fontSize: "0.9rem", color: "var(--accent)", textTransform: "uppercase" }}>
                        DND Phases
                    </h3>
                    <div style={{ fontSize: "0.75rem", color: "var(--text-secondary)", marginBottom: "10px" }}>
                        Non-warning overlays are suppressed and queued during selected phases.
                    </div>
                    <div style={{ display: "flex", flexDirection: "column", gap: "6px" }}>
                        {FLIGHT_PHASES.map(phase => {
                            const checked = (settings.dnd_phases ?? []).includes(phase);
                            return (
                                <label key={phase} style={{ display: "flex", alignItems: "center", gap: "8px", fontSize: "0.85rem", cursor: "pointer" }}>
                                    <input
                                        type="checkbox"
                                        checked={checked}
                                        onChange={() => {
                                            const current = settings.dnd_phases ?? [];
                                            const updated = checked
                                                ? current.filter(p => p !== phase)
                                                : [...current, phase];
                                            updateGlobal({ dnd_phases: updated });
                                        }}
                                    />
                                    {phase}
                                </label>
                            );
                        })}
                    </div>
                </div>
            </div>

            {/* Right Column: Widgets */}
            <div style={{ flex: 1 }}>
                {renderWidgetControl("Subtitle", "subtitle", settings.subtitle)}
                {renderWidgetControl("Comms Card", "comms_card", settings.comms_card)}
                {renderWidgetControl("Checklist", "checklist", settings.checklist)}
                {/* Style Overrides */}
                <div style={{
                    backgroundColor: "rgba(255,255,255,0.03)",
                    padding: "16px",
                    borderRadius: "8px",
                    marginBottom: "16px",
                    borderLeft: "3px solid var(--accent)"
                }}>
                    <h3 style={{ marginTop: 0, fontSize: "0.9rem", color: "var(--accent)", textTransform: "uppercase" }}>Style Overrides</h3>
                    <div style={{ display: "grid", gridTemplateColumns: "1fr 1fr", gap: "12px" }}>
                        <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                            <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Subtitle Font Size (px)</label>
                            <input
                                type="number" min="10" max="72" step="1"
                                value={settings.style_overrides.subtitle_font_size ?? ""}
                                placeholder="default"
                                onChange={e => {
                                    const v = e.target.value === "" ? null : parseFloat(e.target.value);
                                    updateGlobal({ style_overrides: { ...settings.style_overrides, subtitle_font_size: v } });
                                }}
                                style={{ padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                            />
                        </div>
                        <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                            <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Comms Font Size (px)</label>
                            <input
                                type="number" min="10" max="72" step="1"
                                value={settings.style_overrides.comms_font_size ?? ""}
                                placeholder="default"
                                onChange={e => {
                                    const v = e.target.value === "" ? null : parseFloat(e.target.value);
                                    updateGlobal({ style_overrides: { ...settings.style_overrides, comms_font_size: v } });
                                }}
                                style={{ padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                            />
                        </div>
                        <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                            <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Checklist Font Size (px)</label>
                            <input
                                type="number" min="10" max="72" step="1"
                                value={settings.style_overrides.checklist_font_size ?? ""}
                                placeholder="default"
                                onChange={e => {
                                    const v = e.target.value === "" ? null : parseFloat(e.target.value);
                                    updateGlobal({ style_overrides: { ...settings.style_overrides, checklist_font_size: v } });
                                }}
                                style={{ padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                            />
                        </div>
                        <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                            <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Padding (px)</label>
                            <input
                                type="number" min="0" max="60" step="1"
                                value={settings.style_overrides.padding_px ?? ""}
                                placeholder="default"
                                onChange={e => {
                                    const v = e.target.value === "" ? null : parseFloat(e.target.value);
                                    updateGlobal({ style_overrides: { ...settings.style_overrides, padding_px: v } });
                                }}
                                style={{ padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                            />
                        </div>
                        <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                            <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Background Color (#RRGGBB or #RRGGBBAA)</label>
                            <div style={{ display: "flex", gap: "6px", alignItems: "center" }}>
                                <input
                                    type="color"
                                    value={settings.style_overrides.bg_color?.slice(0, 7) ?? "#000000"}
                                    onChange={e => updateGlobal({ style_overrides: { ...settings.style_overrides, bg_color: e.target.value } })}
                                    style={{ width: "36px", height: "32px", border: "none", cursor: "pointer", backgroundColor: "transparent" }}
                                />
                                <input
                                    type="text"
                                    value={settings.style_overrides.bg_color ?? ""}
                                    placeholder="default"
                                    onChange={e => {
                                        const v = e.target.value === "" ? null : e.target.value;
                                        updateGlobal({ style_overrides: { ...settings.style_overrides, bg_color: v } });
                                    }}
                                    style={{ flex: 1, padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                                />
                            </div>
                        </div>
                        <div style={{ display: "flex", flexDirection: "column", gap: "4px" }}>
                            <label style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}>Text Color (#RRGGBB)</label>
                            <div style={{ display: "flex", gap: "6px", alignItems: "center" }}>
                                <input
                                    type="color"
                                    value={settings.style_overrides.text_color ?? "#ffffff"}
                                    onChange={e => updateGlobal({ style_overrides: { ...settings.style_overrides, text_color: e.target.value } })}
                                    style={{ width: "36px", height: "32px", border: "none", cursor: "pointer", backgroundColor: "transparent" }}
                                />
                                <input
                                    type="text"
                                    value={settings.style_overrides.text_color ?? ""}
                                    placeholder="default"
                                    onChange={e => {
                                        const v = e.target.value === "" ? null : e.target.value;
                                        updateGlobal({ style_overrides: { ...settings.style_overrides, text_color: v } });
                                    }}
                                    style={{ flex: 1, padding: "6px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.2)", color: "var(--text-primary)", border: "1px solid rgba(255,255,255,0.1)" }}
                                />
                            </div>
                        </div>
                        <div style={{ display: "flex", flexDirection: "column", gap: "4px", gridColumn: "1 / -1" }}>
                            <label style={{ display: "flex", justifyContent: "space-between", fontSize: "0.75rem", color: "var(--text-secondary)" }}>
                                <span>Opacity</span>
                                <span>{settings.style_overrides.opacity !== null ? (settings.style_overrides.opacity ?? 1).toFixed(2) : "default"}</span>
                            </label>
                            <input
                                type="range" min="0" max="1" step="0.01"
                                value={settings.style_overrides.opacity ?? 1}
                                onChange={e => updateGlobal({ style_overrides: { ...settings.style_overrides, opacity: parseFloat(e.target.value) } })}
                                style={{ width: "100%" }}
                            />
                            <button
                                onClick={() => updateGlobal({ style_overrides: { ...settings.style_overrides, opacity: null } })}
                                style={{ fontSize: "0.7rem", padding: "2px 8px", borderRadius: "4px", backgroundColor: "rgba(0,0,0,0.3)", color: "var(--text-secondary)", border: "1px solid rgba(255,255,255,0.1)", cursor: "pointer", alignSelf: "flex-start" }}
                            >
                                Reset to default
                            </button>
                        </div>
                    </div>
                </div>
            </div>
        </div>
    </div>
  );
}
