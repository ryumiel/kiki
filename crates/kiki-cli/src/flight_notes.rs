use clap::Subcommand;
use kiki_runtime::application::integration::flight_note_store::FlightNoteStore;
use std::{io, path::PathBuf};

#[derive(Debug, Subcommand)]
pub enum Action {
    /// Provision a destination and print its ID. Writes stay disabled until import.
    Provision,
    /// Verify and stage a transfer addressed to this Integration profile.
    Import { file: PathBuf },
    /// Check retained counts, transfer receipt, and representative sortie results.
    Inspect,
    /// Enable the writer after checking the staged receipt.
    Activate { sha256: String },
    /// Retire this writer and export its records back to its source profile.
    ExportRollback { file: PathBuf },
}

pub fn run(dir: Option<PathBuf>, action: Action) -> io::Result<()> {
    let store = match dir {
        Some(dir) => FlightNoteStore::new(dir),
        None => FlightNoteStore::default_profile()?,
    };
    match action {
        Action::Provision => println!("{}", store.provision()?),
        Action::Import { file } => println!(
            "Transfer staged. Verified SHA-256 {}.",
            store.import(&file)?
        ),
        Action::Inspect => println!("{}", serde_json::to_string_pretty(&store.inspect()?)?),
        Action::Activate { sha256 } => {
            store.activate(&sha256)?;
            println!("Integration writer enabled.");
        }
        Action::ExportRollback { file } => {
            store.export_rollback(&file)?;
            println!("Integration writer retired. Reverse transfer exported.");
        }
    }
    Ok(())
}
