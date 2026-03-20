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
    /// Core HTTP server port
    #[arg(long, global = true, default_value_t = 7201)]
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

    #[test]
    fn parse_no_subcommand_defaults() {
        let args = Args::try_parse_from(["app"]).unwrap();
        assert!(args.command.is_none());
        assert_eq!(args.host, "127.0.0.1");
        assert_eq!(args.port, 7201);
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
