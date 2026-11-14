/// Configuration registry mapping dot-notation keys to storage locations.
///
/// This module provides a centralized inventory of all configuration keys used by the system,
/// including environment variables and settings file entries. It enables:
/// - Key lookup by dot-notation (e.g., "xai.api-key")
/// - Type and range validation for values
/// - Secret masking for sensitive data
/// - Complete key enumeration for CLI and UI tools
use std::net::Ipv4Addr;
use std::path::Path;
use std::str::FromStr;

use crate::error::CoreError;

/// Enum representing the storage location of a configuration key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigFile {
    /// Environment variable (e.g., XAI_API_KEY)
    Env,
    /// Settings JSON file (e.g., settings.json)
    Settings,
}

/// Semantic subtype for [`FieldSpec::ValidatedString`].
///
/// Each variant maps to a concrete parser used at CLI/UI validation time.
/// Add new variants when the config registry needs to enforce a format that
/// `FieldSpec::String` would accept unchecked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringKind {
    /// IPv4 literal validated via `std::net::Ipv4Addr::from_str`.
    /// IPv6 and hostnames (including `localhost`) are rejected.
    Ipv4Addr,
    /// WebSocket URL validated via `url::Url::parse` + scheme ∈ {ws, wss}.
    WsUrl,
}

/// Precise type-and-range specification for a configuration value.
///
/// Ranges on Float and Int variants are *soft UX limits* — they are
/// validated for user-provided values at the CLI/UI boundary as well as
/// during load/save clamping. They originate from the VrSettings /
/// AudioSettings doc-comment contracts and are NOT hard safety constraints.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldSpec {
    /// Free-form UTF-8 string.
    String,
    /// Floating-point value with inclusive \[min, max\] bounds.
    /// Uses f64 so kiki-core doesn't couple to any downstream f32 representation.
    Float { min: f64, max: f64 },
    /// Boolean value (true/false).
    Bool,
    /// Unsigned integer with inclusive \[min, max\] bounds.
    /// Covers u8/u16/u32/u64 downstream storage.
    Int { min: u64, max: u64 },
    /// Enumerated string — value must be one of the listed variants.
    Enum { variants: &'static [&'static str] },
    /// Stringly-encoded value with semantic validation at entry time.
    ValidatedString { kind: StringKind },
}

impl FieldSpec {
    /// Returns a human-readable type label for UI display.
    pub fn type_label(&self) -> &'static str {
        match self {
            FieldSpec::String => "string",
            FieldSpec::Float { .. } => "float",
            FieldSpec::Bool => "bool",
            FieldSpec::Int { .. } => "int",
            FieldSpec::Enum { .. } => "enum",
            FieldSpec::ValidatedString { kind } => match kind {
                StringKind::Ipv4Addr => "ipv4",
                StringKind::WsUrl => "ws-url",
            },
        }
    }
}

/// A configuration key with metadata for validation and storage.
#[derive(Debug, Clone)]
pub struct ConfigKey {
    /// Dot-notation key (e.g., "xai.api-key")
    pub key: &'static str,
    /// Storage location (Env or Settings)
    pub file: ConfigFile,
    /// Type and range specification
    pub spec: FieldSpec,
    /// Whether this key contains sensitive data (API keys, secrets)
    pub secret: bool,
    /// Human-readable description
    pub description: &'static str,
    /// Default value for this key (if applicable)
    pub default_value: Option<&'static str>,
    /// Environment variable name (only for ConfigFile::Env keys).
    pub env_var: Option<&'static str>,
}

