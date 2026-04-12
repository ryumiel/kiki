use clap::Subcommand;
use kiki_core::config_registry::{
    all_keys, dot_key_to_env_var, find_key, mask_secret, validate_value, ConfigFile,
};
use kiki_core::dotenv;
use kiki_core::paths::AppPaths;
use kiki_dcs::dcs_bios::replay::{CapturedMessage, ReplayHarness};
use std::fs;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket as TokioUdpSocket;

use super::http_client::CoreClient;
use kiki_tools::error::CliError;

#[derive(Subcommand, Debug)]
pub enum ConfigAction {
    /// Get a config value
    Get {
        /// Config key in dot notation (e.g., xai.api-key)
        key: String,
    },
    /// Set a config value
    Set {
        /// Config key in dot notation (e.g., xai.api-key)
        key: String,
        /// Value to set
        value: String,
    },
    /// List all configurable keys
    List,
}

pub fn run_doctor() {
    println!("kiki doctor");
    println!("Port checks:");
    println!("  tcp 7200: {}", check_tcp_port(7200));
    println!("  tcp 7201: {}", check_tcp_port(7201));
    println!("  udp 33491: {}", check_udp_port(33491));
    println!("  udp 33492: {}", check_udp_port(33492));

    println!("VAICOM patch status: {}", check_vaicom_patch_status());
    println!("DCS-BIOS probe: {}", probe_dcs_bios());

    let client = CoreClient::new("127.0.0.1", 7201);
    if client.is_core_running() {
        println!("Core health: ● running");
    } else {
        println!("Core health: ○ not running");
    }
}

pub fn run_config(action: ConfigAction) -> Result<(), CliError> {
    let paths = AppPaths::resolve().map_err(|source| CliError::AppPathsResolve { source })?;
    paths
        .ensure_dirs()
        .map_err(|source| CliError::AppDirsEnsure { source })?;

    match action {
        ConfigAction::Get { key } => config_get(&paths, &key),
        ConfigAction::Set { key, value } => config_set(&paths, &key, &value),
        ConfigAction::List => config_list(&paths),
    }
}

fn config_get(paths: &AppPaths, key: &str) -> Result<(), CliError> {
    let config_key = find_key(key).ok_or_else(|| CliError::UnknownConfigKey {
        key: key.to_string(),
    })?;

    let value = match config_key.file {
        ConfigFile::Env => {
            let env_var = dot_key_to_env_var(key).ok_or_else(|| CliError::MissingEnvMapping {
                key: key.to_string(),
            })?;
            let env_path = paths.env_file();
            dotenv::get_env_value(&env_path, env_var).map_err(|source| CliError::EnvRead {
                path: env_path,
                source,
            })?
        }
        ConfigFile::Settings => settings_get_value(paths, key)?,
    };

    match value {
        Some(v) => {
            let display = mask_secret(key, &v).unwrap_or(v);
            println!("{}", display);
        }
        None => println!("(not set)"),
    }
    Ok(())
}

fn config_set(paths: &AppPaths, key: &str, value: &str) -> Result<(), CliError> {
    let config_key = find_key(key).ok_or_else(|| CliError::UnknownConfigKey {
        key: key.to_string(),
    })?;
    validate_value(key, value)?;

    match config_key.file {
        ConfigFile::Env => {
            let env_var = dot_key_to_env_var(key).ok_or_else(|| CliError::MissingEnvMapping {
                key: key.to_string(),
            })?;
            let env_path = paths.env_file();
            dotenv::set_env_value(&env_path, env_var, value).map_err(|source| {
                CliError::EnvWrite {
                    path: env_path,
                    source,
                }
            })?;
        }
        ConfigFile::Settings => {
            settings_set_value(paths, key, value)?;
        }
    }

    println!("Set {} successfully", key);
    Ok(())
}

