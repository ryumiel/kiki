use clap::{Parser, Subcommand};
use kiki_core::paths::AppPaths;
use kiki_tools::backup::{
    backup_f14_module, backup_saved_games, backup_scripts, detect_backup_state, list_backups,
    restore_scripts, BackupConfig, BackupState,
};
use kiki_tools::patcher::{detect_dcs_installation, DcsInstallation};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(name = "dcs-backup")]
#[command(about = "Backup and restore DCS World Lua scripts")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    #[arg(long, help = "DCS installation root path")]
    dcs_root: Option<PathBuf>,

    #[arg(long, help = "Saved Games DCS folder")]
    saved_games: Option<PathBuf>,

    #[arg(long, help = "Backup directory (default: .dcs-backups/)")]
    backup_dir: Option<PathBuf>,

    #[arg(long, short, help = "Verbose output")]
    verbose: bool,

    #[arg(long, help = "Dry run (show what would be done)")]
    dry_run: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    Status,
    Backup {
        #[arg(long, help = "Backup state: original, patched, or auto")]
        state: Option<String>,
    },
    /// Back up Saved Games Scripts (Export.lua hooks, VAICOM patches)
    BackupSavedGames,
    /// Back up F-14 aircraft module (Lua files only)
    BackupF14,
    /// Run all backups: DCS Scripts + Saved Games + F-14 module
    BackupAll,
    List,
    Restore {
        #[arg(long, help = "DCS version to restore (e.g., 2.9.10.63439_openbeta)")]
        version: String,
        #[arg(long, help = "State to restore: original or patched")]
        state: String,
        #[arg(long, help = "Skip confirmation prompt")]
        force: bool,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let backup_dir = cli.backup_dir.unwrap_or_else(|| {
        AppPaths::resolve()
            .map(|p| p.dcs_backups)
            .unwrap_or_else(|_| PathBuf::from(".dcs-backups"))
    });

    if cli.verbose {
        println!("Backup Directory: {:?}", backup_dir);
    }

    match cli.command {
        Commands::List => handle_list(&backup_dir),
        _ => {
            let dcs = match cli.dcs_root.zip(cli.saved_games) {
                Some((root, saved)) => DcsInstallation {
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

            if cli.verbose {
                println!("DCS Root: {:?}", dcs.root);
                println!("Saved Games: {:?}", dcs.saved_games);
            }

            match cli.command {
                Commands::Status => handle_status(&dcs),
                Commands::Backup { state } => {
                    handle_backup(&dcs, &backup_dir, state, cli.dry_run, cli.verbose)
                }
                Commands::BackupSavedGames => {
                    handle_backup_saved_games(&dcs, &backup_dir, cli.dry_run, cli.verbose)
                }
                Commands::BackupF14 => {
                    handle_backup_f14(&dcs, &backup_dir, cli.dry_run, cli.verbose)
                }
                Commands::BackupAll => {
                    handle_backup_all(&dcs, &backup_dir, cli.dry_run, cli.verbose)
                }
                Commands::Restore {
                    version,
                    state,
                    force,
                } => handle_restore(&dcs, &backup_dir, &version, &state, force),
                Commands::List => unreachable!(),
            }
        }
    }
}

fn handle_status(dcs: &DcsInstallation) -> ExitCode {
    println!("DCS Installation Status");
    println!("  Root: {:?}", dcs.root);
    println!("  Saved Games: {:?}", dcs.saved_games);
    println!("  Version: {:?}", dcs.version);

    let scripts_dir = dcs.root.join("Scripts");
    if !scripts_dir.exists() {
        println!("  Scripts directory: NOT FOUND");
        return ExitCode::from(1);
    }

    let state = detect_backup_state(&scripts_dir);
    let state_str = match state {
        BackupState::Original => "Original (untouched)",
        BackupState::Patched => "Patched (VAICOM detected)",
        BackupState::Unknown => "Unknown",
    };
    println!("  Scripts state: {}", state_str);

    ExitCode::SUCCESS
}

fn handle_backup(
    dcs: &DcsInstallation,
    backup_dir: &Path,
    state_arg: Option<String>,
    dry_run: bool,
    verbose: bool,
) -> ExitCode {
    let state = match state_arg.as_deref() {
        Some("original") => BackupState::Original,
        Some("patched") => BackupState::Patched,
        Some("auto") | None => BackupState::Unknown,
        Some(s) => {
            eprintln!(
                "ERROR: Invalid state '{}'. Use: original, patched, or auto",
                s
            );
            return ExitCode::from(1);
        }
    };

    if dry_run {
        println!("DRY RUN: Would create backup");
        println!("  Source: {:?}", dcs.root.join("Scripts"));
        println!("  Target: {:?}", backup_dir);
        println!("  State: {:?}", state);
        return ExitCode::SUCCESS;
    }

    let config = BackupConfig {
        dcs_root: dcs.root.clone(),
        saved_games: dcs.saved_games.clone(),
        backup_dir: backup_dir.to_path_buf(),
        state,
    };

    println!("Creating backup...");
    match backup_scripts(&config) {
        Ok(result) => {
            println!("Backup complete!");
            println!("  Location: {:?}", result.backup_path);
            println!("  Files: {}", result.file_count);
            println!("  Size: {} bytes", result.total_size_bytes);
            if verbose {
                println!(
                    "  Size (MB): {:.2}",
                    result.total_size_bytes as f64 / 1_048_576.0
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ERROR: Backup failed: {}", e);
            ExitCode::from(1)
        }
    }
}

fn handle_restore(
    dcs: &DcsInstallation,
    backup_dir: &Path,
    version: &str,
    state: &str,
    force: bool,
) -> ExitCode {
    let backup_path = backup_dir.join(version).join(state);

    if !backup_path.exists() {
        eprintln!("ERROR: Backup not found: {:?}", backup_path);
        eprintln!("Use 'dcs-backup list' to see available backups");
        return ExitCode::from(1);
    }

    if !force {
        println!("WARNING: This will overwrite current DCS Scripts with backup from:");
        println!("  Version: {}", version);
        println!("  State: {}", state);
        println!("  Path: {:?}", backup_path);
        println!();
        println!("A safety backup will be created before restoration.");
        println!();
        eprint!("Continue? (yes/no): ");
        use std::io::{self, BufRead};
        let stdin = io::stdin();
        let mut line = String::new();
        stdin.lock().read_line(&mut line).ok();
        if line.trim().to_lowercase() != "yes" {
            println!("Restore cancelled");
            return ExitCode::SUCCESS;
        }
    }

    println!("Restoring scripts...");
    match restore_scripts(&backup_path, &dcs.root) {
        Ok(result) => {
            println!("Restore complete!");
            println!("  Files restored: {}", result.file_count);
            println!("  From: {:?}", result.restored_from);
            println!();
            println!(
                "Safety backup created at: {}/.dcs-restore-safety/",
                dcs.root.parent().unwrap().display()
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ERROR: Restore failed: {}", e);
            ExitCode::from(1)
        }
    }
}

fn handle_backup_saved_games(
    dcs: &DcsInstallation,
    backup_dir: &Path,
    dry_run: bool,
    verbose: bool,
) -> ExitCode {
    if dry_run {
        println!("DRY RUN: Would back up Saved Games Scripts");
        println!("  Source: {:?}", dcs.saved_games.join("Scripts"));
        println!("  Target: {:?}", backup_dir);
        return ExitCode::SUCCESS;
    }

    let config = BackupConfig {
        dcs_root: dcs.root.clone(),
        saved_games: dcs.saved_games.clone(),
        backup_dir: backup_dir.to_path_buf(),
        state: BackupState::Unknown,
    };

    println!("Backing up Saved Games Scripts...");
    match backup_saved_games(&config) {
        Ok(result) => {
            println!("Saved Games backup complete!");
            println!("  Location: {:?}", result.backup_path);
            println!("  Files: {}", result.file_count);
            println!("  Size: {} bytes", result.total_size_bytes);
            if verbose {
                println!(
                    "  Size (MB): {:.2}",
                    result.total_size_bytes as f64 / 1_048_576.0
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ERROR: Saved Games backup failed: {}", e);
            ExitCode::from(1)
        }
    }
}

fn handle_backup_f14(
    dcs: &DcsInstallation,
    backup_dir: &Path,
    dry_run: bool,
    verbose: bool,
) -> ExitCode {
    if dry_run {
        println!("DRY RUN: Would back up F-14 module (Lua files only)");
        println!(
            "  Source: {:?}",
            dcs.root.join("Mods").join("aircraft").join("F14")
        );
        println!("  Target: {:?}", backup_dir);
        return ExitCode::SUCCESS;
    }

    let config = BackupConfig {
        dcs_root: dcs.root.clone(),
        saved_games: dcs.saved_games.clone(),
        backup_dir: backup_dir.to_path_buf(),
        state: BackupState::Unknown,
    };

    println!("Backing up F-14 module (Lua files only)...");
    match backup_f14_module(&config) {
        Ok(result) => {
            println!("F-14 module backup complete!");
            println!("  Location: {:?}", result.backup_path);
            println!("  Files: {}", result.file_count);
            println!("  Size: {} bytes", result.total_size_bytes);
            if verbose {
                println!(
                    "  Size (MB): {:.2}",
                    result.total_size_bytes as f64 / 1_048_576.0
                );
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ERROR: F-14 module backup failed: {}", e);
            ExitCode::from(1)
        }
    }
}

fn handle_backup_all(
    dcs: &DcsInstallation,
    backup_dir: &Path,
    dry_run: bool,
    verbose: bool,
) -> ExitCode {
    let mut had_error = false;

    // 1. DCS Scripts
    println!("=== DCS Scripts ===");
    let scripts_result = handle_backup(dcs, backup_dir, None, dry_run, verbose);
    if scripts_result != ExitCode::SUCCESS {
        eprintln!("WARNING: DCS Scripts backup failed, continuing...");
        had_error = true;
    }

    // 2. Saved Games
    println!();
    println!("=== Saved Games Scripts ===");
    let saved_result = handle_backup_saved_games(dcs, backup_dir, dry_run, verbose);
    if saved_result != ExitCode::SUCCESS {
        eprintln!("WARNING: Saved Games backup failed, continuing...");
        had_error = true;
    }

    // 3. F-14 Module
    println!();
    println!("=== F-14 Module ===");
    let f14_result = handle_backup_f14(dcs, backup_dir, dry_run, verbose);
    if f14_result != ExitCode::SUCCESS {
        eprintln!("WARNING: F-14 module backup failed, continuing...");
        had_error = true;
    }

    if had_error {
        eprintln!();
        eprintln!("Some backups failed. Check errors above.");
        ExitCode::from(1)
    } else {
        println!();
        println!("All backups completed successfully!");
        ExitCode::SUCCESS
    }
}

fn handle_list(backup_dir: &Path) -> ExitCode {
    if !backup_dir.exists() {
        println!("No backups found at {:?}", backup_dir);
        return ExitCode::SUCCESS;
    }

    let backups = list_backups(backup_dir);
    if backups.is_empty() {
        println!("No backups found");
        return ExitCode::SUCCESS;
    }

    println!("Available Backups");
    println!(
        "{:<20} {:<10} {:<12} {:<14} {:<10} {:>12}",
        "Version", "Branch", "State", "Source", "Files", "Size (MB)"
    );
    println!("{}", "-".repeat(84));

    for backup in backups {
        let size_mb = backup.total_size_bytes as f64 / 1_048_576.0;
        let source_type = if backup.source_type.is_empty() {
            "dcs-scripts"
        } else {
            &backup.source_type
        };
        println!(
            "{:<20} {:<10} {:<12} {:<14} {:<10} {:>12.2}",
            backup.version, backup.branch, backup.state, source_type, backup.file_count, size_mb
        );
    }

    ExitCode::SUCCESS
}