/// Valid anchor zone positions for VR widget placement (3×3 grid).
const VALID_ANCHORS: &[&str] = &[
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

/// Complete inventory of all configuration keys (42 total).
/// - 10 environment variable keys (1 secret, 8 advanced, 1 speech path)
/// - 32 settings file keys (includes xAI model/voice preferences)
pub const CONFIG_KEYS: &[ConfigKey] = &[
    // ===== ENVIRONMENT SECRETS (1) =====
    ConfigKey {
        key: "xai.api-key",
        file: ConfigFile::Env,
        spec: FieldSpec::String,
        secret: true,
        description: "xAI Grok API key (XAI_API_KEY)",
        default_value: None,
        env_var: Some("XAI_API_KEY"),
    },
    // ===== SETTINGS xAI PREFERENCES (3) =====
    ConfigKey {
        key: "xai.model",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "xAI model name (default grok-voice-3.0)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "xai.voice",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "xAI voice ID (e.g., 'Sal', 'Ara')",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "xai.reasoning-effort",
        file: ConfigFile::Settings,
        spec: FieldSpec::Enum {
            variants: &["high", "none"],
        },
        secret: false,
        description: "xAI reasoning effort (high or none; restart Rio to apply)",
        default_value: Some("high"),
        env_var: None,
    },
    // ===== ENVIRONMENT ADVANCED (7) =====
    ConfigKey {
        key: "rio.audio-port",
        file: ConfigFile::Env,
        spec: FieldSpec::Int { min: 1, max: 65535 },
        secret: false,
        description: "Audio WS server port (AUDIO_WS_PORT, default 8080)",
        default_value: Some("8080"),
        env_var: Some("AUDIO_WS_PORT"),
    },
    ConfigKey {
        key: "core.ws-url",
        file: ConfigFile::Env,
        spec: FieldSpec::ValidatedString {
            kind: StringKind::WsUrl,
        },
        secret: false,
        description: "Core WS URL (CORE_WS_URL, default ws://127.0.0.1:7200)",
        default_value: Some("ws://127.0.0.1:7200"),
        env_var: Some("CORE_WS_URL"),
    },
    ConfigKey {
        key: "core.audio-ws-port",
        file: ConfigFile::Env,
        spec: FieldSpec::Int { min: 1, max: 65535 },
        secret: false,
        description: "Core Audio WS port (CORE_AUDIO_WS_PORT, default 7202)",
        default_value: Some("7202"),
        env_var: Some("CORE_AUDIO_WS_PORT"),
    },
    ConfigKey {
        key: "core.bind-addr",
        file: ConfigFile::Env,
        spec: FieldSpec::ValidatedString {
            kind: StringKind::Ipv4Addr,
        },
        secret: false,
        description:
            "IP address the Core HTTP and WS servers bind to (CORE_BIND_ADDR, default 127.0.0.1). \
             Non-loopback values expose the API to the network.",
        default_value: Some("127.0.0.1"),
        env_var: Some("CORE_BIND_ADDR"),
    },
    ConfigKey {
        key: "core.ws-port",
        file: ConfigFile::Env,
        spec: FieldSpec::Int { min: 1, max: 65535 },
        secret: false,
        description: "Core control WS port (CORE_WS_PORT, default 7200)",
        default_value: Some("7200"),
        env_var: Some("CORE_WS_PORT"),
    },
    ConfigKey {
        key: "core.http-port",
        file: ConfigFile::Env,
        spec: FieldSpec::Int { min: 1, max: 65535 },
        secret: false,
        description: "Core HTTP/SSE server port (CORE_HTTP_PORT, default 7201)",
        default_value: Some("7201"),
        env_var: Some("CORE_HTTP_PORT"),
    },
    ConfigKey {
        key: "core.enable-capability-stream",
        file: ConfigFile::Env,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Enable runtime emission of capability snapshots \
             (CORE_ENABLE_CAPABILITY_STREAM, default false)",
        default_value: Some("false"),
        env_var: Some("CORE_ENABLE_CAPABILITY_STREAM"),
    },
    // ===== SETTINGS AUDIO (7) =====
    ConfigKey {
        key: "audio.input-device",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "Audio input device name (AudioSettings.input_device)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.output-device",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "Audio output device name (AudioSettings.output_device)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.input-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Audio input volume (0.0-1.0, AudioSettings.input_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.output-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Audio output volume (0.0-1.0, AudioSettings.output_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.rio-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Rio voice volume (0.0-1.0, AudioSettings.rio_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.sfx-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Sound effects volume (0.0-1.0, AudioSettings.sfx_volume)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "audio.system-volume",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "System sounds volume (0.0-1.0, AudioSettings.system_volume)",
        default_value: None,
        env_var: None,
    },
    // ===== SETTINGS DCS (3) =====
    ConfigKey {
        key: "dcs.install-path",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "DCS World installation path (DcsSettings.install_path)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "dcs.saved-games-path",
        file: ConfigFile::Settings,
        spec: FieldSpec::String,
        secret: false,
        description: "DCS saved games path (DcsSettings.saved_games_path)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "dcs.auto-detect",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Auto-detect DCS paths (DcsSettings.auto_detect)",
        default_value: None,
        env_var: None,
    },
    // ===== SETTINGS SERVICES (2) =====
    ConfigKey {
        key: "services.auto-start",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Auto-start services on app launch (ServiceSettings.auto_start)",
        default_value: None,
        env_var: None,
    },
    ConfigKey {
        key: "services.start-on-boot",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Start services on system boot (ServiceSettings.start_on_boot)",
        default_value: None,
        env_var: None,
    },
    // ===== ENVIRONMENT SPEECH PATH (1) =====
    ConfigKey {
        key: "speech.vosk-model-path",
        file: ConfigFile::Env,
        spec: FieldSpec::String,
        secret: false,
        description: "Path to Vosk speech model directory (VOSK_MODEL_PATH)",
        default_value: Some("third_party/vosk-model-small-en-us-0.15"),
        env_var: Some("VOSK_MODEL_PATH"),
    },
    // ===== SETTINGS SPEECH (2) =====
    ConfigKey {
        key: "speech.recognition-confidence-threshold",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.0, max: 1.0 },
        secret: false,
        description: "Minimum Vosk confidence for local recognition dispatch (0.0-1.0)",
        default_value: Some("0.3"),
        env_var: None,
    },
    ConfigKey {
        key: "speech.session-timeout",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 5, max: 120 },
        secret: false,
        description: "Speech session inactivity timeout in seconds (5-120)",
        default_value: Some("20"),
        env_var: None,
    },
    // ===== SETTINGS VR (16) =====
    // Ranges sourced from kiki-vr/src/vr_settings.rs doc comments.
    // These are soft UX limits, not hard safety constraints.
    ConfigKey {
        key: "vr.safe-zone-deg",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float {
            min: 0.0,
            max: 20.0,
        },
        secret: false,
        description: "VR overlay safe-zone span in degrees (VrSettings.safe_zone_deg)",
        default_value: Some("5.0"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.cylinder-radius",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float { min: 0.5, max: 3.5 },
        secret: false,
        description: "VR cylinder radius in metres (VrSettings.cylinder_radius_m)",
        default_value: Some("1.5"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.cylinder-vertical-offset",
        file: ConfigFile::Settings,
        spec: FieldSpec::Float {
            min: -1.2,
            max: 1.2,
        },
        secret: false,
        description:
            "VR cylinder vertical offset in metres (VrSettings.cylinder_vertical_offset_m)",
        default_value: Some("0.0"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.theme-preset",
        file: ConfigFile::Settings,
        // Both "high-contrast" (canonical) and "high_contrast" (kiki-vr compositor
        // also accepts the underscore form) are valid.
        spec: FieldSpec::Enum {
            variants: &["dark", "cockpit", "high-contrast", "high_contrast"],
        },
        secret: false,
        description: "VR theme preset: dark, cockpit, high-contrast (VrSettings.theme_preset)",
        default_value: Some("dark"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.enabled",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Enable subtitle widget zone (VrSettings.subtitle.enabled)",
        default_value: Some("true"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.anchor",
        file: ConfigFile::Settings,
        spec: FieldSpec::Enum {
            variants: VALID_ANCHORS,
        },
        secret: false,
        description: "Subtitle widget anchor zone (VrSettings.subtitle.anchor)",
        default_value: Some("bottom-center"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.max-stack",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 1, max: 8 },
        secret: false,
        description: "Max stacked subtitle widgets (VrSettings.subtitle.max_stack)",
        default_value: Some("1"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.subtitle.dismiss-ms",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 0, max: 60000 },
        secret: false,
        description: "Subtitle auto-dismiss timer in ms, 0=sticky (VrSettings.subtitle.dismiss_ms)",
        default_value: Some("5000"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.enabled",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Enable comms-card widget zone (VrSettings.comms_card.enabled)",
        default_value: Some("true"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.anchor",
        file: ConfigFile::Settings,
        spec: FieldSpec::Enum {
            variants: VALID_ANCHORS,
        },
        secret: false,
        description: "Comms-card widget anchor zone (VrSettings.comms_card.anchor)",
        default_value: Some("bottom-left"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.max-stack",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 1, max: 8 },
        secret: false,
        description: "Max stacked comms-card widgets (VrSettings.comms_card.max_stack)",
        default_value: Some("2"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.comms.dismiss-ms",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 0, max: 60000 },
        secret: false,
        description:
            "Comms-card auto-dismiss timer in ms, 0=sticky (VrSettings.comms_card.dismiss_ms)",
        default_value: Some("8000"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.enabled",
        file: ConfigFile::Settings,
        spec: FieldSpec::Bool,
        secret: false,
        description: "Enable checklist widget zone (VrSettings.checklist.enabled)",
        default_value: Some("true"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.anchor",
        file: ConfigFile::Settings,
        spec: FieldSpec::Enum {
            variants: VALID_ANCHORS,
        },
        secret: false,
        description: "Checklist widget anchor zone (VrSettings.checklist.anchor)",
        default_value: Some("middle-right"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.max-stack",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 1, max: 8 },
        secret: false,
        description: "Max stacked checklist widgets (VrSettings.checklist.max_stack)",
        default_value: Some("1"),
        env_var: None,
    },
    ConfigKey {
        key: "vr.checklist.dismiss-ms",
        file: ConfigFile::Settings,
        spec: FieldSpec::Int { min: 0, max: 60000 },
        secret: false,
        description:
            "Checklist auto-dismiss timer in ms, 0=sticky (VrSettings.checklist.dismiss_ms)",
        default_value: Some("0"),
        env_var: None,
    },
];

/// Map a dot-notation key to its environment variable name.
///
/// Returns `None` for settings keys (they don't have env var names).
/// Delegates to the `env_var` field on the descriptor — single source of truth.
pub fn dot_key_to_env_var(dot_key: &str) -> Option<&'static str> {
    find_key(dot_key).and_then(|k| k.env_var)
}

/// Find a configuration key by dot-notation.
pub fn find_key(key: &str) -> Option<&'static ConfigKey> {
    CONFIG_KEYS.iter().find(|k| k.key == key)
}

/// Get all configuration keys.
pub fn all_keys() -> &'static [ConfigKey] {
    CONFIG_KEYS
}

/// Validate a configuration value against its FieldSpec.
///
/// Returns `Ok(())` if the value parses and falls within the spec's range.
/// Returns `Err(CoreError)` if the key is unknown or the value fails validation.
pub fn validate_value(key: &str, value: &str) -> Result<(), CoreError> {
    let config_key = find_key(key).ok_or_else(|| CoreError::ConfigUnknownKey(key.to_string()))?;
    validate_against_spec(key, value, &config_key.spec)
}

/// Validate a raw string against a FieldSpec (standalone, key-independent).
pub fn validate_against_spec(key: &str, value: &str, spec: &FieldSpec) -> Result<(), CoreError> {
    match spec {
        FieldSpec::String => Ok(()),
        FieldSpec::Float { min, max } => {
            let parsed = value
                .parse::<f64>()
                .map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid float: {value}"),
                })?;
            if !parsed.is_finite() {
                return Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("expected finite float, got: {value}"),
                });
            }
            if parsed < *min || parsed > *max {
                return Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("{value} out of range [{min}, {max}]"),
                });
            }
            Ok(())
        }
        FieldSpec::Bool => match value.to_lowercase().as_str() {
            "true" | "false" => Ok(()),
            _ => Err(CoreError::ConfigInvalidValue {
                key: key.to_string(),
                message: format!("invalid bool: {value} (expected 'true' or 'false')"),
            }),
        },
        FieldSpec::Int { min, max } => {
            let parsed = value
                .parse::<u64>()
                .map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid unsigned integer: {value}"),
                })?;
            if parsed < *min || parsed > *max {
                return Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("{value} out of range [{min}, {max}]"),
                });
            }
            Ok(())
        }
        FieldSpec::Enum { variants } => {
            if variants.contains(&value) {
                Ok(())
            } else {
                Err(CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!(
                        "invalid value '{value}'; expected one of: {}",
                        variants.join(", ")
                    ),
                })
            }
        }
        FieldSpec::ValidatedString { kind } => match kind {
            StringKind::Ipv4Addr => {
                Ipv4Addr::from_str(value).map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid IPv4 address: {value}"),
                })?;
                Ok(())
            }
            StringKind::WsUrl => {
                let parsed = url::Url::parse(value).map_err(|_| CoreError::ConfigInvalidValue {
                    key: key.to_string(),
                    message: format!("invalid URL: {value}"),
                })?;
                match parsed.scheme() {
                    "ws" | "wss" => Ok(()),
                    s => Err(CoreError::ConfigInvalidValue {
                        key: key.to_string(),
                        message: format!("expected ws:// or wss:// scheme, got {s}://"),
                    }),
                }
            }
        },
    }
}