fn config_list(paths: &AppPaths) -> Result<(), CliError> {
    println!("{:<30} {:<8} {:<12} Value", "Key", "Type", "File");
    println!("{}", "-".repeat(80));

    for config_key in all_keys() {
        let value = match config_key.file {
            ConfigFile::Env => {
                if let Some(env_var) = dot_key_to_env_var(config_key.key) {
                    dotenv::get_env_value(&paths.env_file(), env_var).unwrap_or(None)
                } else {
                    None
                }
            }
            ConfigFile::Settings => match settings_get_value(paths, config_key.key) {
                Ok(v) => v,
                // Per-key issues (malformed section, unmapped key) degrade
                // to "(not set)"; file-level errors propagate immediately.
                Err(CliError::SettingsSectionNotObject { .. })
                | Err(CliError::MissingSettingsMapping { .. }) => None,
                Err(e) => return Err(e),
            },
        };

        let display_value = match value {
            Some(v) => mask_secret(config_key.key, &v).unwrap_or(v),
            None => "(not set)".to_string(),
        };

        let type_str = format!("{:?}", config_key.value_type);
        let file_str = match config_key.file {
            ConfigFile::Env => ".env",
            ConfigFile::Settings => "settings.json",
        };

        println!(
            "{:<30} {:<8} {:<12} {}",
            config_key.key, type_str, file_str, display_value
        );
    }
    Ok(())
}

fn settings_get_value(paths: &AppPaths, dot_key: &str) -> Result<Option<String>, CliError> {
    let settings_path = paths.settings_file();
    if !settings_path.exists() {
        return Ok(None);
    }

    let content = fs::read_to_string(&settings_path).map_err(|source| CliError::SettingsRead {
        path: settings_path.clone(),
        source,
    })?;
    let json: serde_json::Value =
        serde_json::from_str(&content).map_err(|source| CliError::SettingsParse {
            path: settings_path.clone(),
            source,
        })?;
    if !json.is_object() {
        return Err(CliError::SettingsRootNotObject {
            path: settings_path,
        });
    }

    let path = dot_key_to_json_path(dot_key)?;
    let value = match &path {
        SettingsJsonPath::TopLevel { field } => json.get(*field),
        SettingsJsonPath::Nested { section, field } => match json.get(*section) {
            Some(s) if s.is_object() => s.get(*field),
            Some(_) => {
                return Err(CliError::SettingsSectionNotObject {
                    path: settings_path,
                    section: (*section).to_string(),
                });
            }
            None => None,
        },
    };

    match value {
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
        Some(v) => Ok(Some(v.to_string())),
    }
}

fn settings_set_value(paths: &AppPaths, dot_key: &str, value: &str) -> Result<(), CliError> {
    let settings_path = paths.settings_file();

    let mut json: serde_json::Value = if settings_path.exists() {
        let content =
            fs::read_to_string(&settings_path).map_err(|source| CliError::SettingsRead {
                path: settings_path.clone(),
                source,
            })?;
        let parsed: serde_json::Value =
            serde_json::from_str(&content).map_err(|source| CliError::SettingsParse {
                path: settings_path.clone(),
                source,
            })?;
        if !parsed.is_object() {
            return Err(CliError::SettingsRootNotObject {
                path: settings_path,
            });
        }
        parsed
    } else {
        serde_json::json!({
            "version": 2,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "rio_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false},
            "xai": {"voice": null, "model": null},
            "speech_session_timeout_secs": 20,
            "speech_recognition_confidence_threshold": 0.3
        })
    };

    let path = dot_key_to_json_path(dot_key)?;
    let config_key = find_key(dot_key).ok_or_else(|| CliError::UnknownConfigKey {
        key: dot_key.to_string(),
    })?;

    let json_value = match config_key.value_type {
        kiki_core::config_registry::ConfigType::Float => {
            serde_json::Value::from(value.parse::<f64>().map_err(|_| {
                CliError::InvalidFloatValue {
                    key: dot_key.to_string(),
                    value: value.to_string(),
                }
            })?)
        }
        kiki_core::config_registry::ConfigType::Bool => {
            serde_json::Value::Bool(value.to_lowercase() == "true")
        }
        kiki_core::config_registry::ConfigType::Int => {
            serde_json::Value::from(value.parse::<i64>().map_err(|_| {
                CliError::InvalidIntValue {
                    key: dot_key.to_string(),
                    value: value.to_string(),
                }
            })?)
        }
        kiki_core::config_registry::ConfigType::String => {
            serde_json::Value::String(value.to_string())
        }
    };

    match &path {
        SettingsJsonPath::TopLevel { field } => {
            json.as_object_mut()
                .ok_or_else(|| CliError::SettingsRootNotObject {
                    path: settings_path.clone(),
                })?
                .insert(field.to_string(), json_value);
        }
        SettingsJsonPath::Nested { section, field } => {
            if json.get(*section).is_none() {
                json[*section] = serde_json::json!({});
            }
            let section_val =
                json.get_mut(*section)
                    .ok_or_else(|| CliError::SettingsSectionNotObject {
                        path: settings_path.clone(),
                        section: (*section).to_string(),
                    })?;
            if !section_val.is_object() {
                return Err(CliError::SettingsSectionNotObject {
                    path: settings_path,
                    section: (*section).to_string(),
                });
            }
            section_val
                .as_object_mut()
                .ok_or_else(|| CliError::SettingsSectionNotObject {
                    path: settings_path.clone(),
                    section: (*section).to_string(),
                })?
                .insert(field.to_string(), json_value);
        }
    }

    let content =
        serde_json::to_string_pretty(&json).map_err(|source| CliError::SettingsSerialize {
            path: settings_path.clone(),
            source,
        })?;
    fs::write(&settings_path, content).map_err(|source| CliError::SettingsWrite {
        path: settings_path,
        source,
    })?;

    Ok(())
}

