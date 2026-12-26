use clap::Subcommand;
use kiki_core::config_registry::{
    all_keys, dot_key_to_env_var, find_key, validate_value, ConfigFile, NetworkConfig,
};
use kiki_core::dotenv;
use kiki_core::paths::AppPaths;
use kiki_dcs::dcs_bios::replay::{CapturedMessage, ReplayHarness};
use kiki_runtime::configuration::*;
#[cfg(test)]
use kiki_runtime::settings::get_settings_from;
use kiki_runtime::settings_accessor::{get_field, set_field};
use std::fs;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket as TokioUdpSocket;

use super::http_client::CoreClient;
use crate::error::CliError;

#[derive(Subcommand, Debug)]
pub enum ConfigAction {
    /// Get a config value
    Get {
        /// Config key in dot notation (e.g., xai.api-key)
        key: String,
    },
    /// Set a config value
    Set {
        /// Mutate only with exclusive offline ownership; never starts DCS.
        #[arg(long)]
        offline: bool,
        /// Config key in dot notation (e.g., xai.api-key)
        key: String,
        /// Value to set
        value: String,
    },
    /// List all configurable keys
    List,
}

pub fn run_doctor() {
    // Resolve the same `NetworkConfig` snapshot Core uses, so `doctor`
    // probes the exact bind host + ports an operator has configured
    // (including overrides in the app-data `.env`). Without this, an
    // operator who set `CORE_BIND_ADDR=0.0.0.0` plus a custom
    // `CORE_HTTP_PORT` would see `doctor` testing the wrong address and
    // the wrong port — the shape #138 closes for Rio.
    let network = resolve_core_network_for_cli();
    // `bind_host` is what we probe with `TcpListener::bind` (Core is not
    // running → port should be free), but `dial_host()` is what we use to
    // reach a running Core: wildcard `0.0.0.0` binds are not dialable, so
    // the HTTP client must target loopback instead.
    let dial_host = network.dial_host();

    println!("kiki doctor");
    println!("Port checks:");
    println!(
        "  tcp {}:{}: {}",
        network.bind_host,
        network.ws_port,
        check_tcp_port(&network.bind_host, network.ws_port)
    );
    println!(
        "  tcp {}:{}: {}",
        network.bind_host,
        network.http_port,
        check_tcp_port(&network.bind_host, network.http_port)
    );
    println!("  udp 33491: {}", check_udp_port(33491));
    println!("  udp 33492: {}", check_udp_port(33492));

    println!("VAICOM patch status: {}", check_vaicom_patch_status());
    println!("DCS-BIOS probe: {}", probe_dcs_bios());

    let client = CoreClient::new(dial_host, network.http_port);
    if client.is_core_running() {
        println!("Core health: ● running");
    } else {
        println!("Core health: ○ not running");
    }
}

pub fn run_config(action: ConfigAction) -> Result<(), CliError> {
    let paths = AppPaths::resolve().map_err(|source| CliError::AppPathsResolve { source })?;
    match action {
        ConfigAction::Get { key } => config_get(&paths, &key),
        ConfigAction::Set {
            key,
            value,
            offline,
        } => config_set(&paths, &key, &value, offline),
        ConfigAction::List => config_list(&paths),
    }
}

fn read_persisted_cli_settings(
    paths: &AppPaths,
) -> Result<(kiki_runtime::settings::Settings, bool), CliError> {
    read_persisted_settings(&paths.root).map_err(|error| match error.code.as_str() {
        "unsupported_settings" | "recovery_required" => {
            kiki_runtime::SettingsError::from(error).into()
        }
        _ => CliError::InvalidArgument {
            message: "persisted settings unavailable".into(),
        },
    })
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
        ConfigFile::Settings => {
            let (settings, defaults) = read_persisted_cli_settings(paths)?;
            if defaults {
                eprintln!("settings.json: defaults (not persisted)");
            }
            get_field(&settings, key)?
        }
    };

    match value {
        Some(v) => {
            let display = if config_key.secret {
                "(configured)".to_string()
            } else {
                v
            };
            println!("{}", display);
        }
        None => println!("(not set)"),
    }
    Ok(())
}