const DEFAULT_VOSK_MODEL_PATH: &str = "third_party/vosk-model-small-en-us-0.15";

/// Resolve an env-backed config value using the standard precedence.
///
/// Precedence: process environment → `.env` file → descriptor `default_value`.
/// Returns `None` when the key is not registered, the registered descriptor has
/// no `env_var` binding (i.e. it is a settings-file key, not an env-backed key),
/// or all three sources are absent. Blank / whitespace-only values are treated
/// as unset so callers do not need to re-trim.
///
/// Typed callers parse the returned string themselves — this helper deliberately
/// stays generic over type so the registry remains the single source of truth for
/// the env_var name and default value.
pub fn resolve_env_value(env_file: &Path, dot_key: &str) -> Option<String> {
    resolve_layered_env_value(dot_key, |key| {
        let variable = dot_key_to_env_var(key)?;
        crate::dotenv::get_env_value(env_file, variable)
            .ok()
            .flatten()
    })
}

fn resolve_layered_env_value(
    dot_key: &str,
    stored: impl FnOnce(&str) -> Option<String>,
) -> Option<String> {
    let desc = find_key(dot_key)?;
    let env_var = desc.env_var?;
    if let Ok(value) = std::env::var(env_var) {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    stored(dot_key)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| desc.default_value.map(str::to_owned))
}

/// Resolve the Vosk model path, reading process env, then .env file, then default.
///
/// Precedence: process environment → .env file → descriptor default_value.
/// The env var name is derived from the `ConfigKey.env_var` field for
/// `speech.vosk-model-path` so the registry remains the single source of truth.
pub fn resolve_vosk_model_path(env_file: &Path) -> String {
    resolve_env_value(env_file, "speech.vosk-model-path")
        .unwrap_or_else(|| DEFAULT_VOSK_MODEL_PATH.to_string())
}

/// Resolve the Vosk model from the same validated startup document as Core.
pub fn admitted_vosk_model_path(
    values: &std::collections::BTreeMap<String, Option<String>>,
) -> String {
    resolve_layered_env_value("speech.vosk-model-path", |key| {
        values.get(key).cloned().flatten()
    })
    .unwrap_or_else(|| DEFAULT_VOSK_MODEL_PATH.to_owned())
}

/// Resolved network configuration for Core HTTP and WS listeners.
///
/// Snapshotted once at runtime startup from the registry (process env → `.env`
/// file → descriptor default) so every listener, handshake, and admin check in
/// a given process observes the same bind address and ports. This is the
/// single source of truth threaded through `CoreRuntimeConfig`, `run_http_server`
/// (which takes both `bind_host` and `http_port` from this snapshot),
/// `run_ws_server`, `run_audio_ws_server`, and the per-connection handshake —
/// no downstream call re-resolves the snapshot or re-reads the network env vars
/// that back it.
#[derive(Debug, Clone)]
pub struct NetworkConfig {
    /// Bind address for HTTP and WS listeners (`CORE_BIND_ADDR`).
    /// Always an IPv4 literal — `parse_bind_host` rejects IPv6 and hostnames
    /// because the listeners format `{host}:{port}` and the rest of the
    /// stack has not been audited for IPv6.
    pub bind_host: String,
    /// Core control WS listen port (`CORE_WS_PORT`).
    pub ws_port: u16,
    /// Core HTTP/SSE listen port (`CORE_HTTP_PORT`).
    pub http_port: u16,
    /// Core audio WS listen port (`CORE_AUDIO_WS_PORT`).
    pub audio_ws_port: u16,
    /// Whether runtime emission of capability snapshots is enabled
    /// (`CORE_ENABLE_CAPABILITY_STREAM`). The reader accepts the historical
    /// truthy set (`1` / `true` / `yes` / `on`, case-insensitive) for
    /// backward compatibility with existing `.env` files and with the
    /// handshake described in `docs/ipc/core-rio.md`.
    pub capability_stream_enabled: bool,
}

impl Default for NetworkConfig {
    /// Build a default `NetworkConfig` matching the registry descriptors —
    /// useful for tests that want the registered defaults without touching
    /// the process env or a `.env` file. Values here MUST match the
    /// `default_value` fields of `core.bind-addr` / `core.ws-port` /
    /// `core.http-port` / `core.audio-ws-port` /
    /// `core.enable-capability-stream`; the
    /// `test_network_config_default_matches_registry` unit test enforces
    /// that invariant at test time, and a destructure pattern in the
    /// same test fails the build if `NetworkConfig` grows a new field
    /// without a matching registry-defaults assertion.
    fn default() -> Self {
        Self {
            bind_host: "127.0.0.1".to_string(),
            ws_port: 7200,
            http_port: 7201,
            audio_ws_port: 7202,
            capability_stream_enabled: false,
        }
    }
}

impl NetworkConfig {
    /// Return the host string a client should dial to reach a Core that
    /// listens on `bind_host`.
    ///
    /// `bind_host` is a listen address, not a dial target. The wildcard
    /// `0.0.0.0` is valid to bind (accept on every interface) but is never
    /// a valid destination for a TCP connect, so it is rewritten to the
    /// loopback `127.0.0.1`. Loopback aliases (`127.*`) and specific LAN
    /// IPs pass through unchanged — a socket bound to `192.168.1.50` only
    /// accepts connections on that interface, and rewriting to loopback
    /// would defeat the bind.
    ///
    /// The unspecified check routes through `Ipv4Addr::is_unspecified()`
    /// so the rewrite is semantic rather than lexical — any non-canonical
    /// IPv4 form that slips past `parse_bind_host` and parses as `0.0.0.0`
    /// still normalizes. A future widening of `core.bind-addr` to accept
    /// IPv6 or hostnames must revisit this rewrite — otherwise `::` (the
    /// IPv6 wildcard) would fall through unrewritten and callers would
    /// dial an unbound address.
    pub fn dial_host(&self) -> &str {
        match Ipv4Addr::from_str(&self.bind_host) {
            Ok(ip) if ip.is_unspecified() => "127.0.0.1",
            _ => self.bind_host.as_str(),
        }
    }

    /// Resolve all network settings from process env, then `.env` file, then
    /// registry defaults. Never fails — unparseable values fall back to the
    /// registered default (ports clamp via `FieldSpec::Int` at CLI write time,
    /// so a bad value already in `.env` is rare but handled defensively).
    ///
    /// `env_file` is `Option<&Path>`:
    /// - `Some(path)` — read `path` as a `.env` file if it exists (empty on
    ///   a nonexistent path via `read_env_entries`'s fast-path).
    /// - `None` — skip the `.env` layer entirely. Process env + registered
    ///   defaults still apply. Callers that have no usable `.env` path (e.g.
    ///   `AppPaths::resolve` failed) pass `None`.
    ///
    /// Fallbacks are sourced from `Self::default()` so literal defaults live
    /// in one place; the drift test on `Default` also protects these paths.
    ///
    /// # Canonical call site
    ///
    /// Production code should not call this directly. The canonical resolver
    /// is [`crate::bootstrap::resolve_network_config`], which handles both
    /// arms of `AppPaths::resolve()` (file path on Ok, `None` with a single
    /// `log::warn!` on Err) and enforces the single-resolve-per-process
    /// discipline described in docs/adr/network-configuration-resolution.md.
    /// Subsystems below the process edge
    /// receive an already-resolved `NetworkConfig` threaded through
    /// `RuntimeWiring::new` / `runtime::run` and do not call `from_env`
    /// themselves.
    pub fn from_env(env_file: Option<&Path>) -> Self {
        // Internal helpers (`resolve_env_value`, `parse_port`, `parse_bind_host`)
        // still take `&Path` per issue #140's "out of scope" fence. When
        // `env_file` is None, substitute a guaranteed-nonexistent path so
        // `read_env_entries` fast-paths to empty entries — the `.env` layer
        // is skipped while process-env + registered-default resolution still
        // run. The sentinel is contained to this function; the public API
        // expresses intent via `Option`.
        let sentinel_none;
        let env_path: &Path = match env_file {
            Some(p) => p,
            None => {
                sentinel_none = std::path::Path::new("");
                sentinel_none
            }
        };

        Self::from_resolved(|key| resolve_env_value(env_path, key))
    }

