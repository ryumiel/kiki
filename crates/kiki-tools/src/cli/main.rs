mod core_client;
mod http_client;
mod standalone;
mod vaicom;

use clap::{Parser, Subcommand};
use http_client::CoreClient;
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

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Core HTTP server host
    #[arg(long, global = true, default_value = "127.0.0.1")]
    host: String,
    /// Core HTTP server port. When `CORE_HTTP_PORT` is set in the process
    /// env (e.g. propagated from the app-data `.env`), clap reads it at
    /// parse time and that value takes precedence over `default_value_t`.
    /// Explicit `--port` on the command line still wins.
    #[arg(long, global = true, default_value_t = 7201, env = "CORE_HTTP_PORT")]
    port: u16,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    // ── Standalone (no running Core needed) ──────────────────────────
    /// Run system diagnostics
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
    /// VAICOM integration commands (direct UDP)
    Vaicom {
        #[command(subcommand)]
        action: VaicomAction,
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
async fn main() {
    kiki_core::logging::init_logging();

    let args = Args::parse();
    let client = CoreClient::new(&args.host, args.port).with_token(load_ipc_token());

    let result: Result<(), Box<dyn std::error::Error>> = match args.command {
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
        Some(Commands::Vaicom { action }) => vaicom::run_vaicom(action).await.map_err(Into::into),

        Some(Commands::Status { json }) => {
            core_client::run_status(&client, json).map_err(Into::into)
        }
        Some(Commands::Recipients { category, json }) => {
            core_client::run_recipients(&client, category.as_deref(), json).map_err(Into::into)
        }
        Some(Commands::Intents { recipient, json }) => {
            core_client::run_intents(&client, recipient.as_deref(), json).map_err(Into::into)
        }
        Some(Commands::Radio { json }) => core_client::run_radio(&client, json).map_err(Into::into),
        Some(Commands::Send {
            intent_id,
            recipient,
        }) => core_client::run_send(&client, &intent_id, recipient.as_deref()).map_err(Into::into),
        Some(Commands::Transcript { category, json }) => {
            core_client::run_transcript(&client, &category, json).map_err(Into::into)
        }
        Some(Commands::Briefing { json }) => {
            core_client::run_briefing(&client, json).map_err(Into::into)
        }
        Some(Commands::Monitor) => core_client::run_monitor(&client).map_err(Into::into),

        None => kiki_runtime::runtime::run().await,
    };

    if let Err(e) = result {
        eprintln!("[Core] {}", e);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    /// RAII guard that saves/sets/clears a process env var and restores the
    /// prior state on drop. Mirrors the kiki-core `EnvVarGuard`; duplicated
    /// here because the core guard is private to its test module.
    struct EnvVarGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = std::env::var_os(key);
            // SAFETY: The only tests that use this guard are
            // `#[serial_test::serial]`, so no other test in this crate
            // can mutate the env concurrently.
            unsafe { std::env::set_var(key, value) };
            Self { key, previous }
        }

        fn unset(key: &'static str) -> Self {
            let previous = std::env::var_os(key);
            // SAFETY: same invariant as `EnvVarGuard::set`.
            unsafe { std::env::remove_var(key) };
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            // SAFETY: same invariant as `EnvVarGuard::set`.
            match &self.previous {
                Some(value) => unsafe { std::env::set_var(self.key, value) },
                None => unsafe { std::env::remove_var(self.key) },
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn parse_no_subcommand_defaults() {
        // Unset CORE_HTTP_PORT so the `env = "CORE_HTTP_PORT"` attribute on
        // `--port` does not see a leaked value (from an external shell or
        // another test) and override the 7201 default that we pin here.
        let _guard = EnvVarGuard::unset("CORE_HTTP_PORT");
        let args = Args::try_parse_from(["app"]).unwrap();
        assert!(args.command.is_none());
        assert_eq!(args.host, "127.0.0.1");
        assert_eq!(args.port, 7201);
    }

    #[test]
    #[serial_test::serial]
    fn parse_port_defaults_to_core_http_port_env() {
        // Pins the `env = "CORE_HTTP_PORT"` attribute on the `--port` arg:
        // when the process env has `CORE_HTTP_PORT` set and `--port` is not
        // passed on the command line, clap must read the env var instead of
        // falling back to `default_value_t = 7201`. Without this coverage,
        // a future refactor could silently drop the attribute and `kiki-cli`
        // would revert to dialing `7201` regardless of the operator's
        // override — exactly the drift issue #138 closes.
        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "9101");
        let args = Args::try_parse_from(["app", "status"]).unwrap();
        assert_eq!(args.port, 9101);
    }

    #[test]
    #[serial_test::serial]
    fn parse_explicit_port_flag_overrides_env() {
        // Command-line `--port` must still win over the env var — clap's
        // documented precedence is CLI > env > default. Guards against a
        // future change to the attribute set that accidentally inverts
        // the precedence.
        let _guard = EnvVarGuard::set("CORE_HTTP_PORT", "9101");
        let args = Args::try_parse_from(["app", "--port", "9200", "status"]).unwrap();
        assert_eq!(args.port, 9200);
    }

    #[test]
    fn parse_global_host_port() {
        let args = Args::try_parse_from(["app", "--host", "10.0.0.1", "--port", "9999", "status"])
            .unwrap();
        assert_eq!(args.host, "10.0.0.1");
        assert_eq!(args.port, 9999);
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
    fn unknown_subcommand_rejected() {
        let result = Args::try_parse_from(["app", "nonexistent"]);
        assert!(result.is_err());
    }
}