fn config_set(paths: &AppPaths, key: &str, value: &str, offline: bool) -> Result<(), CliError> {
    let config_key = find_key(key).ok_or_else(|| CliError::UnknownConfigKey {
        key: key.to_string(),
    })?;
    validate_value(key, value)?;

    if !offline {
        return Err(kiki_runtime::SettingsError::from(ConfigurationError{code:"unavailable: live configuration requires the Integration owner adapter; select --offline only when stopped".into()}).into());
    }
    let owner = ConfigurationOwner::open(&paths.root).map_err(kiki_runtime::SettingsError::from)?;
    let resource = if config_key.file == ConfigFile::Settings {
        ConfigurationResource::RuntimeSettings
    } else {
        ConfigurationResource::RuntimeEnvironment
    };
    let snapshot = owner
        .read(resource)
        .map_err(kiki_runtime::SettingsError::from)?;
    let result = if config_key.secret {
        owner.credential(key, snapshot.revision, Some(value))
    } else {
        let mut document = snapshot.document;
        match &mut document {
            ConfigurationDocument::RuntimeSettings(settings) => set_field(settings, key, value)?,
            ConfigurationDocument::RuntimeEnvironment(values) => {
                values.insert(key.into(), Some(value.into()));
            }
            _ => unreachable!(),
        }
        owner.update(ConfigurationUpdate {
            resource: snapshot.resource,
            expected_revision: snapshot.revision,
            document,
        })
    };
    if result.status == "committed" {
        let application = match result.application {
            ConfigurationApplication::Applied => "applied",
            ConfigurationApplication::RestartRequired => "restart_required",
            ConfigurationApplication::ApplyFailed => "apply_failed",
            ConfigurationApplication::NotApplicable => "not_applicable",
        };
        println!("Saved {key}; application: {application}");
    }
    if let Some(error) = result.error {
        return Err(kiki_runtime::SettingsError::from(error).into());
    }
    Ok(())
}