    /// Resolve network inputs from a configuration owner's validated document.
    pub fn from_admitted_environment(
        values: &std::collections::BTreeMap<String, Option<String>>,
    ) -> Self {
        Self::from_resolved(|key| {
            resolve_layered_env_value(key, |key| values.get(key).cloned().flatten())
        })
    }

    fn from_resolved(resolve: impl Fn(&str) -> Option<String>) -> Self {
        let Self {
            bind_host: def_bind,
            ws_port: def_ws,
            http_port: def_http,
            audio_ws_port: def_audio,
            capability_stream_enabled: def_cap,
        } = Self::default();
        Self {
            bind_host: parse_bind_host(resolve("core.bind-addr"), def_bind),
            ws_port: parse_resolved_port(resolve("core.ws-port"), "core.ws-port", def_ws),
            http_port: parse_resolved_port(resolve("core.http-port"), "core.http-port", def_http),
            audio_ws_port: parse_resolved_port(
                resolve("core.audio-ws-port"),
                "core.audio-ws-port",
                def_audio,
            ),
            capability_stream_enabled: resolve("core.enable-capability-stream")
                .map(|v| parse_permissive_bool(&v))
                .unwrap_or(def_cap),
        }
    }
}

/// Permissive truthy parser for env-backed booleans.
///
/// Accepts the historical truthy set (`1` / `true` / `yes` / `on`,
/// case-insensitive) so existing `.env` files written under either the
/// pre-registry runtime or the documented contract in
/// `docs/ipc/core-rio.md` keep working. The CLI-side `FieldSpec::Bool`
/// validator is intentionally stricter (only `true` / `false`) and that
/// asymmetry is covered by tests on both sides.
fn parse_permissive_bool(value: &str) -> bool {
    matches!(
        value.to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Resolve and semantically validate `core.bind-addr`.
///
/// The CLI layer (`ValidatedString { kind: Ipv4Addr }`) rejects non-IPv4
/// values at entry time, but values can still arrive via `.env` or process
/// env without CLI validation. This helper provides defense-in-depth:
/// it parses through `Ipv4Addr::from_str`, logs a warning, and falls back
/// to the registered default on any failure so the runtime always has a
/// parseable bind host.
///
/// Scope: IPv4 only. Kiki's listeners (`format!("{host}:{port}")`) and the
/// rest of the stack assume IPv4 literals; IPv6 would also require the
/// bracketed `[host]:port` form downstream. Hostnames (including
/// `localhost`) are rejected because `SocketAddr` binding does not resolve
/// DNS. Operators must use an IPv4 literal.
fn parse_bind_host(value: Option<String>, fallback: String) -> String {
    let Some(raw) = value else {
        return fallback;
    };
    match Ipv4Addr::from_str(&raw) {
        Ok(_) => raw,
        Err(e) => {
            log::warn!(
                "Ignoring invalid core.bind-addr value {:?}: {}. Falling back to {:?}.",
                raw,
                e,
                fallback
            );
            fallback
        }
    }
}

/// Parse a port value from the registry, rejecting anything outside the
/// registered `FieldSpec::Int` range (notably port `0`, which `u16::parse`
/// accepts but the registry forbids). On any failure — key not registered,
/// registered with a non-`Int` spec, bad parse, or out-of-range — fall
/// back to `fallback` and emit a `log::warn!` identifying the key, the
/// rejected raw value, the reason, and the fallback so mis-configurations
/// are diagnosable instead of silent.
fn parse_resolved_port(value: Option<String>, dot_key: &str, fallback: u16) -> u16 {
    let Some(raw) = value else {
        return fallback;
    };
    let Ok(parsed) = raw.parse::<u64>() else {
        log::warn!(
            "Ignoring invalid {dot_key} value {raw:?}: not a non-negative integer. Falling back to {fallback}.",
        );
        return fallback;
    };
    match find_key(dot_key).map(|k| &k.spec) {
        Some(FieldSpec::Int { min, max }) if parsed >= *min && parsed <= *max => {
            match u16::try_from(parsed) {
                Ok(v) => v,
                Err(_) => {
                    log::warn!(
                        "Ignoring out-of-u16 {dot_key} value {raw:?}: exceeds u16::MAX. Falling back to {fallback}.",
                    );
                    fallback
                }
            }
        }
        Some(FieldSpec::Int { min, max }) => {
            log::warn!(
                "Ignoring out-of-range {dot_key} value {raw:?}: outside [{min}, {max}]. Falling back to {fallback}.",
            );
            fallback
        }
        _ => {
            log::warn!(
                "Ignoring {dot_key} value {raw:?}: key is not registered as FieldSpec::Int. Falling back to {fallback}.",
            );
            fallback
        }
    }
}

/// Mask a secret value for safe logging/display.
///
/// Shows first 3 and last 3 characters, masks middle with `***`.
/// Non-secret values are returned unchanged.
pub fn mask_secret(key: &str, value: &str) -> Result<String, CoreError> {
    let config_key = find_key(key).ok_or_else(|| CoreError::ConfigUnknownKey(key.to_string()))?;

    if !config_key.secret {
        return Ok(value.to_string());
    }

    if value.len() <= 6 {
        return Ok("***".to_string());
    }

    let first_3 = &value[..3];
    let last_3 = &value[value.len() - 3..];
    Ok(format!("{first_3}***{last_3}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_test_util::env::EnvVarGuard;

    #[test]
    fn test_config_keys_count() {
        assert_eq!(CONFIG_KEYS.len(), 42, "Should have exactly 42 keys");
    }

    #[test]
    fn xai_reasoning_has_a_validated_backward_compatible_default() {
        let key = find_key("xai.reasoning-effort").unwrap();
        assert_eq!(key.file, ConfigFile::Settings);
        assert_eq!(key.default_value, Some("high"));
        assert!(validate_value(key.key, "high").is_ok());
        assert!(validate_value(key.key, "none").is_ok());
        assert!(validate_value(key.key, "low").is_err());
    }

    #[test]
    fn test_find_key_exists() {
        let key = find_key("xai.api-key");
        assert!(key.is_some());
        assert_eq!(key.unwrap().key, "xai.api-key");
        assert!(key.unwrap().secret);
    }

    #[test]
    fn test_find_key_not_found() {
        let key = find_key("nonexistent.key");
        assert!(key.is_none());
    }

    #[test]
    fn test_all_keys_returns_all() {
        let keys = all_keys();
        assert_eq!(keys.len(), 42);
        assert!(keys.iter().any(|k| k.key == "xai.api-key"));
        assert!(keys.iter().any(|k| k.key == "audio.input-volume"));
        assert!(keys.iter().any(|k| k.key == "audio.rio-volume"));
        assert!(keys.iter().any(|k| k.key == "audio.sfx-volume"));
        assert!(keys.iter().any(|k| k.key == "audio.system-volume"));
        assert!(keys.iter().any(|k| k.key == "services.start-on-boot"));
        assert!(keys.iter().any(|k| k.key == "core.bind-addr"));
        assert!(keys.iter().any(|k| k.key == "core.ws-port"));
        assert!(keys
            .iter()
            .any(|k| k.key == "core.enable-capability-stream"));
    }

    #[test]
    fn test_validate_value_string() {
        assert!(validate_value("xai.model", "grok-2").is_ok());
        assert!(validate_value("xai.model", "").is_ok());
    }

    #[test]
    fn test_validate_value_float_in_range() {
        assert!(validate_value("audio.input-volume", "0.5").is_ok());
        assert!(validate_value("audio.input-volume", "1.0").is_ok());
        assert!(validate_value("audio.input-volume", "0.0").is_ok());
    }

    #[test]
    fn test_validate_value_float_out_of_range() {
        assert!(validate_value("audio.input-volume", "1.5").is_err());
        assert!(validate_value("audio.input-volume", "-0.1").is_err());
    }

    #[test]
    fn test_validate_value_float_invalid() {
        assert!(validate_value("audio.input-volume", "invalid").is_err());
    }

    #[test]
    fn test_validate_value_float_non_finite() {
        assert!(validate_value("audio.input-volume", "NaN").is_err());
        assert!(validate_value("audio.input-volume", "inf").is_err());
        assert!(validate_value("audio.input-volume", "-inf").is_err());
    }

    #[test]
    fn test_validate_value_bool() {
        assert!(validate_value("dcs.auto-detect", "true").is_ok());
        assert!(validate_value("dcs.auto-detect", "false").is_ok());
        assert!(validate_value("dcs.auto-detect", "True").is_ok());
        assert!(validate_value("dcs.auto-detect", "FALSE").is_ok());
        assert!(validate_value("dcs.auto-detect", "yes").is_err());
        assert!(validate_value("dcs.auto-detect", "1").is_err());
    }

    #[test]
    fn test_validate_value_int() {
        assert!(validate_value("rio.audio-port", "8080").is_ok());
        assert!(validate_value("rio.audio-port", "1").is_ok());
        assert!(validate_value("rio.audio-port", "65535").is_ok());
    }

    #[test]
    fn test_validate_value_int_out_of_range() {
        assert!(validate_value("rio.audio-port", "0").is_err());
        assert!(validate_value("rio.audio-port", "65536").is_err());
        assert!(validate_value("rio.audio-port", "-1").is_err());
    }

    #[test]
    fn test_validate_value_int_invalid() {
        assert!(validate_value("rio.audio-port", "invalid").is_err());
        assert!(validate_value("rio.audio-port", "7.5").is_err());

        let result = validate_value("rio.ws-port", "7210");
        assert!(matches!(result, Err(CoreError::ConfigUnknownKey(_))));
    }

    #[test]
    fn test_validate_value_enum() {
        assert!(validate_value("vr.theme-preset", "dark").is_ok());
        assert!(validate_value("vr.theme-preset", "cockpit").is_ok());
        assert!(validate_value("vr.theme-preset", "high-contrast").is_ok());
        // Compositor also accepts underscore form (theme.rs:147)
        assert!(validate_value("vr.theme-preset", "high_contrast").is_ok());
        assert!(validate_value("vr.theme-preset", "neon").is_err());
    }

    #[test]
    fn test_validate_value_enum_anchors() {
        assert!(validate_value("vr.subtitle.anchor", "bottom-center").is_ok());
        assert!(validate_value("vr.subtitle.anchor", "top-left").is_ok());
        assert!(validate_value("vr.subtitle.anchor", "nowhere").is_err());
    }

    #[test]
    fn test_validate_value_unknown_key() {
        let result = validate_value("unknown.key", "value");
        assert!(matches!(result, Err(CoreError::ConfigUnknownKey(_))));
    }

    #[test]
    fn test_validate_value_vr_float_ranges() {
        assert!(validate_value("vr.safe-zone-deg", "10.0").is_ok());
        assert!(validate_value("vr.safe-zone-deg", "0.0").is_ok());
        assert!(validate_value("vr.safe-zone-deg", "20.0").is_ok());
        assert!(validate_value("vr.safe-zone-deg", "21.0").is_err());
        assert!(validate_value("vr.safe-zone-deg", "-1.0").is_err());

        assert!(validate_value("vr.cylinder-radius", "0.5").is_ok());
        assert!(validate_value("vr.cylinder-radius", "3.5").is_ok());
        assert!(validate_value("vr.cylinder-radius", "0.4").is_err());
        assert!(validate_value("vr.cylinder-radius", "3.6").is_err());
    }

    #[test]
    fn test_validate_value_vr_int_ranges() {
        assert!(validate_value("vr.subtitle.max-stack", "1").is_ok());
        assert!(validate_value("vr.subtitle.max-stack", "8").is_ok());
        assert!(validate_value("vr.subtitle.max-stack", "0").is_err());
        assert!(validate_value("vr.subtitle.max-stack", "9").is_err());

        assert!(validate_value("vr.subtitle.dismiss-ms", "0").is_ok());
        assert!(validate_value("vr.subtitle.dismiss-ms", "60000").is_ok());
        assert!(validate_value("vr.subtitle.dismiss-ms", "60001").is_err());
    }

    #[test]
    fn test_validate_value_speech_ranges() {
        assert!(validate_value("speech.session-timeout", "5").is_ok());
        assert!(validate_value("speech.session-timeout", "120").is_ok());
        assert!(validate_value("speech.session-timeout", "4").is_err());
        assert!(validate_value("speech.session-timeout", "121").is_err());

        assert!(validate_value("speech.recognition-confidence-threshold", "0.3").is_ok());
        assert!(validate_value("speech.recognition-confidence-threshold", "1.1").is_err());
    }

    #[test]
    fn test_mask_secret_api_key() {
        let masked = mask_secret("xai.api-key", "sk-1234567890abcdef").unwrap();
        assert_eq!(masked, "sk-***def");
    }

    #[test]
    fn test_mask_secret_short_value() {
        let masked = mask_secret("xai.api-key", "short").unwrap();
        assert_eq!(masked, "***");
    }

    #[test]
    fn test_mask_secret_non_secret_key() {
        let unmasked = mask_secret("xai.model", "grok-2").unwrap();
        assert_eq!(unmasked, "grok-2");
    }

    #[test]
    fn test_mask_secret_unknown_key() {
        let result = mask_secret("unknown.key", "value");
        assert!(matches!(result, Err(CoreError::ConfigUnknownKey(_))));
    }

    #[test]
    fn test_vr_keys_exist_and_have_correct_specs() {
        let float_keys = [
            "vr.safe-zone-deg",
            "vr.cylinder-radius",
            "vr.cylinder-vertical-offset",
        ];
        for key_name in &float_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Float { .. }),
                "{key_name} should be Float"
            );
            assert_eq!(key.file, ConfigFile::Settings, "{key_name}");
        }

        let enum_keys = [
            "vr.theme-preset",
            "vr.subtitle.anchor",
            "vr.comms.anchor",
            "vr.checklist.anchor",
        ];
        for key_name in &enum_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Enum { .. }),
                "{key_name} should be Enum"
            );
        }

        let bool_keys = [
            "vr.subtitle.enabled",
            "vr.comms.enabled",
            "vr.checklist.enabled",
        ];
        for key_name in &bool_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Bool),
                "{key_name} should be Bool"
            );
        }

        let int_keys = [
            "vr.subtitle.max-stack",
            "vr.subtitle.dismiss-ms",
            "vr.comms.max-stack",
            "vr.comms.dismiss-ms",
            "vr.checklist.max-stack",
            "vr.checklist.dismiss-ms",
        ];
        for key_name in &int_keys {
            let key = find_key(key_name).expect(key_name);
            assert!(
                matches!(key.spec, FieldSpec::Int { .. }),
                "{key_name} should be Int"
            );
        }
    }

    #[test]
    fn test_vr_keys_have_default_values() {
        assert_eq!(
            find_key("vr.safe-zone-deg").unwrap().default_value,
            Some("5.0")
        );
        assert_eq!(
            find_key("vr.cylinder-radius").unwrap().default_value,
            Some("1.5")
        );
        assert_eq!(
            find_key("vr.theme-preset").unwrap().default_value,
            Some("dark")
        );
        assert_eq!(
            find_key("vr.subtitle.anchor").unwrap().default_value,
            Some("bottom-center")
        );
        assert_eq!(
            find_key("vr.comms.dismiss-ms").unwrap().default_value,
            Some("8000")
        );
        assert_eq!(
            find_key("vr.checklist.dismiss-ms").unwrap().default_value,
            Some("0")
        );
    }

    #[test]
    fn test_env_keys_have_correct_file_and_env_var() {
        let xai_key = find_key("xai.api-key").unwrap();
        assert_eq!(xai_key.file, ConfigFile::Env);
        assert_eq!(xai_key.env_var, Some("XAI_API_KEY"));

        let vosk = find_key("speech.vosk-model-path").unwrap();
        assert_eq!(vosk.file, ConfigFile::Env);
        assert_eq!(vosk.env_var, Some("VOSK_MODEL_PATH"));

        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("rio.")) {
            assert_eq!(key.file, ConfigFile::Env);
            assert!(key.env_var.is_some(), "{} should have env_var", key.key);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("core.")) {
            assert_eq!(key.file, ConfigFile::Env);
            assert!(key.env_var.is_some(), "{} should have env_var", key.key);
        }
    }

    #[test]
    fn test_settings_keys_have_no_env_var() {
        for key in CONFIG_KEYS
            .iter()
            .filter(|k| k.file == ConfigFile::Settings)
        {
            assert!(
                key.env_var.is_none(),
                "{} is a Settings key but has env_var",
                key.key
            );
        }
    }

    #[test]
    fn test_dot_key_to_env_var_delegates() {
        assert_eq!(dot_key_to_env_var("xai.api-key"), Some("XAI_API_KEY"));
        assert_eq!(dot_key_to_env_var("rio.ws-port"), None);
        assert_eq!(dot_key_to_env_var("rio.audio-port"), Some("AUDIO_WS_PORT"));
        assert_eq!(dot_key_to_env_var("core.ws-url"), Some("CORE_WS_URL"));
        assert_eq!(
            dot_key_to_env_var("core.audio-ws-port"),
            Some("CORE_AUDIO_WS_PORT")
        );
        assert_eq!(
            dot_key_to_env_var("speech.vosk-model-path"),
            Some("VOSK_MODEL_PATH")
        );
        assert_eq!(dot_key_to_env_var("core.bind-addr"), Some("CORE_BIND_ADDR"));
        assert_eq!(dot_key_to_env_var("core.ws-port"), Some("CORE_WS_PORT"));
        assert_eq!(
            dot_key_to_env_var("core.enable-capability-stream"),
            Some("CORE_ENABLE_CAPABILITY_STREAM")
        );
        assert_eq!(dot_key_to_env_var("audio.input-volume"), None);
        assert_eq!(dot_key_to_env_var("nonexistent"), None);
    }

    #[test]
    fn test_settings_keys_have_correct_file() {
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("audio.")) {
            assert_eq!(key.file, ConfigFile::Settings);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("dcs.")) {
            assert_eq!(key.file, ConfigFile::Settings);
        }
        for key in CONFIG_KEYS
            .iter()
            .filter(|k| k.key.starts_with("services."))
        {
            assert_eq!(key.file, ConfigFile::Settings);
        }
        for key in CONFIG_KEYS.iter().filter(|k| k.key.starts_with("vr.")) {
            assert_eq!(key.file, ConfigFile::Settings);
        }
    }

    #[test]
    fn test_secret_keys_marked_correctly() {
        let secret_keys = vec!["xai.api-key"];
        for key_name in secret_keys {
            let key = find_key(key_name).unwrap();
            assert!(key.secret, "{key_name} should be marked as secret");
        }
    }

    #[test]
    fn test_type_mapping_audio_volumes() {
        let input_vol = find_key("audio.input-volume").unwrap();
        assert!(matches!(input_vol.spec, FieldSpec::Float { .. }));

        let output_vol = find_key("audio.output-volume").unwrap();
        assert!(matches!(output_vol.spec, FieldSpec::Float { .. }));
    }

    #[test]
    fn test_type_mapping_bool_flags() {
        let auto_detect = find_key("dcs.auto-detect").unwrap();
        assert!(matches!(auto_detect.spec, FieldSpec::Bool));

        let auto_start = find_key("services.auto-start").unwrap();
        assert!(matches!(auto_start.spec, FieldSpec::Bool));

        let start_on_boot = find_key("services.start-on-boot").unwrap();
        assert!(matches!(start_on_boot.spec, FieldSpec::Bool));
    }

    #[test]
    fn test_type_mapping_ports() {
        assert!(find_key("rio.ws-port").is_none());

        let audio_port = find_key("rio.audio-port").unwrap();
        assert!(matches!(audio_port.spec, FieldSpec::Int { .. }));
    }

    #[test]
    fn test_default_value_population() {
        let some_count = CONFIG_KEYS
            .iter()
            .filter(|k| k.default_value.is_some())
            .count();
        let none_count = CONFIG_KEYS
            .iter()
            .filter(|k| k.default_value.is_none())
            .count();

        assert_eq!(
            some_count, 27,
            "Should have exactly 27 keys with Some default_value"
        );
        assert_eq!(
            none_count, 15,
            "Should have exactly 15 keys with None default_value"
        );

        let rio_audio_port = find_key("rio.audio-port").unwrap();
        assert_eq!(rio_audio_port.default_value, Some("8080"));

        let core_ws_url = find_key("core.ws-url").unwrap();
        assert_eq!(core_ws_url.default_value, Some("ws://127.0.0.1:7200"));

        let core_bind_addr = find_key("core.bind-addr").unwrap();
        assert_eq!(core_bind_addr.default_value, Some("127.0.0.1"));

        let core_ws_port = find_key("core.ws-port").unwrap();
        assert_eq!(core_ws_port.default_value, Some("7200"));

        let core_capability_stream = find_key("core.enable-capability-stream").unwrap();
        assert_eq!(core_capability_stream.default_value, Some("false"));
    }

    #[test]
    fn test_field_spec_type_label() {
        assert_eq!(FieldSpec::String.type_label(), "string");
        assert_eq!(
            FieldSpec::Float { min: 0.0, max: 1.0 }.type_label(),
            "float"
        );
        assert_eq!(FieldSpec::Bool.type_label(), "bool");
        assert_eq!(FieldSpec::Int { min: 0, max: 100 }.type_label(), "int");
        assert_eq!(
            FieldSpec::Enum {
                variants: &["a", "b"]
            }
            .type_label(),
            "enum"
        );
        assert_eq!(
            FieldSpec::ValidatedString {
                kind: StringKind::Ipv4Addr
            }
            .type_label(),
            "ipv4"
        );
        assert_eq!(
            FieldSpec::ValidatedString {
                kind: StringKind::WsUrl
            }
            .type_label(),
            "ws-url"
        );
    }

    #[test]
    #[serial_test::serial]
    fn test_resolve_vosk_model_path_default() {
        // Save and clear VOSK_MODEL_PATH so the test always exercises the
        // default path.  The guard restores the previous value on drop (even
        // on panic) and #[serial] prevents races with other env-mutating tests.
        let _guard = EnvVarGuard::unset("VOSK_MODEL_PATH");

        // Use a temp-dir-based path guaranteed not to exist
        let mut missing = std::env::temp_dir();
        missing.push(format!(
            "kiki-missing-{}.env",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time moves forward")
                .as_nanos()
        ));
        assert!(!missing.exists());
        let path = resolve_vosk_model_path(&missing);
        assert_eq!(path, DEFAULT_VOSK_MODEL_PATH);
    }

    // ===== New-key presence / spec tests =====

    #[test]
    fn test_core_bind_addr_key() {
        let key = find_key("core.bind-addr").expect("core.bind-addr registered");
        assert_eq!(key.file, ConfigFile::Env);
        assert_eq!(key.env_var, Some("CORE_BIND_ADDR"));
        assert!(matches!(
            key.spec,
            FieldSpec::ValidatedString {
                kind: StringKind::Ipv4Addr
            }
        ));
        assert_eq!(key.default_value, Some("127.0.0.1"));
        assert!(!key.secret);
    }

    #[test]
    fn test_core_ws_port_key() {
        let key = find_key("core.ws-port").expect("core.ws-port registered");
        assert_eq!(key.file, ConfigFile::Env);
        assert_eq!(key.env_var, Some("CORE_WS_PORT"));
        assert!(matches!(key.spec, FieldSpec::Int { min: 1, max: 65535 }));
        assert_eq!(key.default_value, Some("7200"));
        assert!(!key.secret);
    }

    #[test]
    fn test_core_enable_capability_stream_key() {
        let key = find_key("core.enable-capability-stream")
            .expect("core.enable-capability-stream registered");
        assert_eq!(key.file, ConfigFile::Env);
        assert_eq!(key.env_var, Some("CORE_ENABLE_CAPABILITY_STREAM"));
        assert!(matches!(key.spec, FieldSpec::Bool));
        assert_eq!(key.default_value, Some("false"));
        assert!(!key.secret);
    }

    // ===== Validation tests for new keys =====

    #[test]
    fn test_validate_value_bind_addr() {
        assert!(validate_value("core.bind-addr", "127.0.0.1").is_ok());
        assert!(validate_value("core.bind-addr", "0.0.0.0").is_ok());
        assert!(validate_value("core.bind-addr", "192.168.1.100").is_ok());

        assert!(validate_value("core.bind-addr", "localhost").is_err());
        assert!(validate_value("core.bind-addr", "").is_err());
        assert!(validate_value("core.bind-addr", "not.an.ip").is_err());
        assert!(validate_value("core.bind-addr", "::1").is_err());
        assert!(validate_value("core.bind-addr", "256.0.0.1").is_err());
    }

    #[test]
    fn test_validate_value_ws_url() {
        assert!(validate_value("core.ws-url", "ws://127.0.0.1:7200").is_ok());
        assert!(validate_value("core.ws-url", "wss://example.com").is_ok());
        assert!(validate_value("core.ws-url", "ws://0.0.0.0:8080/path").is_ok());

        assert!(validate_value("core.ws-url", "http://example.com").is_err());
        assert!(validate_value("core.ws-url", "https://example.com").is_err());
        assert!(validate_value("core.ws-url", "not-a-url").is_err());
        assert!(validate_value("core.ws-url", "").is_err());
    }

    #[test]
    fn test_validate_value_ws_port_range() {
        assert!(validate_value("core.ws-port", "1").is_ok());
        assert!(validate_value("core.ws-port", "7200").is_ok());
        assert!(validate_value("core.ws-port", "65535").is_ok());
        assert!(validate_value("core.ws-port", "0").is_err());
        assert!(validate_value("core.ws-port", "65536").is_err());
    }

    #[test]
    fn test_validate_value_capability_stream_bool() {
        // FieldSpec::Bool is strict: only accepts case-insensitive
        // "true" / "false".  This diverges intentionally from the runtime
        // reader (NetworkConfig::from_env) which accepts the permissive
        // set for backward compat — see docs/ipc/core-rio.md.
        assert!(validate_value("core.enable-capability-stream", "true").is_ok());
        assert!(validate_value("core.enable-capability-stream", "false").is_ok());
        assert!(validate_value("core.enable-capability-stream", "TRUE").is_ok());
        assert!(validate_value("core.enable-capability-stream", "False").is_ok());
        assert!(validate_value("core.enable-capability-stream", "1").is_err());
        assert!(validate_value("core.enable-capability-stream", "yes").is_err());
    }

    // ===== resolve_env_value generic-helper tests =====

    /// Build a temp-dir path guaranteed not to exist, for use as the
    /// `.env` file argument when exercising the "file absent" branch.
    fn unique_missing_env_path(tag: &str) -> std::path::PathBuf {
        let mut p = std::env::temp_dir();
        p.push(format!(
            "kiki-{}-{}.env",
            tag,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time moves forward")
                .as_nanos()
        ));
        p
    }

    #[test]
    #[serial_test::serial]
    fn test_resolve_env_value_returns_default_when_all_absent() {
        let _guard = EnvVarGuard::unset("CORE_BIND_ADDR");
        let missing = unique_missing_env_path("resolve-default");
        assert!(!missing.exists());
        let got = resolve_env_value(&missing, "core.bind-addr");
        assert_eq!(got, Some("127.0.0.1".to_string()));
    }

    #[test]
    #[serial_test::serial]
    fn test_resolve_env_value_returns_process_env() {
        let _guard = EnvVarGuard::set("CORE_BIND_ADDR", "0.0.0.0");
        let missing = unique_missing_env_path("resolve-proc");
        assert!(!missing.exists());
        let got = resolve_env_value(&missing, "core.bind-addr");
        assert_eq!(got, Some("0.0.0.0".to_string()));
    }

    #[test]
    fn test_resolve_env_value_returns_none_for_unknown_key() {
        let missing = unique_missing_env_path("resolve-unknown");
        assert!(!missing.exists());
        let got = resolve_env_value(&missing, "nonexistent.key");
        assert_eq!(got, None);
    }

    #[test]
    #[serial_test::serial]
    fn test_resolve_env_value_trims_blank() {
        // Blank/whitespace process-env values should be treated as unset,
        // falling through to the descriptor default.
        let _guard = EnvVarGuard::set("CORE_BIND_ADDR", "   ");
        let missing = unique_missing_env_path("resolve-blank");
        assert!(!missing.exists());
        let got = resolve_env_value(&missing, "core.bind-addr");
        assert_eq!(got, Some("127.0.0.1".to_string()));
    }

    #[test]
    #[serial_test::serial]
    fn test_resolve_env_value_reads_dotenv() {
        let _guard = EnvVarGuard::unset("CORE_WS_PORT");
        let dotenv = unique_missing_env_path("resolve-dotenv");
        std::fs::write(&dotenv, "CORE_WS_PORT=9000\n").expect("write temp .env");
        let got = resolve_env_value(&dotenv, "core.ws-port");
        // Clean up temp file before asserting so a failure doesn't leak it.
        let _ = std::fs::remove_file(&dotenv);
        assert_eq!(got, Some("9000".to_string()));
    }

    // ===== NetworkConfig::from_env tests =====

    #[test]
    #[serial_test::serial]
    fn test_network_config_defaults() {
        let _g_bind = EnvVarGuard::unset("CORE_BIND_ADDR");
        let _g_ws = EnvVarGuard::unset("CORE_WS_PORT");
        let _g_http = EnvVarGuard::unset("CORE_HTTP_PORT");
        let _g_audio = EnvVarGuard::unset("CORE_AUDIO_WS_PORT");
        let _g_cap = EnvVarGuard::unset("CORE_ENABLE_CAPABILITY_STREAM");
        let missing = unique_missing_env_path("netcfg-defaults");
        assert!(!missing.exists());
        let cfg = NetworkConfig::from_env(Some(&missing));
        assert_eq!(cfg.bind_host, "127.0.0.1");
        assert_eq!(cfg.ws_port, 7200);
        assert_eq!(cfg.http_port, 7201);
        assert_eq!(cfg.audio_ws_port, 7202);
        assert!(!cfg.capability_stream_enabled);
    }

    #[test]
    fn test_network_config_default_matches_registry() {
        // `NetworkConfig::default()` duplicates the registry's `default_value`
        // strings as typed literals. Registry entries stay the single source
        // of truth; this test catches drift the moment either side changes.
        let default = NetworkConfig::default();

        // Destructure to force this test to fail the build (not just fail
        // at runtime) if a new field is added to `NetworkConfig` without a
        // matching registry-default assertion being added below.
        let NetworkConfig {
            bind_host: _,
            ws_port: _,
            http_port: _,
            audio_ws_port: _,
            capability_stream_enabled: _,
        } = default.clone();

        let registered_default = |key: &str| -> &'static str {
            find_key(key)
                .and_then(|k| k.default_value)
                .unwrap_or_else(|| panic!("{key} must have a registered default"))
        };

        assert_eq!(default.bind_host, registered_default("core.bind-addr"));
        assert_eq!(
            default.ws_port.to_string(),
            registered_default("core.ws-port")
        );
        assert_eq!(
            default.http_port.to_string(),
            registered_default("core.http-port")
        );
        assert_eq!(
            default.audio_ws_port.to_string(),
            registered_default("core.audio-ws-port")
        );
        assert_eq!(
            default.capability_stream_enabled,
            parse_permissive_bool(registered_default("core.enable-capability-stream"))
        );
    }

    #[test]
    fn test_dial_host_rewrites_wildcard_to_loopback() {
        let cfg = NetworkConfig {
            bind_host: "0.0.0.0".to_string(),
            ..NetworkConfig::default()
        };
        assert_eq!(cfg.dial_host(), "127.0.0.1");
    }

    #[test]
    fn test_dial_host_preserves_loopback_and_lan() {
        for host in ["127.0.0.1", "127.0.0.2", "192.168.1.50", "10.0.0.1"] {
            let cfg = NetworkConfig {
                bind_host: host.to_string(),
                ..NetworkConfig::default()
            };
            assert_eq!(cfg.dial_host(), host, "dial_host must preserve {host}");
        }
    }

    #[test]
    fn test_dial_host_is_semantic_not_lexical() {
        // Belt-and-suspenders: if a non-canonical wildcard spelling ever
        // slipped past `parse_bind_host` (current Rust rejects forms like
        // "0.0.0.00", but future parser changes or alternate upstreams may
        // differ), `dial_host` must still normalize via `Ipv4Addr::is_unspecified`.
        // Construct the field directly to bypass `parse_bind_host`.
        let cfg = NetworkConfig {
            bind_host: "0.0.0.0".to_string(),
            ..NetworkConfig::default()
        };
        // Sanity: semantic rewrite is the contract documented on dial_host.
        let parsed = Ipv4Addr::from_str(&cfg.bind_host).expect("canonical wildcard parses");
        assert!(parsed.is_unspecified());
        assert_eq!(cfg.dial_host(), "127.0.0.1");
    }

    #[test]
    fn test_vosk_model_path_const_matches_registry() {
        // `DEFAULT_VOSK_MODEL_PATH` is the belt-and-suspenders fallback used
        // when the registry lookup itself fails. It must track the registered
        // default_value of `speech.vosk-model-path` so an operator's absolute
        // last-resort path never diverges from the advertised one.
        let registered = find_key("speech.vosk-model-path")
            .and_then(|k| k.default_value)
            .expect("speech.vosk-model-path must have a registered default");
        assert_eq!(DEFAULT_VOSK_MODEL_PATH, registered);
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_capability_stream_permissive_parser() {
        // The runtime reader deliberately accepts the historical truthy set
        // (1/true/yes/on, case-insensitive) even though FieldSpec::Bool is
        // strict — this asymmetry is documented in docs/ipc/core-rio.md.
        let missing = unique_missing_env_path("netcfg-capstream");
        assert!(!missing.exists());

        for truthy in ["1", "true", "TRUE", "yes", "on"] {
            let _guard = EnvVarGuard::set("CORE_ENABLE_CAPABILITY_STREAM", truthy);
            let cfg = NetworkConfig::from_env(Some(&missing));
            assert!(
                cfg.capability_stream_enabled,
                "value {truthy:?} should be treated as truthy",
            );
        }

        for falsy in ["false", "0", "no", "off", ""] {
            let _guard = EnvVarGuard::set("CORE_ENABLE_CAPABILITY_STREAM", falsy);
            let cfg = NetworkConfig::from_env(Some(&missing));
            assert!(
                !cfg.capability_stream_enabled,
                "value {falsy:?} should be treated as falsy",
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_capability_stream_reads_dotenv() {
        // Exercise the process-env → .env → default precedence end-to-end for
        // the permissive bool parser: with no process env set, the `.env`
        // value should win and be interpreted via the permissive rules.
        let _guard = EnvVarGuard::unset("CORE_ENABLE_CAPABILITY_STREAM");

        let env_path = unique_missing_env_path("netcfg-capstream-dotenv");
        std::fs::write(&env_path, "CORE_ENABLE_CAPABILITY_STREAM=yes\n").expect("write temp .env");

        let cfg = NetworkConfig::from_env(Some(&env_path));
        assert!(
            cfg.capability_stream_enabled,
            "permissive truthy value in .env should enable the capability stream",
        );

        let _ = std::fs::remove_file(&env_path);
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_from_env_http_port_process_env_overrides_dotenv() {
        // Mirrors `test_network_config_process_env_overrides_dotenv` for the
        // HTTP port: process env must win over `.env`. Pin one value in `.env`
        // and a different one in the process env, then assert the process env
        // value is what ends up in the snapshot.
        let env_path = unique_missing_env_path("netcfg-precedence-http");
        std::fs::write(&env_path, "CORE_HTTP_PORT=9101\n").expect("write temp .env");

        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "9102");
        let cfg = NetworkConfig::from_env(Some(&env_path));
        assert_eq!(
            cfg.http_port, 9102,
            "process env CORE_HTTP_PORT must override the value in .env",
        );

        let _ = std::fs::remove_file(&env_path);
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_process_env_overrides_dotenv() {
        // Process env must win over .env — mirrors the precedence that the
        // registry-backed resolvers document. Pin a port in .env, then set a
        // conflicting port in the process env and assert the process env wins.
        let env_path = unique_missing_env_path("netcfg-precedence");
        std::fs::write(&env_path, "CORE_WS_PORT=9001\n").expect("write temp .env");

        let _guard = EnvVarGuard::set("CORE_WS_PORT", "9002");
        let cfg = NetworkConfig::from_env(Some(&env_path));
        assert_eq!(
            cfg.ws_port, 9002,
            "process env CORE_WS_PORT must override the value in .env",
        );

        let _ = std::fs::remove_file(&env_path);
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_from_env_rejects_invalid_bind_addr() {
        // `core.bind-addr` is a permissive String at the CLI layer, but the
        // runtime parses it as an IPv4 literal. A bad value (e.g. the hostname
        // `localhost`, a typo, an IPv6 literal — IPv6 is not supported — or
        // garbage in `.env`) must fall back to the registered default so no
        // listener ever sees an unparseable host.
        let missing = unique_missing_env_path("netcfg-bindaddr-invalid");
        assert!(!missing.exists());

        for bad in ["localhost", "not.an.ip", "1.2.3", "   ", "::1", "fe80::1"] {
            let _guard = EnvVarGuard::set("CORE_BIND_ADDR", bad);
            let cfg = NetworkConfig::from_env(Some(&missing));
            assert_eq!(
                cfg.bind_host, "127.0.0.1",
                "invalid bind-addr {bad:?} must fall back to the registered default",
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_rejects_port_zero_outside_field_spec_range() {
        // `FieldSpec::Int { min: 1, max: 65535 }` forbids port 0, but `u16`
        // would accept it. `NetworkConfig::from_env` must honor the registered
        // range and fall back to the registered default. Cover both ports
        // symmetrically at both the low (0) and high (65536) edges.
        let missing = unique_missing_env_path("netcfg-portzero");
        assert!(!missing.exists());

        for (env_var, bad, expected_default, field) in [
            ("CORE_WS_PORT", "0", 7200u16, "ws"),
            ("CORE_WS_PORT", "65536", 7200u16, "ws"),
            ("CORE_HTTP_PORT", "0", 7201u16, "http"),
            ("CORE_HTTP_PORT", "65536", 7201u16, "http"),
            ("CORE_AUDIO_WS_PORT", "0", 7202u16, "audio"),
            ("CORE_AUDIO_WS_PORT", "65536", 7202u16, "audio"),
        ] {
            let _guard = EnvVarGuard::set(env_var, bad);
            let cfg = NetworkConfig::from_env(Some(&missing));
            let got = match field {
                "ws" => cfg.ws_port,
                "http" => cfg.http_port,
                "audio" => cfg.audio_ws_port,
                _ => unreachable!("unknown field {field}"),
            };
            assert_eq!(
                got, expected_default,
                "{env_var}={bad} must fall back to the registered default {expected_default}",
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_from_env_none_returns_defaults_when_no_process_env() {
        // None skips the .env layer entirely. With all process-env vars cleared,
        // every field must fall back to the registered default. This is the
        // canonical "no app-data .env available, no operator overrides" path —
        // exercised every time AppPaths::resolve fails at the edge.
        let _g_bind = EnvVarGuard::unset("CORE_BIND_ADDR");
        let _g_ws = EnvVarGuard::unset("CORE_WS_PORT");
        let _g_http = EnvVarGuard::unset("CORE_HTTP_PORT");
        let _g_audio = EnvVarGuard::unset("CORE_AUDIO_WS_PORT");
        let _g_cap = EnvVarGuard::unset("CORE_ENABLE_CAPABILITY_STREAM");

        let cfg = NetworkConfig::from_env(None);

        assert_eq!(cfg.bind_host, "127.0.0.1");
        assert_eq!(cfg.ws_port, 7200);
        assert_eq!(cfg.http_port, 7201);
        assert_eq!(cfg.audio_ws_port, 7202);
        assert!(!cfg.capability_stream_enabled);
    }

    #[test]
    #[serial_test::serial]
    fn test_network_config_from_env_none_honors_process_env_overrides() {
        // None still honors process-env overrides; the .env layer is the only
        // one skipped. An operator who exported CORE_HTTP_PORT in the launcher
        // or supervisor must still see their value take effect even when no
        // app-data .env is available.
        let _g_bind = EnvVarGuard::unset("CORE_BIND_ADDR");
        let _g_ws = EnvVarGuard::unset("CORE_WS_PORT");
        let _g_audio = EnvVarGuard::unset("CORE_AUDIO_WS_PORT");
        let _g_cap = EnvVarGuard::unset("CORE_ENABLE_CAPABILITY_STREAM");
        let _g_http = EnvVarGuard::set("CORE_HTTP_PORT", "9101");

        let cfg = NetworkConfig::from_env(None);

        assert_eq!(
            cfg.http_port, 9101,
            "process env CORE_HTTP_PORT must override the registered default even when .env is skipped",
        );
    }

    #[test]
    #[serial_test::serial]
    fn test_parse_port_rejects_non_int_spec_key() {
        // `parse_port` must fall back whenever the registered key's spec is
        // not `FieldSpec::Int`. `core.bind-addr` is registered as
        // `FieldSpec::ValidatedString { kind: StringKind::Ipv4Addr }`, so
        // passing it to `parse_port` with a numerically-parseable value should
        // still return the fallback.
        // This covers the branch tightened for PR #135 review feedback.
        let _guard = EnvVarGuard::set("CORE_BIND_ADDR", "8080");
        let missing = unique_missing_env_path("parse-port-non-int");
        assert!(!missing.exists());
        assert_eq!(
            parse_resolved_port(
                resolve_env_value(&missing, "core.bind-addr"),
                "core.bind-addr",
                4242
            ),
            4242
        );
    }

    #[test]
    #[serial_test::serial]
    fn test_parse_port_rejects_unregistered_key() {
        // An unregistered dot-key has no spec to validate against, so
        // `parse_port` must fall back even if the env var happens to be set
        // to a parseable integer.
        let missing = unique_missing_env_path("parse-port-unknown");
        assert!(!missing.exists());
        assert_eq!(
            parse_resolved_port(
                resolve_env_value(&missing, "nonexistent.port"),
                "nonexistent.port",
                4242
            ),
            4242
        );
    }
}
