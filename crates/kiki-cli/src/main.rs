mod core_client;
mod error;
mod flight_notes;
mod gauge;
mod http_client;
mod standalone;
mod tool;
mod vaicom;

use clap::{Parser, Subcommand};
use gauge::GaugeAction;
use http_client::CoreClient;
use kiki_core::bootstrap::resolve_network_config;
use kiki_core::config_registry::NetworkConfig;
use standalone::ConfigAction;
use std::path::PathBuf;
use vaicom::VaicomAction;

/// Load the IPC auth token from the env var or token file, matching the same
/// resolution order used by the Core and rio.
fn load_ipc_token() -> Option<String> {
    // Prefer explicit env var
    if let Ok(t) = std::env::var(kiki_core::ipc_token::ENV_VAR_NAME) {
        let trimmed = t.trim().to_string();
        if !trimmed.is_empty() {
            return Some(trimmed);
        }
    }
    // Fall back to file written by Core at startup
    if let Ok(paths) = kiki_core::paths::AppPaths::resolve() {
        if let Ok(token) = kiki_core::ipc_token::read_token_file(&paths.root) {
            if !token.is_empty() {
                return Some(token);
            }
        }
    }
    None
}

fn parse_cli_host(s: &str) -> Result<String, String> {
    if s.contains(':') {
        return Err("IPv6 addresses are not supported; use an IPv4 address".into());
    }
    Ok(s.to_string())
}

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Core client host (defaults to CORE_BIND_ADDR; 0.0.0.0 maps to 127.0.0.1).
    /// Authenticated requests can now reach a configured LAN address even with
    /// --port. Use --host 127.0.0.1 to pin scripts to loopback.
    #[arg(long, global = true, value_parser = parse_cli_host)]
    host: Option<String>,
    /// Core client port (CORE_HTTP_PORT from process environment, then app-data
    /// .env, then 7201). Invalid configured ports fall back to 7201.
    #[arg(long, global = true)]
    port: Option<u16>,

    #[command(subcommand)]
    command: Option<Commands>,
}

/// Fill missing client options from a single snapshot (ADR-016).
fn core_client(
    host: Option<&str>,
    port: Option<u16>,
    resolve: impl FnOnce() -> NetworkConfig,
) -> CoreClient {
    if let (Some(host), Some(port)) = (host, port) {
        return CoreClient::new(host, port);
    }
    let network = resolve();
    CoreClient::new(
        host.unwrap_or_else(|| network.dial_host()),
        port.unwrap_or(network.http_port),
    )
}

