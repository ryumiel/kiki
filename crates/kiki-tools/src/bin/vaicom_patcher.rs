use clap::{ArgAction, Parser, Subcommand};
use kiki_tools::patcher::{
    detect_dcs_installation, detect_vaicom_source, is_dcs_running, PatchOperation, PatchPlan,
    PatchResult, PatchStatus, PatchStatusReport, PatcherConfig,
};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Parser, Debug)]
#[command(name = "dcs-patcher")]
#[command(about = "Inspect, apply, and revert persistent DCS Lua patches")]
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

    #[arg(long, hide = true, action = ArgAction::SetTrue)]
    elevated_child: bool,

    #[arg(long, hide = true)]
    elevated_result: Option<PathBuf>,
}

#[derive(Subcommand, Debug, Clone, Copy, PartialEq, Eq)]
enum Commands {
    Status,
    Apply,
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ElevatedFileResult {
    file_name: String,
    success: bool,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ElevatedCommandResult {
    success: bool,
    message: String,
    files: Vec<ElevatedFileResult>,
}

fn main() -> ExitCode {
    let cli = Cli::parse();

    let dcs = match cli.dcs_root.clone().zip(cli.saved_games.clone()) {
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

    let vaicom_source = cli.vaicom_source.clone().or_else(detect_vaicom_source);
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

    let plan = PatchPlan::from_config(&config);
    let op = PatchOperation::new(config);

    match cli.command {
        Commands::Status => {
            let report = op.status_report();
            emit_status_result(&report)
        }
        Commands::Apply => run_write_command(
            &cli,
            &plan,
            &op,
            Commands::Apply,
            PatchOperation::apply,
            "Applying DCS patches...",
            "DCS is now patched.",
        ),
        Commands::Revert => run_write_command(
            &cli,
            &plan,
            &op,
            Commands::Revert,
            PatchOperation::revert,
            "Reverting to vanilla DCS...",
            "DCS is now vanilla.",
        ),
    }
}

fn emit_status_result(report: &PatchStatusReport) -> ExitCode {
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
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::Partial => {
            println!("DCS patch status is PARTIAL.");
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::UnmanagedPatched => {
            println!("DCS patch status is UNMANAGED_PATCHED.");
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::Preparing => {
            println!("DCS patch status is PREPARING.");
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::Unknown => {
            println!("DCS patch status is UNKNOWN.");
            print_status_details(report);
            ExitCode::from(1)
        }
    }
}

fn run_write_command(
    cli: &Cli,
    plan: &PatchPlan,
    op: &PatchOperation,
    command: Commands,
    executor: fn(&PatchOperation) -> Vec<PatchResult>,
    banner: &str,
    success_message: &str,
) -> ExitCode {
    if is_dcs_running() {
        eprintln!(
            "ERROR: DCS is running. Close DCS before {}.",
            match command {
                Commands::Apply => "patching",
                Commands::Revert => "reverting",
                Commands::Status => "continuing",
            }
        );
        return ExitCode::from(1);
    }

    let should_relaunch = should_relaunch_elevated(
        command,
        cli.dry_run,
        plan.requires_elevation,
        cfg!(windows),
        cli.elevated_child,
        is_current_process_elevated(),
    );

    if should_relaunch {
        let result_path = unique_result_path();
        match relaunch_elevated_and_wait(&result_path) {
            Ok(result) => {
                emit_write_result(&result, success_message);
                return exit_code(result.success);
            }
            Err(error) => {
                eprintln!("ERROR: Failed to relaunch elevated command: {}", error);
                return ExitCode::from(1);
            }
        }
    }

    if !cli.elevated_child {
        println!("{}", banner);
    }

    let result = execute_write_command(op, executor, success_message);
    if cli.elevated_child {
        match cli.elevated_result.as_deref() {
            Some(path) => {
                if let Err(error) = write_result_file(path, &result) {
                    eprintln!("ERROR: Failed to write elevated result: {}", error);
                    return ExitCode::from(1);
                }
            }
            None => {
                eprintln!("ERROR: Missing --elevated-result path for elevated child.");
                return ExitCode::from(1);
            }
        }
        return exit_code(result.success);
    }

    emit_write_result(&result, success_message);
    exit_code(result.success)
}

fn print_status_details(report: &kiki_tools::patcher::PatchStatusReport) {
    for file in &report.files {
        println!("  [{:?}] {} - {}", file.state, file.file_id, file.detail);
    }
}

fn emit_write_result(result: &ElevatedCommandResult, success_message: &str) {
    for file in &result.files {
        if file.success {
            println!("  [OK] {} - {}", file.file_name, file.message);
        } else {
            println!("  [FAIL] {} - {}", file.file_name, file.message);
        }
    }

    if result.success {
        println!("\n{}", success_message);
    } else {
        eprintln!("\n{}", result.message);
    }
}

fn execute_write_command(
    op: &PatchOperation,
    executor: fn(&PatchOperation) -> Vec<PatchResult>,
    success_message: &str,
) -> ElevatedCommandResult {
    let files = executor(op)
        .into_iter()
        .map(|result| ElevatedFileResult {
            file_name: result.file_name,
            success: result.success,
            message: result.message,
        })
        .collect::<Vec<_>>();
    let success = files.iter().all(|file| file.success);
    ElevatedCommandResult {
        success,
        message: if success {
            success_message.to_string()
        } else {
            "Command completed with errors.".to_string()
        },
        files,
    }
}

fn exit_code(success: bool) -> ExitCode {
    if success {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn should_relaunch_elevated(
    command: Commands,
    dry_run: bool,
    requires_elevation: bool,
    is_windows: bool,
    elevated_child: bool,
    is_process_elevated: bool,
) -> bool {
    if !is_windows || elevated_child || dry_run || is_process_elevated || !requires_elevation {
        return false;
    }
    matches!(command, Commands::Apply | Commands::Revert)
}

fn unique_result_path() -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "dcs-patcher-result-{}-{}.json",
        std::process::id(),
        stamp
    ))
}

fn write_result_file(path: &Path, result: &ElevatedCommandResult) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "result path has no parent directory".to_string())?;
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let json = serde_json::to_vec_pretty(result).map_err(|error| error.to_string())?;
    fs::write(path, json).map_err(|error| error.to_string())
}

fn read_result_file(path: &Path) -> Result<ElevatedCommandResult, String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string())
}

