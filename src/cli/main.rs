mod core_client;
mod http_client;
mod standalone;
mod vaicom;

use clap::{Parser, Subcommand};
use http_client::CoreClient;
use standalone::ConfigAction;
use std::path::PathBuf;
use vaicom::VaicomAction;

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
    let args = Args::parse();
    let client = CoreClient::new(&args.host, args.port);

    let result: Result<(), String> = match args.command {
        Some(Commands::Doctor) => {
            standalone::run_doctor();
            Ok(())
        }
        Some(Commands::Trace {
            out,
            start,
            duration_secs,
        }) => standalone::run_trace(out, start, duration_secs).await,
        Some(Commands::Replay { file }) => standalone::run_replay(file),
        Some(Commands::Config { action }) => standalone::run_config(action),
        Some(Commands::Vaicom { action }) => vaicom::run_vaicom(action).await,

        Some(Commands::Status { json }) => core_client::run_status(&client, json),
        Some(Commands::Recipients { category, json }) => {
            core_client::run_recipients(&client, category.as_deref(), json)
        }
        Some(Commands::Intents { recipient, json }) => {
            core_client::run_intents(&client, recipient.as_deref(), json)
        }
        Some(Commands::Radio { json }) => core_client::run_radio(&client, json),
        Some(Commands::Send {
            intent_id,
            recipient,
        }) => core_client::run_send(&client, &intent_id, recipient.as_deref()),
        Some(Commands::Transcript { category, json }) => {
            core_client::run_transcript(&client, &category, json)
        }
        Some(Commands::Briefing { json }) => core_client::run_briefing(&client, json),
        Some(Commands::Monitor) => core_client::run_monitor(&client),

        None => naval_aviation_core::runtime::run()
            .await
            .map_err(|e| format!("{}", e)),
    };

    if let Err(e) = result {
        eprintln!("[Core] {}", e);
        std::process::exit(1);
    }
}