#[derive(Subcommand, Debug)]
enum Commands {
    // ── Standalone (no running Core needed) ──────────────────────────
    /// Run system diagnostics against the configured Core, ignoring --host and --port
    Doctor,
    /// Record DCS-BIOS UDP multicast traffic to JSON
    Trace {
        /// Output JSON file path
        #[arg(long, value_name = "FILE", required = true)]
        out: PathBuf,
        /// Begin recording
        #[arg(long, default_value_t = false)]
        start: bool,
        /// Stop after N seconds
        #[arg(long, value_name = "SECONDS")]
        duration_secs: Option<u64>,
    },
    /// Replay a captured DCS-BIOS JSON trace
    Replay {
        /// JSON file path to replay
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
    /// Manage configuration (get/set/list)
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// Provision and transfer retained Integration flight notes
    FlightNotes {
        #[arg(long)]
        dir: Option<PathBuf>,
        #[command(subcommand)]
        action: flight_notes::Action,
    },
    /// VAICOM integration commands (direct UDP)
    Vaicom {
        #[command(subcommand)]
        action: VaicomAction,
    },
    /// Gauge observation commands (direct UDP)
    Gauge {
        /// Aircraft canonical ID (e.g., f-14)
        #[arg(long)]
        aircraft: String,
        #[command(subcommand)]
        action: GaugeAction,
    },

    /// List or invoke tools on the running Core
    Tool {
        #[command(subcommand)]
        action: tool::ToolAction,
    },

    // ── Core-client (require running Core at --host/--port) ─────────
    /// Show unified DCS state from running Core (hits GET /v1/state)
    Status {
        /// Output raw JSON instead of formatted table
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// List available comm recipients from Core
    Recipients {
        /// Filter by category (e.g., ATC, Tanker, AWACS)
        #[arg(long)]
        category: Option<String>,
        /// Output raw JSON instead of formatted table
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// List available comm intents
    Intents {
        /// Filter intents by recipient callsign (shows intents for that recipient's category)
        #[arg(long)]
        recipient: Option<String>,
        /// Output raw JSON instead of formatted table
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Show radio frequencies from Core
    Radio {
        /// Output raw JSON instead of formatted table
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Send a comm intent via Core
    Send {
        /// Intent ID (e.g. COMMS.GROUND_POWER_ON)
        intent_id: String,
        /// Optional recipient callsign
        #[arg(long)]
        recipient: Option<String>,
    },
    /// Show recent comm transcript from Core
    Transcript {
        /// Filter by category: ingame, agent, all (default: all)
        #[arg(long, default_value = "all")]
        category: String,
        /// Output raw JSON instead of formatted table
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Show mission briefing from Core
    Briefing {
        /// Output raw JSON instead of formatted table
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Stream live telemetry from Core via SSE
    Monitor,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    kiki_core::logging::init_logging();

    let args = Args::parse();

    // `main` does not eagerly resolve `NetworkConfig` before dispatch;
    // each branch takes at most one resolve
    // (docs/adr/network-configuration-resolution.md):
    //   - Standalone subcommands (Doctor/Trace/Replay/Config/Vaicom):
    //     `main` performs no resolve. Handlers that need to probe a
    //     running Core (Doctor, some Vaicom actions) resolve themselves
    //     via `resolve_core_network_for_cli`; Trace/Replay/Config do
    //     not resolve at all. Eager resolution here would emit a
    //     spurious AppPaths-fallback warn on the Trace/Replay/Config
    //     paths that never consume a snapshot.
    //   - No subcommand: one resolve, threaded directly into
    //     `runtime::run` so every subsystem below observes the same
    //     snapshot.
    //   - Core-client subcommands: resolve only if either option is missing.
    let result: anyhow::Result<()> = match args.command {
        Some(Commands::Doctor) => {
            standalone::run_doctor();
            Ok(())
        }
        Some(Commands::Trace {
            out,
            start,
            duration_secs,
        }) => standalone::run_trace(out, start, duration_secs)
            .await
            .map_err(Into::into),
        Some(Commands::Replay { file }) => standalone::run_replay(file).map_err(Into::into),
        Some(Commands::Config { action }) => standalone::run_config(action).map_err(Into::into),
        Some(Commands::FlightNotes { dir, action }) => {
            flight_notes::run(dir, action).map_err(Into::into)
        }
        Some(Commands::Vaicom { action }) => vaicom::run_vaicom(action).await.map_err(Into::into),
        Some(Commands::Gauge { aircraft, action }) => gauge::run_gauge(&aircraft, action)
            .await
            .map_err(Into::into),

        None => {
            if let Err(error) = kiki_runtime::runtime::run(resolve_network_config()).await {
                // Dropping Tokio can wait indefinitely for a task that missed
                // the Core shutdown deadline.
                eprintln!("Error: {error}");
                std::process::exit(1);
            }
            Ok(())
        }

        Some(core_cmd) => {
            let client = core_client(args.host.as_deref(), args.port, resolve_network_config)
                .with_token(load_ipc_token());
            match core_cmd {
                Commands::Tool { action } => tool::run(&client, action),
                Commands::Status { json } => {
                    core_client::run_status(&client, json).map_err(Into::into)
                }
                Commands::Recipients { category, json } => {
                    core_client::run_recipients(&client, category.as_deref(), json)
                        .map_err(Into::into)
                }
                Commands::Intents { recipient, json } => {
                    core_client::run_intents(&client, recipient.as_deref(), json)
                        .map_err(Into::into)
                }
                Commands::Radio { json } => {
                    core_client::run_radio(&client, json).map_err(Into::into)
                }
                Commands::Send {
                    intent_id,
                    recipient,
                } => core_client::run_send(&client, &intent_id, recipient.as_deref())
                    .map_err(Into::into),
                Commands::Transcript { category, json } => {
                    core_client::run_transcript(&client, &category, json).map_err(Into::into)
                }
                Commands::Briefing { json } => {
                    core_client::run_briefing(&client, json).map_err(Into::into)
                }
                Commands::Monitor => core_client::run_monitor(&client).map_err(Into::into),
                // Standalone variants are matched in the outer arms above;
                // reaching here would mean the outer match regressed.
                Commands::Doctor
                | Commands::Trace { .. }
                | Commands::Replay { .. }
                | Commands::Config { .. }
                | Commands::FlightNotes { .. }
                | Commands::Vaicom { .. }
                | Commands::Gauge { .. } => {
                    unreachable!("standalone commands are dispatched in the outer match")
                }
            }
        }
    };

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use kiki_test_util::env::EnvVarGuard;

    #[test]
    fn parse_no_subcommand_leaves_address_unset() {
        let args = Args::try_parse_from(["app"]).unwrap();
        assert!(args.command.is_none());
        assert_eq!(args.host, None);
        assert_eq!(args.port, None);
    }

    #[test]
    #[serial_test::serial]
    fn parse_omitted_port_ignores_env_at_arg_layer() {
        // Asserts the load-bearing negative: even with `CORE_HTTP_PORT`
        // set in the process env, clap does NOT populate `args.port` at
        // parse time. This is exactly what makes the CLI tolerant of a
        // malformed `CORE_HTTP_PORT` — arg parsing stays clean and the
        // registry (not clap) is responsible for warn-and-fall-back.
        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "9101");
        let args = Args::try_parse_from(["app", "status"]).unwrap();
        assert_eq!(args.host, None);
        assert_eq!(args.port, None);
    }

    #[test]
    #[serial_test::serial]
    fn parse_omitted_port_survives_malformed_env() {
        // Regression: with the previous `env = "CORE_HTTP_PORT"` binding,
        // a non-integer value here would have made `try_parse_from` fail
        // and blocked even standalone commands like `doctor`. Now parsing
        // succeeds and `args.port` is `None`; the registry later resolves
        // to the default 7201 with a `log::warn!`.
        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "not-a-port");
        let args = Args::try_parse_from(["app", "doctor"]).unwrap();
        assert_eq!(args.port, None);
    }

    #[test]
    fn parse_explicit_port_sets_some() {
        let args = Args::try_parse_from(["app", "--port", "9200", "status"]).unwrap();
        assert_eq!(args.host, None);
        assert_eq!(args.port, Some(9200));
    }

    #[test]
    #[serial_test::serial]
    fn parse_explicit_port_flag_overrides_env() {
        // With the clap env binding removed, precedence becomes:
        // explicit `--port` (`Some`) wins over the resolver's reading of
        // `CORE_HTTP_PORT` even when resolving the host.
        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "9101");
        let args = Args::try_parse_from(["app", "--port", "9200", "status"]).unwrap();
        assert_eq!(args.port, Some(9200));
    }

    #[test]
    fn parse_global_host_port() {
        let args = Args::try_parse_from(["app", "--host", "10.0.0.1", "--port", "9999", "status"])
            .unwrap();
        assert_eq!(args.host.as_deref(), Some("10.0.0.1"));
        assert_eq!(args.port, Some(9999));
        let client = core_client(args.host.as_deref(), args.port, || {
            panic!("unexpected resolve")
        });
        assert_eq!(client.base_url(), "http://10.0.0.1:9999");
    }

    #[test]
    fn client_defaults_follow_the_configured_dial_host() {
        for (bind, expected) in [
            ("0.0.0.0", "127.0.0.1"),
            ("127.0.0.2", "127.0.0.2"),
            ("192.168.1.50", "192.168.1.50"),
        ] {
            let resolve = || NetworkConfig {
                bind_host: bind.into(),
                http_port: 9101,
                ..NetworkConfig::default()
            };
            let client = core_client(None, None, resolve);
            assert_eq!(client.base_url(), format!("http://{expected}:9101"));
            let client = core_client(None, Some(9200), resolve);
            assert_eq!(client.base_url(), format!("http://{expected}:9200"));
        }
    }

    #[test]
    fn parse_host_rejects_ipv6() {
        let err = Args::try_parse_from(["app", "--host", "::1", "status"]).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("IPv6"),
            "expected IPv6 rejection message, got: {msg}"
        );
    }

    #[test]
    #[serial_test::serial]
    fn resolver_picks_up_core_http_port_env() {
        // The resolver is what reads `CORE_HTTP_PORT` now (not clap).
        // It delegates to `NetworkConfig::from_env`, which walks
        // process-env → app-data `.env` → registered default.
        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "9101");
        let args = Args::try_parse_from(["app", "status", "--host", "127.0.0.1"]).unwrap();
        let _bind = EnvVarGuard::set("CORE_BIND_ADDR", "192.168.1.50");
        let client = core_client(args.host.as_deref(), args.port, resolve_network_config);
        assert_eq!(client.base_url(), "http://127.0.0.1:9101");
    }

    #[test]
    #[serial_test::serial]
    fn resolver_falls_back_to_default_on_malformed_env() {
        // Pins the tolerance that lets `doctor` keep running even with
        // a bad `CORE_HTTP_PORT` set. The registry warns and falls back.
        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "not-a-port");
        let client = core_client(Some("127.0.0.1"), None, resolve_network_config);
        assert_eq!(client.base_url(), "http://127.0.0.1:7201");
    }

    #[test]
    fn parse_status() {
        let args = Args::try_parse_from(["app", "status"]).unwrap();
        match args.command {
            Some(Commands::Status { json }) => assert!(!json),
            other => panic!("Expected Status, got {:?}", other),
        }
    }

    #[test]
    fn parse_status_json() {
        let args = Args::try_parse_from(["app", "status", "--json"]).unwrap();
        match args.command {
            Some(Commands::Status { json }) => assert!(json),
            other => panic!("Expected Status --json, got {:?}", other),
        }
    }

    #[test]
    fn parse_recipients_with_category() {
        let args =
            Args::try_parse_from(["app", "recipients", "--category", "ATC", "--json"]).unwrap();
        match args.command {
            Some(Commands::Recipients { category, json }) => {
                assert_eq!(category.as_deref(), Some("ATC"));
                assert!(json);
            }
            other => panic!("Expected Recipients, got {:?}", other),
        }
    }

    #[test]
    fn parse_intents_with_recipient() {
        let args = Args::try_parse_from(["app", "intents", "--recipient", "Texaco"]).unwrap();
        match args.command {
            Some(Commands::Intents { recipient, json }) => {
                assert_eq!(recipient.as_deref(), Some("Texaco"));
                assert!(!json);
            }
            other => panic!("Expected Intents, got {:?}", other),
        }
    }

    #[test]
    fn parse_radio() {
        let args = Args::try_parse_from(["app", "radio"]).unwrap();
        assert!(matches!(
            args.command,
            Some(Commands::Radio { json: false })
        ));
    }

    #[test]
    fn parse_send_with_recipient() {
        let args = Args::try_parse_from([
            "app",
            "send",
            "COMMS.INBOUND",
            "--recipient",
            "Batumi Tower",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Send {
                intent_id,
                recipient,
            }) => {
                assert_eq!(intent_id, "COMMS.INBOUND");
                assert_eq!(recipient.as_deref(), Some("Batumi Tower"));
            }
            other => panic!("Expected Send, got {:?}", other),
        }
    }

    #[test]
    fn parse_send_without_recipient() {
        let args = Args::try_parse_from(["app", "send", "COMMS.GROUND_POWER_ON"]).unwrap();
        match args.command {
            Some(Commands::Send {
                intent_id,
                recipient,
            }) => {
                assert_eq!(intent_id, "COMMS.GROUND_POWER_ON");
                assert!(recipient.is_none());
            }
            other => panic!("Expected Send, got {:?}", other),
        }
    }

    #[test]
    fn parse_transcript_default_category() {
        let args = Args::try_parse_from(["app", "transcript"]).unwrap();
        match args.command {
            Some(Commands::Transcript { category, json }) => {
                assert_eq!(category, "all");
                assert!(!json);
            }
            other => panic!("Expected Transcript, got {:?}", other),
        }
    }

    #[test]
    fn parse_transcript_ingame_category() {
        let args = Args::try_parse_from(["app", "transcript", "--category", "ingame"]).unwrap();
        match args.command {
            Some(Commands::Transcript { category, .. }) => {
                assert_eq!(category, "ingame");
            }
            other => panic!("Expected Transcript, got {:?}", other),
        }
    }

    #[test]
    fn parse_briefing() {
        let args = Args::try_parse_from(["app", "briefing"]).unwrap();
        assert!(matches!(
            args.command,
            Some(Commands::Briefing { json: false })
        ));
    }

    #[test]
    fn parse_tool_commands() {
        let list = Args::try_parse_from(["app", "tool", "list"]).unwrap();
        assert!(matches!(
            list.command,
            Some(Commands::Tool {
                action: tool::ToolAction::List
            })
        ));
        let call = Args::try_parse_from([
            "app",
            "tool",
            "call",
            "execute_checklist",
            "--args",
            r#"{"action":"start"}"#,
        ])
        .unwrap();
        match call.command {
            Some(Commands::Tool {
                action: tool::ToolAction::Call { name, args },
            }) => {
                assert_eq!(name, "execute_checklist");
                assert_eq!(args, r#"{"action":"start"}"#);
            }
            other => panic!("expected tool call, got {other:?}"),
        }
    }

    #[test]
    fn parse_monitor() {
        let args = Args::try_parse_from(["app", "monitor"]).unwrap();
        assert!(matches!(args.command, Some(Commands::Monitor)));
    }

    #[test]
    fn parse_doctor() {
        let args = Args::try_parse_from(["app", "doctor"]).unwrap();
        assert!(matches!(args.command, Some(Commands::Doctor)));
    }

    #[test]
    fn parse_trace() {
        let args = Args::try_parse_from(["app", "trace", "--out", "dump.json", "--start"]).unwrap();
        match args.command {
            Some(Commands::Trace {
                out,
                start,
                duration_secs,
            }) => {
                assert_eq!(out, PathBuf::from("dump.json"));
                assert!(start);
                assert!(duration_secs.is_none());
            }
            other => panic!("Expected Trace, got {:?}", other),
        }
    }

    #[test]
    fn parse_replay() {
        let args = Args::try_parse_from(["app", "replay", "capture.json"]).unwrap();
        match args.command {
            Some(Commands::Replay { file }) => {
                assert_eq!(file, PathBuf::from("capture.json"));
            }
            other => panic!("Expected Replay, got {:?}", other),
        }
    }

    #[test]
    fn vaicom_flag_rejected() {
        let result = Args::try_parse_from(["app", "--vaicom"]);
        assert!(result.is_err());
    }

    #[test]
    fn retired_memory_command_is_unknown() {
        let err =
            Args::try_parse_from(["app", "memory", "--config", "old.json", "status"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidSubcommand);
    }

    #[test]
    fn unknown_subcommand_rejected() {
        let result = Args::try_parse_from(["app", "nonexistent"]);
        assert!(result.is_err());
    }

    #[test]
    fn parse_gauge_listen_defaults() {
        let args = Args::try_parse_from(["app", "gauge", "--aircraft", "f-14", "listen"]).unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                match action {
                    gauge::GaugeAction::Listen { ids, json } => {
                        assert!(ids.is_none());
                        assert!(!json);
                    }
                    other => panic!("Expected Listen, got {:?}", other),
                }
            }
            other => panic!("Expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_listen_with_ids_and_json() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "listen",
            "--ids",
            "PLT_AIRSPEED_NEEDLE,PLT_ENGINE_RPM_L",
            "--json",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { action, .. }) => match action {
                gauge::GaugeAction::Listen { ids, json } => {
                    let ids = ids.unwrap();
                    assert_eq!(ids, vec!["PLT_AIRSPEED_NEEDLE", "PLT_ENGINE_RPM_L"]);
                    assert!(json);
                }
                other => panic!("Expected Listen, got {:?}", other),
            },
            other => panic!("Expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_watch_single() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "watch",
            "PLT_AIRSPEED_NEEDLE",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { action, .. }) => match action {
                gauge::GaugeAction::Watch {
                    control_id,
                    all,
                    json,
                } => {
                    assert_eq!(control_id, Some("PLT_AIRSPEED_NEEDLE".to_string()));
                    assert!(!all);
                    assert!(!json);
                }
                other => panic!("Expected Watch, got {:?}", other),
            },
            other => panic!("Expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_watch_all() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "watch",
            "--all",
            "--json",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { action, .. }) => match action {
                gauge::GaugeAction::Watch {
                    control_id,
                    all,
                    json,
                } => {
                    assert!(control_id.is_none());
                    assert!(all);
                    assert!(json);
                }
                other => panic!("Expected Watch, got {:?}", other),
            },
            other => panic!("Expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_discover() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "discover",
            "--threshold",
            "2.5",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { action, .. }) => match action {
                gauge::GaugeAction::Discover { threshold } => {
                    assert_eq!(threshold, Some(2.5));
                }
                other => panic!("Expected Discover, got {:?}", other),
            },
            other => panic!("Expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_snapshot() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "snapshot",
            "--out",
            "snap.json",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { action, .. }) => match action {
                gauge::GaugeAction::Snapshot { out } => {
                    assert_eq!(out, Some(std::path::PathBuf::from("snap.json")));
                }
                other => panic!("Expected Snapshot, got {:?}", other),
            },
            other => panic!("Expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_snapshot_no_out() {
        let args =
            Args::try_parse_from(["app", "gauge", "--aircraft", "f-14", "snapshot"]).unwrap();
        match args.command {
            Some(Commands::Gauge { action, .. }) => match action {
                gauge::GaugeAction::Snapshot { out } => {
                    assert!(out.is_none());
                }
                other => panic!("Expected Snapshot, got {:?}", other),
            },
            other => panic!("Expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_set() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "set",
            "PLT_AIRSPEED_NEEDLE",
            "0.25",
            "200",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                match action {
                    gauge::GaugeAction::Set {
                        control_id,
                        normalized,
                        indicated,
                    } => {
                        assert_eq!(control_id, "PLT_AIRSPEED_NEEDLE");
                        assert!((normalized - 0.25).abs() < 0.001);
                        assert!((indicated - 200.0).abs() < 0.01);
                    }
                    other => panic!("expected Set, got {:?}", other),
                }
            }
            other => panic!("expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_remove() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "remove",
            "PLT_AIRSPEED_NEEDLE",
            "0.25",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                match action {
                    gauge::GaugeAction::Remove {
                        control_id,
                        normalized,
                    } => {
                        assert_eq!(control_id, "PLT_AIRSPEED_NEEDLE");
                        assert!((normalized - 0.25).abs() < 0.001);
                    }
                    other => panic!("expected Remove, got {:?}", other),
                }
            }
            other => panic!("expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_inverse() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "inverse",
            "PLT_AIRSPEED_NEEDLE",
            "300",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                match action {
                    gauge::GaugeAction::Inverse {
                        control_id,
                        indicated,
                    } => {
                        assert_eq!(control_id, "PLT_AIRSPEED_NEEDLE");
                        assert!((indicated - 300.0).abs() < 0.01);
                    }
                    other => panic!("expected Inverse, got {:?}", other),
                }
            }
            other => panic!("expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_export_with_out() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "export",
            "--out",
            "output.json",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                match action {
                    gauge::GaugeAction::Export { out } => {
                        assert_eq!(out, Some(PathBuf::from("output.json")));
                    }
                    other => panic!("expected Export, got {:?}", other),
                }
            }
            other => panic!("expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_export_no_out() {
        let args = Args::try_parse_from(["app", "gauge", "--aircraft", "f-14", "export"]).unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                match action {
                    gauge::GaugeAction::Export { out } => {
                        assert!(out.is_none());
                    }
                    other => panic!("expected Export, got {:?}", other),
                }
            }
            other => panic!("expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_diff() {
        let args = Args::try_parse_from([
            "app",
            "gauge",
            "--aircraft",
            "f-14",
            "diff",
            "other-luts.json",
        ])
        .unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                match action {
                    gauge::GaugeAction::Diff { file } => {
                        assert_eq!(file, PathBuf::from("other-luts.json"));
                    }
                    other => panic!("expected Diff, got {:?}", other),
                }
            }
            other => panic!("expected Gauge, got {:?}", other),
        }
    }

    #[test]
    fn parse_gauge_reload() {
        let args = Args::try_parse_from(["app", "gauge", "--aircraft", "f-14", "reload"]).unwrap();
        match args.command {
            Some(Commands::Gauge { aircraft, action }) => {
                assert_eq!(aircraft, "f-14");
                assert!(matches!(action, gauge::GaugeAction::Reload));
            }
            other => panic!("expected Gauge, got {:?}", other),
        }
    }
}
