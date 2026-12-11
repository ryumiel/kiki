use anyhow::Result;
use clap::{Subcommand, ValueEnum};
use kiki_memory::{Candidate, Config, Detail, Queue};
use std::path::PathBuf;

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Initialize a fresh repository scope with no legacy writer or queue.
    Init,
    /// Reserve this destination and print its forward transfer reservation.
    PrepareImport,
    /// Import a versioned export into an unused state_file.
    Import { file: PathBuf },
    /// Show queue state and an optional candidate.
    Status { id: Option<String> },
    /// List retained observations and their captured Git revisions.
    Observations,
    /// Queue a typed proposal for manual reconciliation.
    Submit {
        #[arg(long)]
        id: String,
        #[arg(long)]
        base: String,
        #[arg(long)]
        source: String,
        #[arg(long)]
        issue: String,
        #[arg(long, value_enum)]
        detail: ReplyDetail,
    },
    /// Requeue an unavailable candidate with its original ID and evidence.
    Retry { id: String },
    /// Settle at most one candidate using an explicit Git publication attempt.
    ReconcileOnce,
    /// Stop this queue and export it for a reverse custody transfer.
    Release {
        file: PathBuf,
        #[arg(long)]
        transfer_id: String,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ReplyDetail {
    Brief,
    Detailed,
}

pub async fn run(config: PathBuf, action: Action) -> Result<()> {
    let queue = Queue::new(Config::load(&config)?);
    match action {
        Action::Init => queue.initialize(),
        Action::PrepareImport => print_json(&queue.prepare_import()?),
        Action::Import { file } => queue.import(&file),
        Action::Status { id } => print_json(&queue.status(id.as_deref())?),
        Action::Observations => print_json(&queue.observations()?),
        Action::Submit {
            id,
            base,
            source,
            issue,
            detail,
        } => {
            queue.submit(Candidate {
                id,
                base,
                source,
                issue,
                detail: match detail {
                    ReplyDetail::Brief => Detail::Brief,
                    ReplyDetail::Detailed => Detail::Detailed,
                },
            })?;
            println!("Candidate recorded. Manual reconciliation required.");
            Ok(())
        }
        Action::Retry { id } => queue.retry(&id),
        Action::ReconcileOnce => print_json(&queue.reconcile_once().await?),
        Action::Release { file, transfer_id } => queue.release(&file, transfer_id),
    }
}

fn print_json(value: &impl serde::Serialize) -> Result<()> {
    println!("{}", serde_json::to_string(value)?);
    Ok(())
}
