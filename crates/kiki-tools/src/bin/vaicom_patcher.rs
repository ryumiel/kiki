use clap::{ArgAction, Parser, Subcommand};
use kiki_tools::patcher::{
    detect_dcs_installation, detect_vaicom_source, is_dcs_running, vaicom_source_search_candidates,
    PatchFileDiagnostic, PatchFileState, PatchOperation, PatchPlan, PatchResult, PatchStatus,
    PatchStatusReport, PatcherConfig,
};
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser, Debug)]
#[command(name = "dcs-patcher")]
#[command(about = "Inspect, apply, and revert persistent DCS Lua patches")]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    command: Commands,

    #[arg(long, global = true, help = "DCS installation root path")]
    dcs_root: Option<PathBuf>,

    #[arg(long, global = true, help = "Saved Games DCS folder")]
    saved_games: Option<PathBuf>,

    #[arg(long, global = true, help = "VAICOM-Community repo path")]
    vaicom_source: Option<PathBuf>,

    #[arg(long, short, global = true, help = "Verbose output")]
    verbose: bool,

    #[arg(long, global = true, help = "Dry run (don't modify files)")]
    dry_run: bool,

    #[arg(long, global = true, hide = true, action = ArgAction::SetTrue)]
    elevated_child: bool,
}

