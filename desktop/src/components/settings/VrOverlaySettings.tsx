import { useCallback, useEffect, useRef, useState } from "react";
import * as settingsApi from "../../core/settingsApi";
import type {
  ProfileId,
  ProfileInfo,
  VrSettings,
  ZoneConfig,
} from "../../core/vrApi";
import * as vrApi from "../../core/vrApi";
import { useAutoSave } from "../../hooks/useAutoSave";
import { useDebouncedCallback } from "../../hooks/useDebounce";
import { showToast } from "../../stores/toastStore";

interface FullSettings {
  vr?: VrSettings;
  [key: string]: unknown;
}

const ZONES = [
  "top-left",
  "top-center",
  "top-right",
  "middle-left",
  "center",
  "middle-right",
  "bottom-left",
  "bottom-center",
  "bottom-right",
];

const PRESETS = [
  { id: "dark", label: "Dark Mode" },
  { id: "cockpit", label: "Cockpit Green" },
  { id: "high-contrast", label: "High Contrast" },
];

const FLIGHT_PHASES = [
  "Startup",
  "Taxi",
  "Takeoff",
  "Enroute",
  "Bfm",
  "Refuel",
  "Approach",
  "Landing",
  "Shutdown",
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

  // Keep isLivePreviewRef in sync with state
  useEffect(() => {
    isLivePreviewRef.current = isLivePreview;
  }, [isLivePreview]);

  // Cleanup: revert to saved settings on unmount if live preview is active
  useEffect(() => {
    return () => {
      if (isLivePreviewRef.current && savedSettingsRef.current) {
        vrApi
          .updateVrPreview(savedSettingsRef.current)
          .catch((e) =>
            console.error("[LivePreview] revert on unmount failed:", e),
          );
      }
    };
  }, []);

  const loadSettings = useCallback(async () => {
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
          subtitle_font_size: null,
          comms_font_size: null,
          checklist_font_size: null,
          padding_px: null,
          bg_color: null,
          text_color: null,
          border_color: null,
          opacity: null,
        },
        subtitle: {
          enabled: true,
          anchor: "bottom-center",
          max_stack: 1,
          dismiss_ms: 5000,
          width_m: 1.05,
          depth_m: 0.2,
          slice_count: 8,
        },
        comms_card: {
          enabled: true,
          anchor: "bottom-left",
          max_stack: 2,
          dismiss_ms: 8000,
          width_m: 0.95,
          depth_m: 0.34,
          slice_count: 8,
        },
        checklist: {
          enabled: true,
          anchor: "middle-right",
          max_stack: 1,
          dismiss_ms: 0,
          width_m: 0.95,
          depth_m: 0.36,
          slice_count: 8,
        },
        dnd_phases: ["Approach", "Landing"],
        earcons: { enabled: true, volume: 1.0 },
        accessibility: { shape_coding: false, font_size_preset: "readable" },
      };

      setSettings(vrSettings);
      savedSettingsRef.current = vrSettings;

      // Detect active profile
      vrApi
        .getActiveVrProfile(vrSettings)
        .then((ap) => setActiveProfileId(ap.id))
        .catch(() => setActiveProfileId("custom"));

      setLoading(false);
      setIsLoaded(true);
    } catch (e) {
      console.error("Failed to load settings", e);
      showToast("error", "Failed to load VR overlay settings");
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    loadSettings();
  }, [loadSettings]);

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
    { enabled: isLoaded && settings !== null, debounceMs: 500 },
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
    (currentSettings: unknown) => {
      vrApi.updateVrPreview(currentSettings as VrSettings).catch((e) => {
        console.error("[LivePreview] update_vr_preview failed:", e);
        showToast("error", "Failed to update live preview");
      });
    },
    300,
  );

  useEffect(() => {
    if (isLivePreview && settings) {
      debouncedPreviewUpdate(settings);
    }
  }, [settings, isLivePreview, debouncedPreviewUpdate]);

  const updateWidget = (
    widget: "subtitle" | "comms_card" | "checklist",
    updates: Partial<ZoneConfig>,
  ) => {
    if (!settings) return;
    setSettings({
      ...settings,
      [widget]: { ...settings[widget], ...updates },
    });
  };

  const updateGlobal = (updates: Partial<VrSettings>) => {
    if (!settings) return;
    setSettings({ ...settings, ...updates });
  };

  if (loading || !settings) {
    return (
      <div
        style={{
          padding: "40px",
          textAlign: "center",
          color: "var(--text-secondary)",
        }}
      >
        Loading configuration...
      </div>
    );
  }

  // --- Render Helpers ---

  // FOV math replicating vr-compositor/src/zone_layout.rs
  const computeFovLayout = () => {
    const DEFAULT_FOV_DEG = 90.0;
    const MAX_SAFE_ZONE_DEG = 20.0;
    const clampedSz = Math.max(
      0,
      Math.min(MAX_SAFE_ZONE_DEG, settings.safe_zone_deg),
    );
    const usableHalfDeg = (DEFAULT_FOV_DEG - 2 * clampedSz) / 2;
    const radiusFactor = settings.cylinder_radius_m / 1.5;
    const heightHalfDeg =
      0.3 * radiusFactor * (180 / Math.PI) * (1 / settings.cylinder_radius_m);
    // For display: project degrees to 16:9 canvas (480x270)
    // Horizontal: ±45deg maps to half-width (240px)
    const hScale = 240 / 45; // px per degree
    // Vertical: ±25deg maps to half-height (135px)
    const vScale = 135 / 25; // px per degree
    return { usableHalfDeg, heightHalfDeg, hScale, vScale, clampedSz };
  };

  const renderGrid = () => {
    const VW = 480;
    const VH = 270;
    const cx = VW / 2;

    const { usableHalfDeg, heightHalfDeg, hScale, vScale, clampedSz } =
      computeFovLayout();

    // Row heights in pixels (proportional to FOV regions):
    // Top row: 28% of height (peripheral), Middle row: 44% (primary gaze), Bottom row: 28%
    const topH = Math.round(VH * 0.28);
    const midH = Math.round(VH * 0.44);
    const botH = VH - topH - midH;

    // Column widths: left/right = usable zone, center = safe zone fill
    const edgeW = Math.round(usableHalfDeg * hScale);
    const centerW = VW - 2 * edgeW;

    // Safe zone boundary in degrees (±clampedSz from edge = at usableHalfDeg from center)
    const safeZonePxH = Math.round(clampedSz * hScale);

    // Zone click handler: update widget anchor by clicking the zone cell
    const handleZoneClick = (zoneId: string) => {
      // Cycle through widgets: assign first unassigned widget to this zone
      const widgetKeys: ("subtitle" | "comms_card" | "checklist")[] = [
        "subtitle",
        "comms_card",
        "checklist",
      ];
      for (const key of widgetKeys) {
        if (settings[key].enabled && settings[key].anchor !== zoneId) {
          updateWidget(key, { anchor: zoneId });
          return;
        }
      }
    };

    // Build 3x3 grid cells with pixel positions
    const rows = [
      { zones: ["top-left", "top-center", "top-right"], height: topH, y: 0 },
      {
        zones: ["middle-left", "center", "middle-right"],
        height: midH,
        y: topH,
      },
      {
        zones: ["bottom-left", "bottom-center", "bottom-right"],
        height: botH,
        y: topH + midH,
      },
    ];

    const colWidths = [edgeW, centerW, edgeW];
    const colXs = [0, edgeW, edgeW + centerW];

    return (
      <div
        style={{
          position: "relative",
          width: "100%",
          maxWidth: `${VW}px`,
          margin: "0 auto",
        }}
      >
        {/* 16:9 viewport container */}
        <div
          style={{
            position: "relative",
            width: "100%",
            paddingTop: `${(VH / VW) * 100}%`,
            backgroundColor: "rgba(0,0,0,0.4)",
            border: "1px solid rgba(255,255,255,0.15)",
            borderRadius: "4px",
            overflow: "hidden",
          }}
        >
          <div style={{ position: "absolute", inset: 0 }}>
            {/* Grid cells */}
            {rows.map(({ zones: rowZones, height, y }) =>
              rowZones.map((zoneId, colIdx) => {
                const colW = colWidths[colIdx];
                const colX = colXs[colIdx];
                const usedBy: string[] = [];
                if (
                  settings.subtitle.enabled &&
                  settings.subtitle.anchor === zoneId
                )
                  usedBy.push("Sub");
                if (
                  settings.comms_card.enabled &&
                  settings.comms_card.anchor === zoneId
                )
                  usedBy.push("Comms");
                if (
                  settings.checklist.enabled &&
                  settings.checklist.anchor === zoneId
                )
                  usedBy.push("CL");
                const isOccupied = usedBy.length > 0;
                const hasConflict = usedBy.length > 1;
                const isCenter = zoneId === "center";
                const isWarning = isCenter && isOccupied;

                const bgColor = hasConflict
                  ? "rgba(255,50,50,0.35)"
                  : isWarning
                    ? "rgba(255,165,0,0.25)"
                    : isOccupied
                      ? "rgba(99,179,237,0.2)"
                      : isCenter
                        ? "rgba(255,255,255,0.03)"
                        : "rgba(255,255,255,0.04)";

                const borderColor = hasConflict
                  ? "rgba(255,80,80,0.6)"
                  : isWarning
                    ? "rgba(255,165,0,0.5)"
                    : isOccupied
                      ? "var(--accent)"
                      : "rgba(255,255,255,0.08)";

                return (
                  <button
                    type="button"
                    key={zoneId}
                    onClick={() => handleZoneClick(zoneId)}
                    title={zoneId}
                    style={{
                      appearance: "none",
                      position: "absolute",
                      left: `${(colX / VW) * 100}%`,
                      top: `${(y / VH) * 100}%`,
                      width: `${(colW / VW) * 100}%`,
                      height: `${(height / VH) * 100}%`,
                      backgroundColor: bgColor,
                      border: `1px solid ${borderColor}`,
                      boxSizing: "border-box",
                      display: "flex",
                      flexDirection: "column",
                      alignItems: "center",
                      justifyContent: "center",
                      fontSize: "0.6rem",
                      color: isOccupied
                        ? "var(--text-primary)"
                        : "var(--text-secondary)",
                      textAlign: "center",
                      cursor: "pointer",
                      gap: "1px",
                      padding: "2px",
                      overflow: "hidden",
                    }}
                  >
                    {usedBy.map((u) => (
                      <div
                        key={u}
                        style={{ lineHeight: 1.2, whiteSpace: "nowrap" }}
                      >
                        {u}
                      </div>
                    ))}
                    {isWarning && (
                      <div style={{ color: "orange", fontSize: "0.55rem" }}>
                        Blocked
                      </div>
                    )}
                  </button>
                );
              }),
            )}

            {/* Horizon line */}
            <div
              style={{
                position: "absolute",
                left: 0,
                right: 0,
                top: `${((topH + midH / 2) / VH) * 100}%`,
                height: "1px",
                backgroundColor: "rgba(255,255,255,0.12)",
                pointerEvents: "none",
              }}
            />

            {/* Vertical center line */}
            <div
              style={{
                position: "absolute",
                top: 0,
                bottom: 0,
                left: "50%",
                width: "1px",
                backgroundColor: "rgba(255,255,255,0.08)",
                pointerEvents: "none",
              }}
            />

            {/* Gaze anchor crosshair at center */}
            <div
              style={{
                position: "absolute",
                left: `calc(50% - 6px)`,
                top: `${((topH + midH / 2) / VH) * 100}%`,
                transform: "translateY(-50%)",
                width: "12px",
                height: "12px",
                pointerEvents: "none",
              }}
            >
              {/* Horizontal bar */}
              <div
                style={{
                  position: "absolute",
                  top: "50%",
                  left: 0,
                  right: 0,
                  height: "1px",
                  backgroundColor: "rgba(255,255,255,0.5)",
                  transform: "translateY(-50%)",
                }}
              />
              {/* Vertical bar */}
              <div
                style={{
                  position: "absolute",
                  left: "50%",
                  top: 0,
                  bottom: 0,
                  width: "1px",
                  backgroundColor: "rgba(255,255,255,0.5)",
                  transform: "translateX(-50%)",
                }}
              />
              {/* Center dot */}
              <div
                style={{
                  position: "absolute",
                  top: "50%",
                  left: "50%",
                  width: "3px",
                  height: "3px",
                  borderRadius: "50%",
                  backgroundColor: "rgba(255,255,255,0.8)",
                  transform: "translate(-50%,-50%)",
                }}
              />
            </div>

            {/* Safe zone exclusion overlay (left) */}
            {safeZonePxH > 0 && (
              <div
                style={{
                  position: "absolute",
                  left: 0,
                  top: 0,
                  bottom: 0,
                  width: `${(safeZonePxH / VW) * 100}%`,
                  backgroundColor: "rgba(255,200,0,0.06)",
                  borderRight: "1px dashed rgba(255,200,0,0.3)",
                  pointerEvents: "none",
                }}
              />
            )}
            {/* Safe zone exclusion overlay (right) */}
            {safeZonePxH > 0 && (
              <div
                style={{
                  position: "absolute",
                  right: 0,
                  top: 0,
                  bottom: 0,
                  width: `${(safeZonePxH / VW) * 100}%`,
                  backgroundColor: "rgba(255,200,0,0.06)",
                  borderLeft: "1px dashed rgba(255,200,0,0.3)",
                  pointerEvents: "none",
                }}
              />
            )}

            {/* Degree annotations — horizontal */}
            {([-45, -usableHalfDeg, 0, usableHalfDeg, 45] as number[])
              .filter((v, i, a) => a.indexOf(v) === i) // deduplicate
              .map((deg) => {
                const x = cx + deg * hScale;
                if (x < 0 || x > VW) return null;
                return (
                  <div
                    key={`h${deg}`}
                    style={{
                      position: "absolute",
                      left: `${(x / VW) * 100}%`,
                      bottom: "2px",
                      transform: "translateX(-50%)",
                      fontSize: "0.5rem",
                      color: "rgba(255,255,255,0.35)",
                      pointerEvents: "none",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {deg > 0 ? `+${deg.toFixed(0)}°` : `${deg.toFixed(0)}°`}
                  </div>
                );
              })}

            {/* Degree annotations — vertical */}
            {(
              [
                -25,
                -Math.round(heightHalfDeg),
                0,
                Math.round(heightHalfDeg),
                25,
              ] as number[]
            )
              .filter((v, i, a) => a.indexOf(v) === i)
              .map((deg) => {
                // Map vertical deg: horizon is at topH + midH/2 in pixels
                // +deg = upward = lower y value
                const y = topH + midH / 2 - deg * vScale;
                if (y < 0 || y > VH) return null;
                return (
                  <div
                    key={`v${deg}`}
                    style={{
                      position: "absolute",
                      top: `${(y / VH) * 100}%`,
                      left: "2px",
                      transform: "translateY(-50%)",
                      fontSize: "0.5rem",
                      color: "rgba(255,255,255,0.35)",
                      pointerEvents: "none",
                      whiteSpace: "nowrap",
                    }}
                  >
                    {deg > 0 ? `+${deg.toFixed(0)}°` : `${deg.toFixed(0)}°`}
                  </div>
                );
              })}

            {/* Safe zone label */}
            {clampedSz > 0 && (
              <div
                style={{
                  position: "absolute",
                  top: "4px",
                  left: "50%",
                  transform: "translateX(-50%)",
                  fontSize: "0.5rem",
                  color: "rgba(255,200,0,0.6)",
                  pointerEvents: "none",
                  whiteSpace: "nowrap",
                }}
              >
                Safe: {clampedSz.toFixed(1)}°
              </div>
            )}
          </div>
        </div>
      </div>
    );
  };

  const renderWidgetControl = (
    title: string,
    widgetKey: "subtitle" | "comms_card" | "checklist",
    config: ZoneConfig,
  ) => {
    return (
      <div
        style={{
          backgroundColor: "rgba(255,255,255,0.03)",
          padding: "16px",
          borderRadius: "8px",
          marginBottom: "16px",
          borderLeft: config.enabled
            ? "3px solid var(--accent)"
            : "3px solid transparent",
        }}
      >
        <div
          style={{
            display: "flex",
            justifyContent: "space-between",
            alignItems: "center",
            marginBottom: "12px",
          }}
        >
          <div style={{ fontWeight: "bold", color: "var(--text-primary)" }}>
            {title}
          </div>
          <label
            style={{
              display: "flex",
              alignItems: "center",
              gap: "8px",
              fontSize: "0.85rem",
              cursor: "pointer",
            }}
          >
            <input
              type="checkbox"
              checked={config.enabled}
              onChange={(e) =>
                updateWidget(widgetKey, { enabled: e.target.checked })
              }
            />
            Enabled
          </label>
        </div>

        {config.enabled && (
          <div
            style={{
              display: "grid",
              gridTemplateColumns: "1fr 1fr",
              gap: "16px",
            }}
          >
            <div
              style={{ display: "flex", flexDirection: "column", gap: "4px" }}
            >
              <label
                htmlFor={`${widgetKey}-anchor`}
                style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}
              >
                Zone
              </label>
              <select
                id={`${widgetKey}-anchor`}
                value={config.anchor}
                onChange={(e) =>
                  updateWidget(widgetKey, { anchor: e.target.value })
                }
                style={{
                  padding: "6px",
                  borderRadius: "4px",
                  backgroundColor: "rgba(0,0,0,0.2)",
                  color: "var(--text-primary)",
                  border: "1px solid rgba(255,255,255,0.1)",
                }}
              >
                {ZONES.map((z) => (
                  <option key={z} value={z}>
                    {z}
                  </option>
                ))}
              </select>
            </div>

            <div
              style={{ display: "flex", flexDirection: "column", gap: "4px" }}
            >
              <label
                htmlFor={`${widgetKey}-max-stack`}
                style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}
              >
                Max Stack (1-8)
              </label>
              <input
                id={`${widgetKey}-max-stack`}
                type="number"
                min="1"
                max="8"
                value={config.max_stack}
                onChange={(e) =>
                  updateWidget(widgetKey, {
                    max_stack: parseInt(e.target.value, 10) || 1,
                  })
                }
                style={{
                  padding: "6px",
                  borderRadius: "4px",
                  backgroundColor: "rgba(0,0,0,0.2)",
                  color: "var(--text-primary)",
                  border: "1px solid rgba(255,255,255,0.1)",
                }}
              />
            </div>

            <div
              style={{ display: "flex", flexDirection: "column", gap: "4px" }}
            >
              <label
                htmlFor={`${widgetKey}-dismiss-ms`}
                style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}
              >
                Dismiss (ms, 0=sticky)
              </label>
              <input
                id={`${widgetKey}-dismiss-ms`}
                type="number"
                min="0"
                step="500"
                value={config.dismiss_ms}
                onChange={(e) =>
                  updateWidget(widgetKey, {
                    dismiss_ms: parseInt(e.target.value, 10) || 0,
                  })
                }
                style={{
                  padding: "6px",
                  borderRadius: "4px",
                  backgroundColor: "rgba(0,0,0,0.2)",
                  color: "var(--text-primary)",
                  border: "1px solid rgba(255,255,255,0.1)",
                }}
              />
            </div>

            <div
              style={{ display: "flex", flexDirection: "column", gap: "4px" }}
            >
              <div
                style={{ fontSize: "0.75rem", color: "var(--text-secondary)" }}
              >
                Size (Width / Depth)
              </div>
              <div style={{ display: "flex", gap: "8px" }}>
                <div style={{ flex: 1 }}>
                  <input
                    type="range"
                    min="0.5"
                    max="2.0"
                    step="0.05"
                    value={config.width_m}
                    onChange={(e) =>
                      updateWidget(widgetKey, {
                        width_m: parseFloat(e.target.value),
                      })
                    }
                    style={{ width: "100%" }}
                    title={`Width: ${config.width_m}m`}
                  />
                </div>
                <div style={{ flex: 1 }}>
                  <input
                    type="range"
                    min="0.1"
                    max="1.0"
                    step="0.05"
                    value={config.depth_m}
                    onChange={(e) =>
                      updateWidget(widgetKey, {
                        depth_m: parseFloat(e.target.value),
                      })
                    }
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
      <div
        style={{
          display: "flex",
          justifyContent: "space-between",
          alignItems: "center",
          marginBottom: "20px",
        }}
      >
        <h2 style={{ margin: 0 }}>VR Overlay Config</h2>
        <div style={{ display: "flex", gap: "12px", alignItems: "center" }}>
          <button
            type="button"
            onClick={handleToggleLivePreview}
            style={{
              backgroundColor: isLivePreview ? "#22c55e" : "#6b7280",
              color: "white",
              padding: "8px 16px",
              borderRadius: "6px",
              border: "none",
              cursor: "pointer",
              fontWeight: "bold",
            }}
          >
            Live Preview: {isLivePreview ? "ON" : "OFF"}
          </button>
          <button
            type="button"
            onClick={launchPreview}
            style={{
              padding: "8px 16px",
              borderRadius: "4px",
              backgroundColor: "var(--bg-secondary)",
              color: "var(--text-primary)",
              border: "1px solid var(--accent)",
              cursor: "pointer",
            }}
          >
            Launch Preview
          </button>
          <span
            style={{
              fontSize: "12px",
              whiteSpace: "nowrap",
              color: saving ? "var(--text-secondary)" : "#22c55e",
              minWidth: "60px",
            }}
          >
            {saving ? "Saving..." : "✓ Saved"}
          </span>
        </div>
      </div>

      <div style={{ display: "flex", gap: "24px", alignItems: "flex-start" }}>
        {/* Left Column: Visuals & Global */}
        <div style={{ flex: "0 0 320px" }}>
          <div
            style={{
              backgroundColor: "rgba(0,0,0,0.2)",
              borderRadius: "8px",
              padding: "20px",
              marginBottom: "20px",
              border: "1px solid rgba(255,255,255,0.05)",
            }}
          >
            <div
              style={{
                marginBottom: "16px",
                textAlign: "center",
                color: "var(--text-secondary)",
                fontSize: "0.8rem",
              }}
            >
              ZONE VISUALIZER (Pilot View)
            </div>
            {renderGrid()}
            <div
              style={{
                marginTop: "12px",
                fontSize: "0.75rem",
                color: "var(--text-secondary)",
                textAlign: "center",
                fontStyle: "italic",
              }}
            >
              "Center" blocks HUD/sight. Use with caution.
            </div>
          </div>

          {/* Profile Selector */}
          {profiles.length > 0 && (
            <div
              style={{
                backgroundColor: "rgba(255,255,255,0.03)",
                borderRadius: "8px",
                padding: "16px",
                marginBottom: "16px",
              }}
            >
              <h3
                style={{
                  marginTop: 0,
                  fontSize: "0.9rem",
                  color: "var(--accent)",
                  textTransform: "uppercase",
                }}
              >
                Profile
              </h3>
              <div style={{ display: "flex", gap: "8px", flexWrap: "wrap" }}>
                {profiles.map((p) => (
                  <button
                    type="button"
                    key={p.id}
                    onClick={() => handleApplyProfile(p.id)}
                    style={{
                      padding: "6px 14px",
                      borderRadius: "4px",
                      border: `1px solid ${activeProfileId === p.id ? "var(--accent)" : "rgba(255,255,255,0.15)"}`,
                      backgroundColor:
                        activeProfileId === p.id
                          ? "var(--accent-dim)"
                          : "rgba(0,0,0,0.2)",
                      color:
                        activeProfileId === p.id
                          ? "var(--accent)"
                          : "var(--text-secondary)",
                      cursor: p.id === "custom" ? "default" : "pointer",
                      fontSize: "0.8rem",
                      fontWeight: activeProfileId === p.id ? "bold" : "normal",
                      opacity:
                        p.id === "custom" && activeProfileId !== "custom"
                          ? 0.5
                          : 1,
                    }}
                    disabled={p.id === "custom"}
                    title={
                      p.id === "custom"
                        ? "Custom: modify zones directly"
                        : `Apply ${p.label} profile`
                    }
                  >
                    {p.label}
                    {activeProfileId === p.id && " ✓"}
                  </button>
                ))}
              </div>
              <div
                style={{
                  marginTop: "8px",
                  fontSize: "0.7rem",
                  color: "var(--text-secondary)",
                  fontStyle: "italic",
                }}
              >
                Profiles configure zone layout. Your theme, colours, and
                cylinder settings are preserved.
              </div>
            </div>
          )}

          <div
            style={{
              backgroundColor: "rgba(255,255,255,0.03)",
              borderRadius: "8px",
              padding: "16px",
            }}
          >
            <h3
              style={{
                marginTop: 0,
                fontSize: "0.9rem",
                color: "var(--accent)",
                textTransform: "uppercase",
              }}
            >
              Global Settings
            </h3>

            <div style={{ marginBottom: "12px" }}>
              <label
                htmlFor="vr-theme-preset"
                style={{
                  display: "block",
                  fontSize: "0.75rem",
                  color: "var(--text-secondary)",
                  marginBottom: "4px",
                }}
              >
                Theme Preset
              </label>
              <select
                id="vr-theme-preset"
                value={settings.theme_preset}
                onChange={(e) => updateGlobal({ theme_preset: e.target.value })}
                style={{
                  width: "100%",
                  padding: "6px",
                  borderRadius: "4px",
                  backgroundColor: "rgba(0,0,0,0.2)",
                  color: "var(--text-primary)",
                  border: "1px solid rgba(255,255,255,0.1)",
                }}
              >
                {PRESETS.map((p) => (
                  <option key={p.id} value={p.id}>
                    {p.label}
                  </option>
                ))}
              </select>
            </div>

            <div style={{ marginBottom: "12px" }}>
              <label
                htmlFor="vr-safe-zone"
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: "0.75rem",
                  color: "var(--text-secondary)",
                  marginBottom: "4px",
                }}
              >
                <span>Safe Zone</span>
                <span aria-hidden="true">
                  {settings.safe_zone_deg.toFixed(1)}°
                </span>
              </label>
              <input
                id="vr-safe-zone"
                type="range"
                min="0"
                max="20"
                step="0.5"
                value={settings.safe_zone_deg}
                onChange={(e) =>
                  updateGlobal({ safe_zone_deg: parseFloat(e.target.value) })
                }
                style={{ width: "100%" }}
              />
            </div>

            <div style={{ marginBottom: "12px" }}>
              <label
                htmlFor="vr-cylinder-radius"
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: "0.75rem",
                  color: "var(--text-secondary)",
                  marginBottom: "4px",
                }}
              >
                <span>Cylinder Radius</span>
                <span aria-hidden="true">
                  {settings.cylinder_radius_m.toFixed(1)}m
                </span>
              </label>
              <input
                id="vr-cylinder-radius"
                type="range"
                min="0.5"
                max="3.5"
                step="0.1"
                value={settings.cylinder_radius_m}
                onChange={(e) =>
                  updateGlobal({
                    cylinder_radius_m: parseFloat(e.target.value),
                  })
                }
                style={{ width: "100%" }}
              />
            </div>

            <div style={{ marginBottom: "12px" }}>
              <label
                htmlFor="vr-vertical-offset"
                style={{
                  display: "flex",
                  justifyContent: "space-between",
                  fontSize: "0.75rem",
                  color: "var(--text-secondary)",
                  marginBottom: "4px",
                }}
              >
                <span>Vertical Offset</span>
                <span aria-hidden="true">
                  {settings.cylinder_vertical_offset_m.toFixed(2)}m
                </span>
              </label>
              <input
                id="vr-vertical-offset"
                type="range"
                min="-1.2"
                max="1.2"
                step="0.05"
                value={settings.cylinder_vertical_offset_m}
                onChange={(e) =>
                  updateGlobal({
                    cylinder_vertical_offset_m: parseFloat(e.target.value),
                  })
                }
                style={{ width: "100%" }}
              />
            </div>
          </div>

          {/* DND Phase Gating */}
          <div
            style={{
              backgroundColor: "rgba(255,255,255,0.03)",
              borderRadius: "8px",
              padding: "16px",
              marginTop: "16px",
            }}
          >
            <h3
              style={{
                marginTop: 0,
                fontSize: "0.9rem",
                color: "var(--accent)",
                textTransform: "uppercase",
              }}
            >
              DND Phases
            </h3>
            <div
              style={{
                fontSize: "0.75rem",
                color: "var(--text-secondary)",
                marginBottom: "10px",
              }}
            >
              Non-warning overlays are suppressed and queued during selected
              phases.
            </div>
            <div
              style={{ display: "flex", flexDirection: "column", gap: "6px" }}
            >
              {FLIGHT_PHASES.map((phase) => {
                const checked = (settings.dnd_phases ?? []).includes(phase);
                return (
                  <label
                    key={phase}
                    style={{
                      display: "flex",
                      alignItems: "center",
                      gap: "8px",
                      fontSize: "0.85rem",
                      cursor: "pointer",
                    }}
                  >
                    <input
                      type="checkbox"
                      checked={checked}
                      onChange={() => {
                        const current = settings.dnd_phases ?? [];
                        const updated = checked
                          ? current.filter((p) => p !== phase)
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
          <div
            style={{
              backgroundColor: "rgba(255,255,255,0.03)",
              padding: "16px",
              borderRadius: "8px",
              marginBottom: "16px",
              borderLeft: "3px solid var(--accent)",
            }}
          >
            <h3
              style={{
                marginTop: 0,
                fontSize: "0.9rem",
                color: "var(--accent)",
                textTransform: "uppercase",
              }}
            >
              Style Overrides
            </h3>
            <div
              style={{
                display: "grid",
                gridTemplateColumns: "1fr 1fr",
                gap: "12px",
              }}
            >
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <label
                  htmlFor="vr-subtitle-font-size"
                  style={{
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  Subtitle Font Size (px)
                </label>
                <input
                  id="vr-subtitle-font-size"
                  type="number"
                  min="10"
                  max="72"
                  step="1"
                  value={settings.style_overrides.subtitle_font_size ?? ""}
                  placeholder="default"
                  onChange={(e) => {
                    const v =
                      e.target.value === "" ? null : parseFloat(e.target.value);
                    updateGlobal({
                      style_overrides: {
                        ...settings.style_overrides,
                        subtitle_font_size: v,
                      },
                    });
                  }}
                  style={{
                    padding: "6px",
                    borderRadius: "4px",
                    backgroundColor: "rgba(0,0,0,0.2)",
                    color: "var(--text-primary)",
                    border: "1px solid rgba(255,255,255,0.1)",
                  }}
                />
              </div>
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <label
                  htmlFor="vr-comms-font-size"
                  style={{
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  Comms Font Size (px)
                </label>
                <input
                  id="vr-comms-font-size"
                  type="number"
                  min="10"
                  max="72"
                  step="1"
                  value={settings.style_overrides.comms_font_size ?? ""}
                  placeholder="default"
                  onChange={(e) => {
                    const v =
                      e.target.value === "" ? null : parseFloat(e.target.value);
                    updateGlobal({
                      style_overrides: {
                        ...settings.style_overrides,
                        comms_font_size: v,
                      },
                    });
                  }}
                  style={{
                    padding: "6px",
                    borderRadius: "4px",
                    backgroundColor: "rgba(0,0,0,0.2)",
                    color: "var(--text-primary)",
                    border: "1px solid rgba(255,255,255,0.1)",
                  }}
                />
              </div>
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <label
                  htmlFor="vr-checklist-font-size"
                  style={{
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  Checklist Font Size (px)
                </label>
                <input
                  id="vr-checklist-font-size"
                  type="number"
                  min="10"
                  max="72"
                  step="1"
                  value={settings.style_overrides.checklist_font_size ?? ""}
                  placeholder="default"
                  onChange={(e) => {
                    const v =
                      e.target.value === "" ? null : parseFloat(e.target.value);
                    updateGlobal({
                      style_overrides: {
                        ...settings.style_overrides,
                        checklist_font_size: v,
                      },
                    });
                  }}
                  style={{
                    padding: "6px",
                    borderRadius: "4px",
                    backgroundColor: "rgba(0,0,0,0.2)",
                    color: "var(--text-primary)",
                    border: "1px solid rgba(255,255,255,0.1)",
                  }}
                />
              </div>
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <label
                  htmlFor="vr-padding-px"
                  style={{
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  Padding (px)
                </label>
                <input
                  id="vr-padding-px"
                  type="number"
                  min="0"
                  max="60"
                  step="1"
                  value={settings.style_overrides.padding_px ?? ""}
                  placeholder="default"
                  onChange={(e) => {
                    const v =
                      e.target.value === "" ? null : parseFloat(e.target.value);
                    updateGlobal({
                      style_overrides: {
                        ...settings.style_overrides,
                        padding_px: v,
                      },
                    });
                  }}
                  style={{
                    padding: "6px",
                    borderRadius: "4px",
                    backgroundColor: "rgba(0,0,0,0.2)",
                    color: "var(--text-primary)",
                    border: "1px solid rgba(255,255,255,0.1)",
                  }}
                />
              </div>
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <div
                  style={{
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  Background Color (#RRGGBB or #RRGGBBAA)
                </div>
                <div
                  style={{ display: "flex", gap: "6px", alignItems: "center" }}
                >
                  <input
                    aria-label="Background Color"
                    type="color"
                    value={
                      settings.style_overrides.bg_color?.slice(0, 7) ??
                      "#000000"
                    }
                    onChange={(e) =>
                      updateGlobal({
                        style_overrides: {
                          ...settings.style_overrides,
                          bg_color: e.target.value,
                        },
                      })
                    }
                    style={{
                      width: "36px",
                      height: "32px",
                      border: "none",
                      cursor: "pointer",
                      backgroundColor: "transparent",
                    }}
                  />
                  <input
                    aria-label="Background Color Value"
                    type="text"
                    value={settings.style_overrides.bg_color ?? ""}
                    placeholder="default"
                    onChange={(e) => {
                      const v = e.target.value === "" ? null : e.target.value;
                      updateGlobal({
                        style_overrides: {
                          ...settings.style_overrides,
                          bg_color: v,
                        },
                      });
                    }}
                    style={{
                      flex: 1,
                      padding: "6px",
                      borderRadius: "4px",
                      backgroundColor: "rgba(0,0,0,0.2)",
                      color: "var(--text-primary)",
                      border: "1px solid rgba(255,255,255,0.1)",
                    }}
                  />
                </div>
              </div>
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <div
                  style={{
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  Text Color (#RRGGBB)
                </div>
                <div
                  style={{ display: "flex", gap: "6px", alignItems: "center" }}
                >
                  <input
                    aria-label="Text Color"
                    type="color"
                    value={settings.style_overrides.text_color ?? "#ffffff"}
                    onChange={(e) =>
                      updateGlobal({
                        style_overrides: {
                          ...settings.style_overrides,
                          text_color: e.target.value,
                        },
                      })
                    }
                    style={{
                      width: "36px",
                      height: "32px",
                      border: "none",
                      cursor: "pointer",
                      backgroundColor: "transparent",
                    }}
                  />
                  <input
                    aria-label="Text Color Value"
                    type="text"
                    value={settings.style_overrides.text_color ?? ""}
                    placeholder="default"
                    onChange={(e) => {
                      const v = e.target.value === "" ? null : e.target.value;
                      updateGlobal({
                        style_overrides: {
                          ...settings.style_overrides,
                          text_color: v,
                        },
                      });
                    }}
                    style={{
                      flex: 1,
                      padding: "6px",
                      borderRadius: "4px",
                      backgroundColor: "rgba(0,0,0,0.2)",
                      color: "var(--text-primary)",
                      border: "1px solid rgba(255,255,255,0.1)",
                    }}
                  />
                </div>
              </div>
              <div
                style={{
                  display: "flex",
                  flexDirection: "column",
                  gap: "4px",
                  gridColumn: "1 / -1",
                }}
              >
                <label
                  htmlFor="vr-opacity"
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  <span>Opacity</span>
                  <span aria-hidden="true">
                    {settings.style_overrides.opacity !== null
                      ? (settings.style_overrides.opacity ?? 1).toFixed(2)
                      : "default"}
                  </span>
                </label>
                <input
                  id="vr-opacity"
                  type="range"
                  min="0"
                  max="1"
                  step="0.01"
                  value={settings.style_overrides.opacity ?? 1}
                  onChange={(e) =>
                    updateGlobal({
                      style_overrides: {
                        ...settings.style_overrides,
                        opacity: parseFloat(e.target.value),
                      },
                    })
                  }
                  style={{ width: "100%" }}
                />
                <button
                  type="button"
                  onClick={() =>
                    updateGlobal({
                      style_overrides: {
                        ...settings.style_overrides,
                        opacity: null,
                      },
                    })
                  }
                  style={{
                    fontSize: "0.7rem",
                    padding: "2px 8px",
                    borderRadius: "4px",
                    backgroundColor: "rgba(0,0,0,0.3)",
                    color: "var(--text-secondary)",
                    border: "1px solid rgba(255,255,255,0.1)",
                    cursor: "pointer",
                    alignSelf: "flex-start",
                  }}
                >
                  Reset to default
                </button>
              </div>
            </div>
          </div>
          {/* Audio Earcons */}
          <div
            style={{
              backgroundColor: "rgba(255,255,255,0.03)",
              padding: "16px",
              borderRadius: "8px",
              marginBottom: "16px",
              borderLeft: `3px solid ${(settings.earcons ?? { enabled: true }).enabled ? "var(--accent)" : "transparent"}`,
            }}
          >
            <div
              style={{
                display: "flex",
                justifyContent: "space-between",
                alignItems: "center",
                marginBottom: "12px",
              }}
            >
              <h3
                style={{
                  margin: 0,
                  fontSize: "0.9rem",
                  color: "var(--accent)",
                  textTransform: "uppercase",
                }}
              >
                Audio Earcons
              </h3>
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "8px",
                  fontSize: "0.85rem",
                  cursor: "pointer",
                }}
              >
                <input
                  type="checkbox"
                  checked={(settings.earcons ?? { enabled: true }).enabled}
                  onChange={(e) =>
                    updateGlobal({
                      earcons: {
                        ...(settings.earcons ?? { enabled: true, volume: 1.0 }),
                        enabled: e.target.checked,
                      },
                    })
                  }
                />
                Enabled
              </label>
            </div>
            {(settings.earcons ?? { enabled: true }).enabled && (
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <label
                  htmlFor="vr-earcon-volume"
                  style={{
                    display: "flex",
                    justifyContent: "space-between",
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  <span>Earcon Volume</span>
                  <span aria-hidden="true">
                    {(
                      (settings.earcons ?? { volume: 1.0 }).volume ?? 1.0
                    ).toFixed(2)}
                  </span>
                </label>
                <input
                  id="vr-earcon-volume"
                  type="range"
                  min="0"
                  max="1"
                  step="0.05"
                  value={(settings.earcons ?? { volume: 1.0 }).volume ?? 1.0}
                  onChange={(e) =>
                    updateGlobal({
                      earcons: {
                        ...(settings.earcons ?? { enabled: true, volume: 1.0 }),
                        volume: parseFloat(e.target.value),
                      },
                    })
                  }
                  style={{ width: "100%" }}
                />
              </div>
            )}
          </div>
          {/* Accessibility */}
          <div
            style={{
              backgroundColor: "rgba(255,255,255,0.03)",
              padding: "16px",
              borderRadius: "8px",
              marginBottom: "16px",
              borderLeft: "3px solid var(--accent)",
            }}
          >
            <h3
              style={{
                marginTop: 0,
                fontSize: "0.9rem",
                color: "var(--accent)",
                textTransform: "uppercase",
              }}
            >
              Accessibility
            </h3>
            <div
              style={{ display: "flex", flexDirection: "column", gap: "12px" }}
            >
              <label
                style={{
                  display: "flex",
                  alignItems: "center",
                  gap: "8px",
                  fontSize: "0.85rem",
                  cursor: "pointer",
                }}
              >
                <input
                  type="checkbox"
                  checked={
                    (settings.accessibility ?? { shape_coding: false })
                      .shape_coding
                  }
                  onChange={(e) =>
                    updateGlobal({
                      accessibility: {
                        ...(settings.accessibility ?? {
                          shape_coding: false,
                          font_size_preset: "readable",
                        }),
                        shape_coding: e.target.checked,
                      },
                    })
                  }
                />
                Shape coding (colour-independent severity indicators)
              </label>
              <div
                style={{ display: "flex", flexDirection: "column", gap: "4px" }}
              >
                <label
                  htmlFor="vr-accessibility-font-size-preset"
                  style={{
                    fontSize: "0.75rem",
                    color: "var(--text-secondary)",
                  }}
                >
                  Font Size Preset
                </label>
                <select
                  id="vr-accessibility-font-size-preset"
                  value={
                    (settings.accessibility ?? { font_size_preset: "readable" })
                      .font_size_preset
                  }
                  onChange={(e) =>
                    updateGlobal({
                      accessibility: {
                        ...(settings.accessibility ?? {
                          shape_coding: false,
                          font_size_preset: "readable",
                        }),
                        font_size_preset: e.target.value,
                      },
                    })
                  }
                  style={{
                    padding: "6px",
                    borderRadius: "4px",
                    backgroundColor: "rgba(0,0,0,0.2)",
                    color: "var(--text-primary)",
                    border: "1px solid rgba(255,255,255,0.1)",
                  }}
                >
                  <option value="glance">
                    Readable at a glance (~24 arcmin)
                  </option>
                  <option value="readable">Standard (~18 arcmin)</option>
                  <option value="fine">Fine print (~12 arcmin)</option>
                  <option value="custom">Custom (use Style Overrides)</option>
                </select>
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