fn forwarded_args_for_elevation(result_path: &Path) -> Vec<OsString> {
    let mut args = std::env::args_os().skip(1).collect::<Vec<_>>();
    args.push("--elevated-child".into());
    args.push("--elevated-result".into());
    args.push(result_path.as_os_str().to_os_string());
    args
}

#[cfg(windows)]
fn relaunch_elevated_and_wait(result_path: &Path) -> Result<ElevatedCommandResult, String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    type Handle = *mut std::ffi::c_void;

    #[repr(C)]
    #[allow(non_snake_case)]
    struct ShellExecuteInfoW {
        cbSize: u32,
        fMask: u32,
        hwnd: Handle,
        lpVerb: *const u16,
        lpFile: *const u16,
        lpParameters: *const u16,
        lpDirectory: *const u16,
        nShow: i32,
        hInstApp: Handle,
        lpIDList: Handle,
        lpClass: *const u16,
        hkeyClass: Handle,
        dwHotKey: u32,
        hIconOrMonitor: Handle,
        hProcess: Handle,
    }

    unsafe extern "system" {
        fn ShellExecuteExW(info: *mut ShellExecuteInfoW) -> i32;
        fn WaitForSingleObject(handle: Handle, milliseconds: u32) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    const SEE_MASK_NOCLOSEPROCESS: u32 = 0x0000_0040;
    const SW_HIDE: i32 = 0;
    const INFINITE: u32 = 0xFFFF_FFFF;

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain(std::iter::once(0)).collect()
    }

    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let args = forwarded_args_for_elevation(result_path);
    let parameters = quote_windows_command_line(&args);

    let verb = wide(OsStr::new("runas"));
    let file = wide(exe.as_os_str());
    let params = wide(OsStr::new(&parameters));

    let mut info = ShellExecuteInfoW {
        cbSize: std::mem::size_of::<ShellExecuteInfoW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: std::ptr::null_mut(),
        lpVerb: verb.as_ptr(),
        lpFile: file.as_ptr(),
        lpParameters: params.as_ptr(),
        lpDirectory: std::ptr::null(),
        nShow: SW_HIDE,
        hInstApp: std::ptr::null_mut(),
        lpIDList: std::ptr::null_mut(),
        lpClass: std::ptr::null(),
        hkeyClass: std::ptr::null_mut(),
        dwHotKey: 0,
        hIconOrMonitor: std::ptr::null_mut(),
        hProcess: std::ptr::null_mut(),
    };

    let launched = unsafe { ShellExecuteExW(&mut info) };
    if launched == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }

    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        CloseHandle(info.hProcess);
    }

    let result = read_result_file(result_path)?;
    let _ = fs::remove_file(result_path);
    Ok(result)
}

#[cfg(not(windows))]
fn relaunch_elevated_and_wait(_result_path: &Path) -> Result<ElevatedCommandResult, String> {
    Err("elevated relaunch is only supported on Windows".to_string())
}

#[cfg(windows)]
fn is_current_process_elevated() -> bool {
    unsafe extern "system" {
        fn IsUserAnAdmin() -> i32;
    }

    unsafe { IsUserAnAdmin() != 0 }
}

#[cfg(not(windows))]
fn is_current_process_elevated() -> bool {
    false
}

#[cfg(windows)]
fn quote_windows_command_line(args: &[OsString]) -> String {
    args.iter()
        .map(|arg| quote_windows_arg(&arg.to_string_lossy()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(windows)]
fn quote_windows_arg(arg: &str) -> String {
    if !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }

    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                quoted.push(ch);
                backslashes = 0;
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::{
        read_result_file, should_relaunch_elevated, unique_result_path, write_result_file,
        Commands, ElevatedCommandResult, ElevatedFileResult,
    };

    #[test]
    fn self_elevation_is_only_requested_for_write_commands() {
        assert!(!should_relaunch_elevated(
            Commands::Status,
            false,
            true,
            true,
            false,
            false
        ));
        assert!(should_relaunch_elevated(
            Commands::Apply,
            false,
            true,
            true,
            false,
            false
        ));
        assert!(should_relaunch_elevated(
            Commands::Revert,
            false,
            true,
            true,
            false,
            false
        ));
        assert!(!should_relaunch_elevated(
            Commands::Apply,
            true,
            true,
            true,
            false,
            false
        ));
        assert!(!should_relaunch_elevated(
            Commands::Apply,
            false,
            false,
            true,
            false,
            false
        ));
    }

    #[test]
    fn result_file_roundtrip_preserves_command_result() {
        let path = unique_result_path();
        let expected = ElevatedCommandResult {
            success: true,
            message: "ok".to_string(),
            files: vec![ElevatedFileResult {
                file_name: "RadioCommandDialogsPanel".to_string(),
                success: true,
                message: "patched".to_string(),
            }],
        };

        write_result_file(&path, &expected).unwrap();
        let actual = read_result_file(&path).unwrap();
        assert_eq!(actual, expected);
        let _ = std::fs::remove_file(path);
    }
}
