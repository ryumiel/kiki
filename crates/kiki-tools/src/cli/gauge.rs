use clap::Subcommand;
use std::path::PathBuf;

use kiki_tools::error::CliError;

#[derive(Subcommand, Debug)]
pub enum GaugeAction {
    /// Stream live gauge readings to stdout
    Listen {
        /// Comma-separated control IDs to filter (default: all gauge LUT controls)
        #[arg(long, value_delimiter = ',')]
        ids: Option<Vec<String>>,
        /// Output as JSON (one object per line)
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Watch a specific gauge control (or --all)
    Watch {
        /// Control ID to watch
        #[arg(required_unless_present = "all")]
        control_id: Option<String>,
        /// Watch all gauge LUT controls
        #[arg(long, conflicts_with = "control_id")]
        all: bool,
        /// Output as JSON (one object per line)
        #[arg(long, default_value_t = false)]
        json: bool,
    },
    /// Discover actively changing integer controls for aircraft bring-up
    Discover {
        /// Minimum normalized change (percent) to display (default: 1.0)
        #[arg(long)]
        threshold: Option<f32>,
    },
    /// Capture a single frame of all gauge readings
    Snapshot {
        /// Output JSON file path (stdout if omitted)
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
}

pub async fn run_gauge(aircraft: &str, action: GaugeAction) -> Result<(), CliError> {
    match action {
        GaugeAction::Listen { ids, json } => run_listen(aircraft, ids, json).await,
        GaugeAction::Watch {
            control_id,
            all,
            json,
        } => run_watch(aircraft, control_id, all, json).await,
        GaugeAction::Discover { threshold } => run_discover(aircraft, threshold).await,
        GaugeAction::Snapshot { out } => run_snapshot(aircraft, out).await,
    }
}

async fn run_listen(
    _aircraft: &str,
    _ids: Option<Vec<String>>,
    _json: bool,
) -> Result<(), CliError> {
    todo!("Task 5")
}

async fn run_watch(
    _aircraft: &str,
    _control_id: Option<String>,
    _all: bool,
    _json: bool,
) -> Result<(), CliError> {
    todo!("Task 5")
}

async fn run_discover(_aircraft: &str, _threshold: Option<f32>) -> Result<(), CliError> {
    todo!("Task 6")
}

async fn run_snapshot(_aircraft: &str, _out: Option<PathBuf>) -> Result<(), CliError> {
    todo!("Task 7")
}