/// JSON path within `settings.json` for a configuration key.
///
/// Most settings live inside a named section object (e.g.
/// `json["audio"]["input_volume"]`). A few fields — notably the speech
/// thresholds — are stored at the document root.
enum SettingsJsonPath {
    /// Field lives at the JSON root (e.g. `json["speech_session_timeout_secs"]`).
    TopLevel { field: &'static str },
    /// Field lives inside a section object (e.g. `json["audio"]["input_volume"]`).
    Nested {
        section: &'static str,
        field: &'static str,
    },
}

fn dot_key_to_json_path(dot_key: &str) -> Result<SettingsJsonPath, CliError> {
    use SettingsJsonPath::{Nested, TopLevel};
    match dot_key {
        "audio.input-device" => Ok(Nested {
            section: "audio",
            field: "input_device",
        }),
        "audio.output-device" => Ok(Nested {
            section: "audio",
            field: "output_device",
        }),
        "audio.input-volume" => Ok(Nested {
            section: "audio",
            field: "input_volume",
        }),
        "audio.output-volume" => Ok(Nested {
            section: "audio",
            field: "output_volume",
        }),
        "audio.rio-volume" => Ok(Nested {
            section: "audio",
            field: "rio_volume",
        }),
        "audio.sfx-volume" => Ok(Nested {
            section: "audio",
            field: "sfx_volume",
        }),
        "audio.system-volume" => Ok(Nested {
            section: "audio",
            field: "system_volume",
        }),
        "dcs.install-path" => Ok(Nested {
            section: "dcs",
            field: "install_path",
        }),
        "dcs.saved-games-path" => Ok(Nested {
            section: "dcs",
            field: "saved_games_path",
        }),
        "dcs.auto-detect" => Ok(Nested {
            section: "dcs",
            field: "auto_detect",
        }),
        "services.auto-start" => Ok(Nested {
            section: "services",
            field: "auto_start",
        }),
        "services.start-on-boot" => Ok(Nested {
            section: "services",
            field: "start_on_boot",
        }),
        "xai.voice" => Ok(Nested {
            section: "xai",
            field: "voice",
        }),
        "speech.vosk-model-path" => Ok(Nested {
            section: "speech",
            field: "vosk_model_path",
        }),
        "speech.recognition-confidence-threshold" => Ok(TopLevel {
            field: "speech_recognition_confidence_threshold",
        }),
        "speech.session-timeout" => Ok(TopLevel {
            field: "speech_session_timeout_secs",
        }),
        _ => Err(CliError::MissingSettingsMapping {
            key: dot_key.to_string(),
        }),
    }
}

pub async fn run_trace(
    out: PathBuf,
    start: bool,
    duration_secs: Option<u64>,
) -> Result<(), CliError> {
    if !start {
        return Err(CliError::TraceRequiresStart);
    }

    let bind_addr = "0.0.0.0:5010".to_string();
    let socket = TokioUdpSocket::bind(&bind_addr)
        .await
        .map_err(|source| CliError::UdpBind {
            address: bind_addr.clone(),
            source,
        })?;

    let multicast = Ipv4Addr::new(239, 255, 50, 10);
    kiki_dcs::dcs_bios::join_multicast_on_all_tokio(&socket, multicast).map_err(|source| {
        CliError::MulticastJoin {
            address: "239.255.50.10:5010".to_string(),
            source,
        }
    })?;

    println!("[Trace] Listening on 239.255.50.10:5010");

    let start_time = Instant::now();
    let mut buffer = [0u8; 4096];
    let mut messages: Vec<CapturedMessage> = Vec::new();
    let mut packet_count: u64 = 0;

    if let Some(duration_secs) = duration_secs {
        let duration_sleep = tokio::time::sleep(Duration::from_secs(duration_secs));
        tokio::pin!(duration_sleep);

        loop {
            tokio::select! {
                result = socket.recv_from(&mut buffer) => {
                    match result {
                        Ok((len, _)) => {
                            let timing = start_time.elapsed().as_secs_f64();
                            messages.push(CapturedMessage {
                                timing,
                                data: hex::encode(&buffer[..len]),
                            });
                            packet_count += 1;
                        }
                        Err(e) => {
                            return Err(CliError::UdpReceive {
                                address: bind_addr.clone(),
                                source: e,
                            });
                        }
                    }
                }
                _ = &mut duration_sleep => {
                    println!("[Trace] Duration reached, stopping.");
                    break;
                }
                _ = tokio::signal::ctrl_c() => {
                    println!("\n[Trace] Stopping on Ctrl+C.");
                    break;
                }
            }
        }
    } else {
        loop {
            tokio::select! {
                result = socket.recv_from(&mut buffer) => {
                    match result {
                        Ok((len, _)) => {
                            let timing = start_time.elapsed().as_secs_f64();
                            messages.push(CapturedMessage {
                                timing,
                                data: hex::encode(&buffer[..len]),
                            });
                            packet_count += 1;
                        }
                        Err(e) => {
                            return Err(CliError::UdpReceive {
                                address: bind_addr.clone(),
                                source: e,
                            });
                        }
                    }
                }
                _ = tokio::signal::ctrl_c() => {
                    println!("\n[Trace] Stopping on Ctrl+C.");
                    break;
                }
            }
        }
    }

    let json =
        serde_json::to_string_pretty(&messages).map_err(|source| CliError::TraceSerialize {
            path: out.clone(),
            source,
        })?;
    fs::write(&out, json).map_err(|source| CliError::TraceWrite {
        path: out.clone(),
        source,
    })?;

    println!(
        "[Trace] Wrote {} packets to {}",
        packet_count,
        out.display()
    );
    Ok(())
}

pub fn run_replay(file: PathBuf) -> Result<(), CliError> {
    let mut harness = ReplayHarness::from_json_file(&file)?;
    let total = harness.message_count();
    println!("[Replay] Loaded {} messages", total);

    let first = harness.step().ok_or(CliError::NoMessages)?;
    println!("[Replay] First: {}", first.describe());

    let remaining = harness.step_all();
    let last = remaining.last().cloned().unwrap_or_else(|| first.clone());
    println!("[Replay] Last: {}", last.describe());
    println!("[Replay] Replay complete: {} frames", total);
    Ok(())
}

fn check_tcp_port(port: u16) -> String {
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            drop(listener);
            "available".to_string()
        }
        Err(err) => match err.kind() {
            std::io::ErrorKind::AddrInUse => "in use".to_string(),
            _ => format!("unavailable: {}", err),
        },
    }
}