#[derive(Subcommand, Debug, Clone, Copy, PartialEq, Eq)]
enum Commands {
    Status,
    Apply,
    Revert,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ElevatedFileResult {
    file_name: String,
    success: bool,
    message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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

    let searched_vaicom_roots = vaicom_source_search_candidates();
    let vaicom_source = cli.vaicom_source.clone().or_else(detect_vaicom_source);
    let vaicom_source = match vaicom_source {
        Some(p) => p,
        None => {
            eprintln!(
                "ERROR: Could not find a VAICOM-Community repo containing VAICOM\\Resources\\Files."
            );
            if cli.verbose {
                eprintln!("Searched VAICOM repo roots:");
                for candidate in &searched_vaicom_roots {
                    eprintln!("  - {}", candidate.display());
                }
            } else {
                eprintln!("Re-run with -v to show searched locations.");
            }
            eprintln!("Clone it from: https://github.com/VAICOM/VAICOM-Community");
            eprintln!("Or use --vaicom-source to specify the VAICOM-Community repo root.");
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

    if let Some(result) = preflight_write_command(op, command, cli.dry_run) {
        emit_write_result(&result, success_message);
        return exit_code(result.success);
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
        if !cli.elevated_child {
            println!("{}", banner);
        }
        match relaunch_elevated_and_wait() {
            Ok(child_success) => {
                let result = summarize_post_elevation(op, command, child_success, success_message);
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
        return exit_code(result.success);
    }

    emit_write_result(&result, success_message);
    exit_code(result.success)
}

fn preflight_write_command(
    op: &PatchOperation,
    command: Commands,
    dry_run: bool,
) -> Option<ElevatedCommandResult> {
    match command {
        Commands::Apply => preflight_apply(op.status_report(), dry_run),
        Commands::Revert | Commands::Status => None,
    }
}

fn preflight_apply(report: PatchStatusReport, dry_run: bool) -> Option<ElevatedCommandResult> {
    if report.status == PatchStatus::Vanilla {
        return None;
    }

    let action = if dry_run { "Dry run" } else { "Apply" };
    let message = match report.status {
        PatchStatus::Patched => {
            format!("{action} skipped: this installation is already managed and patched.")
        }
        PatchStatus::Partial | PatchStatus::UnmanagedPatched => format!(
            "{action} refused: the installation contains unmanaged patch signatures. Restore a vanilla baseline or use the original patch owner to revert before running dcs-patcher apply."
        ),
        PatchStatus::Preparing => format!(
            "{action} refused: an interrupted managed patch transaction is still recorded. Inspect status and recover or revert before applying again."
        ),
        PatchStatus::Drifted => format!(
            "{action} refused: managed patch state exists but the live files drifted from the recorded baseline. Inspect status and recover or revert before applying again."
        ),
        PatchStatus::Unknown => format!(
            "{action} refused: dcs-patcher could not determine a safe patch baseline from the current installation state."
        ),
        PatchStatus::Vanilla => return None,
    };

    Some(command_blocked_result(report, message))
}

fn command_blocked_result(report: PatchStatusReport, message: String) -> ElevatedCommandResult {
    let files = report
        .files
        .into_iter()
        .filter(|file| !file.file_id.starts_with('_'))
        .map(|file| ElevatedFileResult {
            file_name: file.file_id,
            success: false,
            message: format!("[{:?}] {}", file.state, file.detail),
        })
        .collect();

    ElevatedCommandResult {
        success: false,
        message,
        files,
    }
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

fn summarize_post_elevation(
    op: &PatchOperation,
    command: Commands,
    child_success: bool,
    success_message: &str,
) -> ElevatedCommandResult {
    let report = op.status_report();
    let files = report
        .files
        .iter()
        .filter(|file| !file.file_id.starts_with('_'))
        .map(|file| ElevatedFileResult {
            file_name: file.file_id.clone(),
            success: child_success && file_matches_command_success(file, command),
            message: file.detail.clone(),
        })
        .collect::<Vec<_>>();
    let success = child_success && files.iter().all(|file| file.success);

    ElevatedCommandResult {
        success,
        message: if success {
            success_message.to_string()
        } else {
            format!(
                "Elevated {} did not complete cleanly; inspect the current patch status diagnostics.",
                command_label(command)
            )
        },
        files,
    }
}

fn file_matches_command_success(file: &PatchFileDiagnostic, command: Commands) -> bool {
    match command {
        Commands::Apply => file.state == PatchFileState::Patched,
        Commands::Revert => matches!(
            file.state,
            PatchFileState::Vanilla | PatchFileState::Missing
        ),
        Commands::Status => false,
    }
}

fn command_label(command: Commands) -> &'static str {
    match command {
        Commands::Status => "status command",
        Commands::Apply => "apply operation",
        Commands::Revert => "revert operation",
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
fn forwarded_args_for_elevation() -> Vec<OsString> {
    let mut args = Vec::new();
    for arg in std::env::args_os().skip(1) {
        if arg == "--elevated-child" {
            continue;
        }
        args.push(arg);
    }
    args.push("--elevated-child".into());
    args
}

#[cfg(windows)]
fn relaunch_elevated_and_wait() -> Result<bool, String> {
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
    let args = forwarded_args_for_elevation();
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

    // SAFETY: `info` points to a stack-allocated `ShellExecuteInfoW` with a
    // stable address for the duration of the call, all UTF-16 strings are
    // NUL-terminated and kept alive in local variables, and `hProcess` is only
    // requested because `SEE_MASK_NOCLOSEPROCESS` is set.
    let launched = unsafe { ShellExecuteExW(&mut info) };
    if launched == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }

    // SAFETY: `info.hProcess` is a live process handle returned by
    // `ShellExecuteExW` when the call succeeds with `SEE_MASK_NOCLOSEPROCESS`.
    // We wait on that handle, query its exit code while it is still valid, and
    // then close it exactly once in this scope.
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        let exit_code = child_exit_code(info.hProcess)?;
        CloseHandle(info.hProcess);
        Ok(exit_code == 0)
    }
}

#[cfg(not(windows))]
fn relaunch_elevated_and_wait() -> Result<bool, String> {
    Err("elevated relaunch is only supported on Windows".to_string())
}

#[cfg(windows)]
fn child_exit_code(handle: *mut std::ffi::c_void) -> Result<u32, String> {
    unsafe extern "system" {
        fn GetExitCodeProcess(handle: *mut std::ffi::c_void, exit_code: *mut u32) -> i32;
    }

    let mut exit_code = 1u32;
    // SAFETY: `handle` must be a valid process handle that remains open for the
    // duration of the call, and `&mut exit_code` is a valid writable out-pointer.
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    if ok == 0 {
        Err(std::io::Error::last_os_error().to_string())
    } else {
        Ok(exit_code)
    }
}

#[cfg(windows)]
fn is_current_process_elevated() -> bool {
    unsafe extern "system" {
        fn IsUserAnAdmin() -> i32;
    }

    // SAFETY: `IsUserAnAdmin` takes no parameters and has no aliasing or
    // lifetime requirements; we only read its boolean-like return value.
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
        file_matches_command_success, preflight_apply, should_relaunch_elevated, Commands,
    };
    use kiki_tools::patcher::{
        PatchFileDiagnostic, PatchFileState, PatchStatus, PatchStatusReport,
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
    fn command_success_matches_expected_file_states() {
        let patched = PatchFileDiagnostic {
            file_id: "RadioCommandDialogsPanel".to_string(),
            target_path: std::path::PathBuf::from("RadioCommandDialogsPanel.lua"),
            state: PatchFileState::Patched,
            detail: "patched".to_string(),
        };
        let vanilla = PatchFileDiagnostic {
            file_id: "RadioCommandDialogsPanel".to_string(),
            target_path: std::path::PathBuf::from("RadioCommandDialogsPanel.lua"),
            state: PatchFileState::Vanilla,
            detail: "vanilla".to_string(),
        };

        assert!(file_matches_command_success(&patched, Commands::Apply));
        assert!(!file_matches_command_success(&vanilla, Commands::Apply));
        assert!(file_matches_command_success(&vanilla, Commands::Revert));
        assert!(!file_matches_command_success(&patched, Commands::Revert));
    }

    #[test]
    fn apply_preflight_refuses_partial_install_before_write_phase() {
        let report = PatchStatusReport {
            status: PatchStatus::Partial,
            files: vec![PatchFileDiagnostic {
                file_id: "Export".to_string(),
                target_path: std::path::PathBuf::from("Export.lua"),
                state: PatchFileState::Patched,
                detail:
                    "target contains the expected append signature; unmanaged append-mode status uses signature-based classification"
                        .to_string(),
            }],
        };

        let result = preflight_apply(report, false).expect("partial installs should be refused");

        assert!(!result.success);
        assert!(result.message.contains("Apply refused"));
        assert_eq!(result.files.len(), 1);
        assert!(result.files[0].message.contains("[Patched]"));
    }
}