fn config_list(paths: &AppPaths) -> Result<(), CliError> {
    println!("{:<30} {:<8} {:<12} Value", "Key", "Type", "File");
    println!("{}", "-".repeat(80));

    let settings = read_persisted_cli_settings(paths);
    if matches!(&settings, Ok((_, true))) {
        eprintln!("settings.json: defaults (not persisted)");
    } else if let Err(error) = &settings {
        eprintln!("{error}");
    }

    for config_key in all_keys() {
        let value = match config_key.file {
            ConfigFile::Env => {
                if let Some(env_var) = dot_key_to_env_var(config_key.key) {
                    match dotenv::get_env_value(&paths.env_file(), env_var) {
                        Ok(v) => v,
                        Err(e) => {
                            eprintln!("warning: {}: {e}", config_key.key);
                            None
                        }
                    }
                } else {
                    None
                }
            }
            ConfigFile::Settings => match &settings {
                Ok((settings, _)) => get_field(settings, config_key.key)?,
                Err(_) => {
                    println!(
                        "{:<30} {:<8} {:<12} (unavailable)",
                        config_key.key,
                        config_key.spec.type_label(),
                        "settings.json"
                    );
                    continue;
                }
            },
        };

        let display_value = match value {
            Some(_) if config_key.secret => "(configured)".into(),
            Some(v) => v,
            None => "(not set)".to_string(),
        };

        let type_str = config_key.spec.type_label().to_string();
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

/// Resolve the Core `NetworkConfig` snapshot for a CLI command.
///
/// Thin delegator over `kiki_core::bootstrap::resolve_network_config`.
/// The canonical log::warn! on AppPaths failure is emitted by the bootstrap
/// helper; callers do not format their own message.
pub(super) fn resolve_core_network_for_cli() -> NetworkConfig {
    kiki_core::bootstrap::resolve_network_config()
}

fn check_tcp_port(host: &str, port: u16) -> String {
    match TcpListener::bind((host, port)) {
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
fn save_settings_to(
    settings: kiki_runtime::settings::Settings,
    path: &std::path::Path,
) -> Result<(), kiki_runtime::SettingsError> {
    let root = path.parent().unwrap().parent().unwrap();
    let owner = ConfigurationOwner::shared(root).map_err(kiki_runtime::SettingsError::from)?;
    let snapshot = owner
        .read(ConfigurationResource::RuntimeSettings)
        .map_err(kiki_runtime::SettingsError::from)?;
    let mut settings = settings;
    settings.version = 3;
    let result = owner.update(ConfigurationUpdate {
        resource: snapshot.resource,
        expected_revision: snapshot.revision,
        document: ConfigurationDocument::RuntimeSettings(Box::new(settings)),
    });
    result
        .error
        .map_or(Ok(()), |e| Err(kiki_runtime::SettingsError::from(e)))
}

#[cfg(test)]
#[path = "../tests/support/configuration.rs"]
mod configuration_test_fixture;

#[cfg(test)]
mod tests {
    use super::{configuration_test_fixture::storage_test_directory, *};

    fn test_paths(config_dir: &std::path::Path) -> AppPaths {
        let root = config_dir.parent().unwrap();
        AppPaths {
            root: root.to_path_buf(),
            config: config_dir.to_path_buf(),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("dcs-backups"),
            dcs_patcher: root.join("dcs-patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: kiki_core::paths::AppMode::Dev,
        }
    }

    #[test]
    fn get_returns_none_for_missing_file() {
        let tmp = storage_test_directory();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        // No settings.json exists — get_settings_from returns defaults
        let paths = test_paths(&config_dir);
        let settings = get_settings_from(&paths.settings_file()).unwrap();
        let value = get_field(&settings, "audio.input-device").unwrap();
        assert_eq!(value, None);
    }

    #[test]
    fn get_round_trip_via_typed_settings() {
        let tmp = storage_test_directory();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();

        let paths = test_paths(&config_dir);
        let settings_path = paths.settings_file();

        // Save with a specific volume, then reload via typed pipeline
        let mut settings = kiki_runtime::settings::Settings::default();
        settings.audio.input_volume = 0.8;
        save_settings_to(settings, &settings_path).unwrap();

        let loaded = get_settings_from(&settings_path).unwrap();
        let value = get_field(&loaded, "audio.input-volume").unwrap();
        assert_eq!(value, Some("0.8".to_string()));
    }

    #[test]
    fn set_round_trip_via_typed_settings() {
        let tmp = storage_test_directory();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();

        let paths = test_paths(&config_dir);
        let settings_path = paths.settings_file();

        // Start with defaults (no file)
        let mut settings = get_settings_from(&settings_path).unwrap();
        set_field(&mut settings, "audio.input-volume", "0.5").unwrap();
        save_settings_to(settings, &settings_path).unwrap();

        // Reload and verify
        let loaded = get_settings_from(&settings_path).unwrap();
        let value = get_field(&loaded, "audio.input-volume").unwrap();
        assert_eq!(value, Some("0.5".to_string()));
    }

    #[test]
    fn config_list_shows_unavailable_for_corrupt_settings() {
        let tmp = storage_test_directory();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        // Write invalid JSON that won't deserialize into Settings
        fs::write(config_dir.join("settings.json"), "null").unwrap();

        let paths = test_paths(&config_dir);
        assert!(config_list(&paths).is_ok());
    }

    #[test]
    fn get_settings_from_corrupt_file_returns_error() {
        let tmp = storage_test_directory();
        let config_dir = tmp.path().join("config");
        fs::create_dir_all(&config_dir).unwrap();
        fs::write(config_dir.join("settings.json"), "[1, 2, 3]").unwrap();

        let paths = test_paths(&config_dir);
        let result = get_settings_from(&paths.settings_file());
        assert!(result.is_err());
    }
}