fn check_udp_port(port: u16) -> String {
    match UdpSocket::bind(("0.0.0.0", port)) {
        Ok(socket) => {
            drop(socket);
            "available".to_string()
        }
        Err(err) => match err.kind() {
            std::io::ErrorKind::AddrInUse => "in use".to_string(),
            _ => format!("unavailable: {}", err),
        },
    }
}

fn check_vaicom_patch_status() -> String {
    "Use dcs-patcher CLI (kiki-tools) to check patch status".to_string()
}

fn probe_dcs_bios() -> String {
    let socket = match UdpSocket::bind("0.0.0.0:5010") {
        Ok(socket) => socket,
        Err(err) => return format!("probe not available (bind failed: {})", err),
    };

    let multicast = Ipv4Addr::new(239, 255, 50, 10);
    if let Err(e) = kiki_dcs::dcs_bios::join_multicast_on_all(&socket, multicast) {
        return format!("probe not available (multicast join failed: {e})");
    }

    if let Err(err) = socket.set_read_timeout(Some(Duration::from_millis(200))) {
        return format!("probe not available (timeout setup failed: {})", err);
    }

    let mut buffer = [0u8; 2048];
    match socket.recv_from(&mut buffer) {
        Ok((size, from)) => format!("received {} bytes from {}", size, from),
        Err(err)
            if err.kind() == std::io::ErrorKind::WouldBlock
                || err.kind() == std::io::ErrorKind::TimedOut =>
        {
            "no packets received".to_string()
        }
        Err(err) => format!("probe not available ({})", err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_level_key_returns_top_level_path() {
        let path = dot_key_to_json_path("speech.recognition-confidence-threshold").unwrap();
        match path {
            SettingsJsonPath::TopLevel { field } => {
                assert_eq!(field, "speech_recognition_confidence_threshold");
            }
            SettingsJsonPath::Nested { .. } => panic!("expected TopLevel"),
        }
    }

    #[test]
    fn session_timeout_returns_top_level_path() {
        let path = dot_key_to_json_path("speech.session-timeout").unwrap();
        match path {
            SettingsJsonPath::TopLevel { field } => {
                assert_eq!(field, "speech_session_timeout_secs");
            }
            SettingsJsonPath::Nested { .. } => panic!("expected TopLevel"),
        }
    }

    #[test]
    fn nested_key_returns_nested_path() {
        let path = dot_key_to_json_path("audio.input-volume").unwrap();
        match path {
            SettingsJsonPath::Nested { section, field } => {
                assert_eq!(section, "audio");
                assert_eq!(field, "input_volume");
            }
            SettingsJsonPath::TopLevel { .. } => panic!("expected Nested"),
        }
    }

    #[test]
    fn unknown_key_returns_error() {
        let result = dot_key_to_json_path("nonexistent.key");
        assert!(result.is_err());
    }

    #[test]
    fn get_top_level_from_json() {
        let json: serde_json::Value = serde_json::json!({
            "speech_recognition_confidence_threshold": 0.5,
            "speech_session_timeout_secs": 30
        });

        let path = dot_key_to_json_path("speech.recognition-confidence-threshold").unwrap();
        let value = match &path {
            SettingsJsonPath::TopLevel { field } => json.get(*field),
            SettingsJsonPath::Nested { section, field } => {
                json.get(*section).and_then(|s| s.get(*field))
            }
        };
        assert_eq!(value.unwrap().as_f64().unwrap(), 0.5);

        let path = dot_key_to_json_path("speech.session-timeout").unwrap();
        let value = match &path {
            SettingsJsonPath::TopLevel { field } => json.get(*field),
            SettingsJsonPath::Nested { section, field } => {
                json.get(*section).and_then(|s| s.get(*field))
            }
        };
        assert_eq!(value.unwrap().as_u64().unwrap(), 30);
    }

    #[test]
    fn set_top_level_into_json() {
        let mut json: serde_json::Value = serde_json::json!({
            "version": 2
        });

        let path = dot_key_to_json_path("speech.recognition-confidence-threshold").unwrap();
        let json_value = serde_json::Value::from(0.7_f64);

        match &path {
            SettingsJsonPath::TopLevel { field } => {
                if let Some(obj) = json.as_object_mut() {
                    obj.insert(field.to_string(), json_value);
                }
            }
            SettingsJsonPath::Nested { .. } => panic!("expected TopLevel"),
        }

        assert_eq!(
            json.get("speech_recognition_confidence_threshold")
                .unwrap()
                .as_f64()
                .unwrap(),
            0.7
        );
    }

    fn test_paths(config_dir: &std::path::Path) -> AppPaths {
        let root = config_dir.parent().unwrap();
        AppPaths {
            root: root.to_path_buf(),
            config: config_dir.to_path_buf(),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: kiki_core::paths::AppMode::Dev,
        }
    }

    #[test]
    fn get_rejects_non_object_root() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        let settings_path = config_dir.join("settings.json");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(&settings_path, "[1, 2, 3]").unwrap();

        let paths = test_paths(&config_dir);
        let err = settings_get_value(&paths, "audio.input-volume").unwrap_err();
        assert!(matches!(
            err,
            CliError::SettingsRootNotObject { path } if path == settings_path
        ));
    }

    #[test]
    fn set_rejects_non_object_root() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        let settings_path = config_dir.join("settings.json");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(&settings_path, "\"just a string\"").unwrap();

        let paths = test_paths(&config_dir);
        let err = settings_set_value(&paths, "audio.input-volume", "0.5").unwrap_err();
        assert!(matches!(
            err,
            CliError::SettingsRootNotObject { path } if path == settings_path
        ));
    }

    #[test]
    fn get_rejects_non_object_section() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        let settings_path = config_dir.join("settings.json");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(&settings_path, r#"{"audio": "oops"}"#).unwrap();

        let paths = test_paths(&config_dir);
        let err = settings_get_value(&paths, "audio.input-volume").unwrap_err();
        assert!(matches!(
            err,
            CliError::SettingsSectionNotObject { path, section }
                if path == settings_path && section == "audio"
        ));
    }

    #[test]
    fn set_rejects_non_object_section() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        let settings_path = config_dir.join("settings.json");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(&settings_path, r#"{"audio": "oops"}"#).unwrap();

        let paths = test_paths(&config_dir);
        let err = settings_set_value(&paths, "audio.input-volume", "0.5").unwrap_err();
        assert!(matches!(
            err,
            CliError::SettingsSectionNotObject { path, section }
                if path == settings_path && section == "audio"
        ));
    }

    #[test]
    fn get_returns_none_for_missing_section() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(config_dir.join("settings.json"), r#"{"version": 2}"#).unwrap();

        let paths = test_paths(&config_dir);
        let value = settings_get_value(&paths, "audio.input-volume").unwrap();
        assert_eq!(value, None);
    }

    #[test]
    fn config_list_continues_on_section_error() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(
            config_dir.join("settings.json"),
            r#"{"audio": "oops", "dcs": {}}"#,
        )
        .unwrap();

        let paths = test_paths(&config_dir);
        // Should not fail — section errors are gracefully degraded
        assert!(config_list(&paths).is_ok());
    }

    #[test]
    fn get_works_with_valid_object_root() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(
            config_dir.join("settings.json"),
            r#"{"audio": {"input_volume": 0.8}}"#,
        )
        .unwrap();

        let paths = test_paths(&config_dir);
        let value = settings_get_value(&paths, "audio.input-volume").unwrap();
        assert_eq!(value, Some("0.8".to_string()));
    }

    #[test]
    fn set_works_with_valid_object_root() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(
            config_dir.join("settings.json"),
            r#"{"version": 2, "audio": {}}"#,
        )
        .unwrap();

        let paths = test_paths(&config_dir);
        settings_set_value(&paths, "audio.input-volume", "0.5").unwrap();

        let content = fs::read_to_string(config_dir.join("settings.json")).unwrap();
        let json: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert_eq!(json["audio"]["input_volume"], 0.5);
    }

    #[test]
    fn config_list_rejects_non_object_root() {
        let tmp = tempfile::tempdir().unwrap();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(config_dir.join("settings.json"), "null").unwrap();

        let paths = test_paths(&config_dir);
        let err = config_list(&paths).unwrap_err();
        assert!(matches!(err, CliError::SettingsRootNotObject { .. }));
    }
}
