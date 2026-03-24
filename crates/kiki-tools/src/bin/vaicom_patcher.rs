use clap::{Parser, Subcommand};
use kiki_tools::patcher::{
    detect_dcs_installation, detect_vaicom_source, is_dcs_running, PatchOperation, PatchStatus,
    PatcherConfig,
};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(name = "vaicom-patcher")]
#[command(about = "Apply or revert VAICOM Lua patches for kiki")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    #[arg(long, help = "DCS installation root path")]
    dcs_root: Option<PathBuf>,

    #[arg(long, help = "Saved Games DCS folder")]
    saved_games: Option<PathBuf>,

    #[arg(long, help = "VAICOM-Community repo path")]
    vaicom_source: Option<PathBuf>,

    #[arg(long, short, help = "Verbose output")]
    verbose: bool,

    #[arg(long, help = "Dry run (don't modify files)")]
    dry_run: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    Status,
    Apply,
    Revert,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let dcs = match cli.dcs_root.zip(cli.saved_games) {
        Some((root, saved)) => kiki_tools::patcher::DcsInstallation {
            root,
            saved_games: saved,
            version: kiki_tools::patcher::DcsVersion::OpenBeta,
        },
        None => match detect_dcs_installation() {
            Some(dcs) => dcs,
            None => {
                eprintln!("ERROR: Could not auto-detect DCS installation.");
                eprintln!("Use --dcs-root and --saved-games to specify paths.");
                return ExitCode::from(1);
            }
        },
    };

    let vaicom_source = cli.vaicom_source.or_else(detect_vaicom_source);
    let vaicom_source = match vaicom_source {
        Some(p) => p,
        None => {
            eprintln!("ERROR: Could not find VAICOM-Community repo.");
            eprintln!("Clone it from: https://github.com/VAICOM/VAICOM-Community");
            eprintln!("Or use --vaicom-source to specify the path.");
            return ExitCode::from(1);
        }
    };

    let config = PatcherConfig {
        dcs,
        vaicom_source,
        dry_run: cli.dry_run,
        verbose: cli.verbose,
    };

    if let Err(e) = config.validate() {
        eprintln!("ERROR: Configuration invalid: {}", e);
        return ExitCode::from(1);
    }

    if cli.verbose {
        println!("DCS Root: {:?}", config.dcs.root);
        println!("Saved Games: {:?}", config.dcs.saved_games);
        println!("VAICOM Source: {:?}", config.vaicom_source);
    }

    let op = PatchOperation::new(config);

    match cli.command {
        Commands::Status => {
            let report = op.status_report();
            match report.status {
                PatchStatus::Patched => {
                    println!("DCS is PATCHED with VAICOM Lua code.");
                    ExitCode::SUCCESS
                }
                PatchStatus::Vanilla => {
                    println!("DCS is VANILLA (not patched).");
                    ExitCode::SUCCESS
                }
                PatchStatus::Drifted => {
                    println!("DCS patch status is DRIFTED.");
                    print_status_details(&report);
                    ExitCode::from(1)
                }
                PatchStatus::Partial => {
                    println!("DCS patch status is PARTIAL.");
                    print_status_details(&report);
                    ExitCode::from(1)
                }
                PatchStatus::UnmanagedPatched => {
                    println!("DCS patch status is UNMANAGED_PATCHED.");
                    print_status_details(&report);
                    ExitCode::from(1)
                }
                PatchStatus::Preparing => {
                    println!("DCS patch status is PREPARING.");
                    print_status_details(&report);
                    ExitCode::from(1)
                }
                PatchStatus::Unknown => {
                    println!("DCS patch status is UNKNOWN.");
                    print_status_details(&report);
                    ExitCode::from(1)
                }
            }
        }
        Commands::Apply => {
            if is_dcs_running() {
                eprintln!("ERROR: DCS is running. Close DCS before patching.");
                return ExitCode::from(1);
            }

            println!("Applying VAICOM patches...");
            let results = op.apply();
            let mut success = true;

            for r in &results {
                if r.success {
                    println!("  [OK] {} - {}", r.file_name, r.message);
                } else {
                    println!("  [FAIL] {} - {}", r.file_name, r.message);
                    success = false;
                }
            }

            if success {
                println!("\nPatching complete. DCS is now patched.");
                ExitCode::SUCCESS
            } else {
                eprintln!("\nPatching completed with errors.");
                ExitCode::from(1)
            }
        }
        Commands::Revert => {
            if is_dcs_running() {
                eprintln!("ERROR: DCS is running. Close DCS before reverting.");
                return ExitCode::from(1);
            }

            println!("Reverting to vanilla DCS...");
            let results = op.revert();
            let mut success = true;

            for r in &results {
                if r.success {
                    println!("  [OK] {} - {}", r.file_name, r.message);
                } else {
                    println!("  [FAIL] {} - {}", r.file_name, r.message);
                    success = false;
                }
            }

            if success {
                println!("\nRevert complete. DCS is now vanilla.");
                ExitCode::SUCCESS
            } else {
                eprintln!("\nRevert completed with errors.");
                ExitCode::from(1)
            }
        }
    }
}

fn print_status_details(report: &kiki_tools::patcher::PatchStatusReport) {
    for file in &report.files {
        println!("  [{:?}] {} - {}", file.state, file.file_id, file.detail);
    }
}
