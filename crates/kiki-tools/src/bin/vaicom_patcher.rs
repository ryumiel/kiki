use clap::{ArgAction, Parser, Subcommand, ValueEnum};
use kiki_tools::patcher::{
    detect_dcs_installation, is_dcs_running, ApplyPreflight, PatchFileDiagnostic, PatchFileState,
    PatchOperation, PatchResult, PatchStatus, PatchStatusReport, PatcherConfig, PendingWritePlan,
    RevertPreflight, RevertSafety, ScopeSelection,
};
use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::ffi::OsString;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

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

    #[arg(
        long,
        global = true,
        help = "Override embedded VAICOM Lua files with a local directory"
    )]
    vaicom_source: Option<PathBuf>,

    #[arg(long, short, global = true, help = "Verbose output")]
    verbose: bool,

    #[arg(long, global = true, help = "Dry run (don't modify files)")]
    dry_run: bool,

    #[arg(long, global = true, value_enum, default_value_t = ScopeArg::All, help = "Limit apply/revert to one patch scope")]
    scope: ScopeArg,

    #[arg(
        long,
        global = true,
        help = "Force Root revert when a verified Kiki backup exists"
    )]
    force_root_revert: bool,

    #[arg(long, global = true, hide = true, action = ArgAction::SetTrue)]
    elevated_child: bool,

    #[arg(long, global = true, hide = true)]
    elevated_result_file: Option<PathBuf>,
}

#[derive(Subcommand, Debug, Clone, Copy, PartialEq, Eq)]
enum Commands {
    Status,
    Apply,
    Revert,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum ScopeArg {
    All,
    Root,
    SavedGames,
}

impl ScopeArg {
    fn into_selection(self) -> ScopeSelection {
        match self {
            ScopeArg::All => ScopeSelection::all(),
            ScopeArg::Root => ScopeSelection::root_only(),
            ScopeArg::SavedGames => ScopeSelection::saved_games_only(),
        }
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PathValidationFault {
    NotAbsolute,
    MissingParent,
    MissingHandoffRoot,
    OutsideTempRoot,
    InvalidHandoffDir,
    EmptyHandoffDir,
    InvalidExtension,
    InvalidFileName,
    EmptyFileName,
}

impl fmt::Display for PathValidationFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            Self::NotAbsolute => "path must be absolute",
            Self::MissingParent => "path had no parent directory",
            Self::MissingHandoffRoot => "path had no handoff root directory",
            Self::OutsideTempRoot => "must live under the patcher temp result directory",
            Self::InvalidHandoffDir => "path had an invalid handoff directory",
            Self::EmptyHandoffDir => "path had an empty handoff directory",
            Self::InvalidExtension => "must use a .json extension",
            Self::InvalidFileName => "path had an invalid file name",
            Self::EmptyFileName => "path had an empty file name",
        };
        f.write_str(s)
    }
}

#[derive(Debug, thiserror::Error)]
#[cfg_attr(not(windows), allow(dead_code))]
enum ElevationHandoffError {
    #[error("elevated result file {fault}")]
    PathValidation { fault: PathValidationFault },

    #[error("elevated result path may not traverse symbolic links: {path:?}")]
    PathSymlinkTraversal { path: PathBuf },

    #[error("{action} at {path:?}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{action} at {path:?}")]
    Json {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },

    #[error("failed to launch elevated process")]
    Launch {
        #[source]
        source: std::io::Error,
    },

    #[error("failed to query elevated process exit code")]
    ExitCodeQuery {
        #[source]
        source: std::io::Error,
    },

    #[error("elevated process launch returned without a process handle")]
    MissingProcessHandle,

    #[error("process handle was null")]
    NullProcessHandle,

    #[error("elevated relaunch is only supported on Windows")]
    #[cfg_attr(windows, allow(dead_code))]
    NotSupported,

    #[error("failed to determine system time")]
    SystemTime {
        #[source]
        source: std::time::SystemTimeError,
    },
}

impl ElevationHandoffError {
    fn io(action: &'static str, path: &Path, source: std::io::Error) -> Self {
        Self::Io {
            action,
            path: path.to_path_buf(),
            source,
        }
    }

    fn json(action: &'static str, path: &Path, source: serde_json::Error) -> Self {
        Self::Json {
            action,
            path: path.to_path_buf(),
            source,
        }
    }

    fn path_symlink_traversal(path: &Path) -> Self {
        Self::PathSymlinkTraversal {
            path: path.to_path_buf(),
        }
    }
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

    let config = PatcherConfig {
        dcs,
        vaicom_source: cli.vaicom_source.clone(),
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
        if let Some(ref src) = config.vaicom_source {
            println!("VAICOM Override: {:?}", src);
        }
    }

    let op = PatchOperation::new(config);

    match cli.command {
        Commands::Status => {
            let report = op.status_report();
            emit_status_result(&report)
        }
        Commands::Apply => run_write_command(
            &cli,
            &op,
            Commands::Apply,
            |op| op.apply_for_selection(cli.scope.into_selection()),
            "Applying DCS patches...",
            "DCS patch operation completed.",
        ),
        Commands::Revert => run_write_command(
            &cli,
            &op,
            Commands::Revert,
            |op| op.revert_for_selection(cli.scope.into_selection(), revert_safety_for_cli(&cli)),
            "Reverting to vanilla DCS...",
            "DCS revert operation completed.",
        ),
    }
}

fn emit_status_result(report: &PatchStatusReport) -> ExitCode {
    match report.status {
        PatchStatus::Patched => {
            println!("DCS patches are UP TO DATE.");
            ExitCode::SUCCESS
        }
        PatchStatus::UpdateAvailable => {
            println!("DCS patch UPDATE AVAILABLE. Run dcs-patcher apply with DCS closed.");
            print_scope_summary(report);
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::Vanilla => {
            println!("DCS is VANILLA (not patched).");
            ExitCode::SUCCESS
        }
        PatchStatus::Drifted => {
            println!("DCS patch status is DRIFTED.");
            print_scope_summary(report);
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::Partial => {
            println!("DCS patch status is PARTIAL.");
            print_scope_summary(report);
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::UnmanagedPatched => {
            println!("DCS patch status is UNMANAGED_PATCHED.");
            print_scope_summary(report);
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::Preparing => {
            println!("DCS patch status is PREPARING.");
            print_scope_summary(report);
            print_status_details(report);
            ExitCode::from(1)
        }
        PatchStatus::Unknown => {
            println!("DCS patch status is UNKNOWN.");
            print_scope_summary(report);
            print_status_details(report);
            ExitCode::from(1)
        }
    }
}

fn run_write_command(
    cli: &Cli,
    op: &PatchOperation,
    command: Commands,
    executor: impl Fn(&PatchOperation) -> Vec<PatchResult>,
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

    let write_plan = preflight_write_command(op, command, cli);
    let (requires_elevation, targeted_files) = match write_plan {
        WriteCommandPlan::Complete(result) => {
            emit_write_result(&result, success_message);
            return exit_code(result.success);
        }
        WriteCommandPlan::Proceed {
            requires_elevation,
            targeted_files,
        } => (requires_elevation, targeted_files),
    };

    let should_relaunch = should_relaunch_elevated(
        command,
        cli.dry_run,
        requires_elevation,
        cfg!(windows),
        cli.elevated_child,
        is_current_process_elevated(),
    );

    if should_relaunch {
        let result_file = match create_elevated_result_path(command) {
            Ok(path) => path,
            Err(error) => {
                eprintln!(
                    "ERROR: Failed to prepare elevated result handoff: {}",
                    error
                );
                return ExitCode::from(1);
            }
        };
        if !cli.elevated_child {
            println!("{}", banner);
        }
        match relaunch_elevated_and_wait(&result_file) {
            Ok(child_success) => {
                let result = match read_elevated_result(&result_file) {
                    Ok(result) => result,
                    Err(_) => summarize_post_elevation(
                        op,
                        command,
                        child_success,
                        success_message,
                        &targeted_files,
                    ),
                };
                cleanup_elevated_result(&result_file);
                emit_write_result(&result, success_message);
                return exit_code(result.success);
            }
            Err(error) => {
                cleanup_elevated_result(&result_file);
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
        if let Some(result_file) = cli.elevated_result_file.as_deref() {
            if let Err(error) = write_elevated_result(result_file, &result) {
                eprintln!(
                    "ERROR: Failed to persist elevated command result: {}",
                    error
                );
                return ExitCode::from(1);
            }
        }
        return exit_code(result.success);
    }

    emit_write_result(&result, success_message);
    exit_code(result.success)
}

enum WriteCommandPlan {
    Proceed {
        requires_elevation: bool,
        targeted_files: Vec<String>,
    },
    Complete(ElevatedCommandResult),
}

fn preflight_write_command(op: &PatchOperation, command: Commands, cli: &Cli) -> WriteCommandPlan {
    match command {
        Commands::Apply => match op.preview_apply_for_selection(cli.scope.into_selection()) {
            ApplyPreflight::Ready { pending, .. } => {
                ready_write_plan(pending, cli.dry_run, "patch")
            }
            ApplyPreflight::Noop { message, .. } => {
                WriteCommandPlan::Complete(simple_success_result(message))
            }
            ApplyPreflight::Blocked { report, message } => {
                WriteCommandPlan::Complete(command_blocked_result(report, message))
            }
        },
        Commands::Revert => match op
            .preview_revert_for_selection(cli.scope.into_selection(), revert_safety_for_cli(cli))
        {
            RevertPreflight::Ready {
                pending,
                cleanup_state_only,
                ..
            } => {
                if cleanup_state_only {
                    let message = if cli.dry_run {
                        "[DRY RUN] Would remove stale managed patch state without modifying live files"
                            .to_string()
                    } else {
                        "managed patch state is already reconciled; reverting will only clean stale rollback metadata"
                            .to_string()
                    };
                    if cli.dry_run {
                        WriteCommandPlan::Complete(simple_success_result(message))
                    } else {
                        WriteCommandPlan::Proceed {
                            requires_elevation: false,
                            targeted_files: Vec::new(),
                        }
                    }
                } else {
                    ready_write_plan(pending, cli.dry_run, "revert")
                }
            }
            RevertPreflight::Noop { message, .. } => {
                WriteCommandPlan::Complete(simple_success_result(message))
            }
            RevertPreflight::Blocked { report, message } => {
                WriteCommandPlan::Complete(command_blocked_result(report, message))
            }
        },
        Commands::Status => WriteCommandPlan::Proceed {
            requires_elevation: false,
            targeted_files: Vec::new(),
        },
    }
}

fn command_blocked_result(report: PatchStatusReport, message: String) -> ElevatedCommandResult {
    let files = report
        .files
        .into_iter()
        .filter(|file| !file.is_internal)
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

fn ready_write_plan(pending: PendingWritePlan, dry_run: bool, verb: &str) -> WriteCommandPlan {
    if dry_run {
        let files = pending
            .files
            .into_iter()
            .map(|file| ElevatedFileResult {
                file_name: file.file_id,
                success: true,
                message: format!("[DRY RUN] Would {} {:?}", verb, file.target_path),
            })
            .collect();
        return WriteCommandPlan::Complete(ElevatedCommandResult {
            success: true,
            message: format!("Dry run completed for {} operation.", verb),
            files,
        });
    }

    WriteCommandPlan::Proceed {
        requires_elevation: pending.requires_elevation,
        targeted_files: pending.files.into_iter().map(|file| file.file_id).collect(),
    }
}

fn simple_success_result(message: String) -> ElevatedCommandResult {
    ElevatedCommandResult {
        success: true,
        message,
        files: Vec::new(),
    }
}

fn print_status_details(report: &kiki_tools::patcher::PatchStatusReport) {
    for file in &report.files {
        println!("  [{:?}] {} - {}", file.state, file.file_id, file.detail);
    }
}

fn print_scope_summary(report: &PatchStatusReport) {
    println!("  {}", format_scope_summary(report));
}

fn format_scope_summary(report: &PatchStatusReport) -> String {
    format!(
        "Root: {} | Saved Games: {}",
        format_scope_status(&report.root_scope),
        format_scope_status(&report.saved_games_scope)
    )
}

fn format_scope_status(scope: &kiki_tools::patcher::PatchScopeReport) -> String {
    if scope.detail.is_empty() {
        format!("{:?}", scope.status)
    } else {
        format!("{:?} ({})", scope.status, scope.detail)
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
    executor: impl Fn(&PatchOperation) -> Vec<PatchResult>,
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

fn revert_safety_for_cli(cli: &Cli) -> RevertSafety {
    if cli.force_root_revert {
        RevertSafety::ForceRootWithBackup
    } else {
        RevertSafety::Strict
    }
}

fn summarize_post_elevation(
    op: &PatchOperation,
    command: Commands,
    child_success: bool,
    success_message: &str,
    targeted_files: &[String],
) -> ElevatedCommandResult {
    let report = op.status_report();
    let targeted = targeted_files
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    let mut matched = std::collections::BTreeSet::new();
    let mut files = report
        .files
        .iter()
        .filter(|file| targeted.is_empty() || targeted.contains(&file.file_id))
        .filter(|file| !file.is_internal)
        .map(|file| ElevatedFileResult {
            file_name: {
                matched.insert(file.file_id.clone());
                file.file_id.clone()
            },
            success: child_success && file_matches_command_success(file, command),
            message: file.detail.clone(),
        })
        .collect::<Vec<_>>();
    for missing in targeted.difference(&matched) {
        files.push(ElevatedFileResult {
            file_name: missing.clone(),
            success: false,
            message: "targeted file was missing from the post-operation status report".to_string(),
        });
    }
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
#[cfg(windows)]
fn forwarded_args_for_elevation(result_file: &Path) -> Vec<OsString> {
    let mut args = Vec::new();
    let mut skip_next_result_path = false;
    for arg in std::env::args_os().skip(1) {
        if skip_next_result_path {
            skip_next_result_path = false;
            continue;
        }
        if arg == "--elevated-child" {
            continue;
        }
        if arg == "--elevated-result-file" {
            skip_next_result_path = true;
            continue;
        }
        args.push(arg);
    }
    args.push("--elevated-child".into());
    args.push("--elevated-result-file".into());
    args.push(result_file.as_os_str().to_os_string());
    args
}

#[cfg(windows)]
fn relaunch_elevated_and_wait(result_file: &Path) -> Result<bool, ElevationHandoffError> {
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

    let exe = std::env::current_exe().map_err(|source| ElevationHandoffError::Launch { source })?;
    let args = forwarded_args_for_elevation(result_file);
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
        return Err(ElevationHandoffError::Launch {
            source: std::io::Error::last_os_error(),
        });
    }
    if info.hProcess.is_null() {
        return Err(ElevationHandoffError::MissingProcessHandle);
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
fn relaunch_elevated_and_wait(_result_file: &Path) -> Result<bool, ElevationHandoffError> {
    Err(ElevationHandoffError::NotSupported)
}

fn create_elevated_result_path(command: Commands) -> Result<PathBuf, ElevationHandoffError> {
    let root = elevated_result_root();
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|source| ElevationHandoffError::SystemTime { source })?
        .as_nanos();
    let handoff_dir = root.join(format!("{}-{}", std::process::id(), timestamp));
    std::fs::create_dir_all(&handoff_dir).map_err(|source| {
        ElevationHandoffError::io("failed to create handoff directory", &handoff_dir, source)
    })?;
    let file_name = format!("{}.json", command_label(command).replace(' ', "-"));
    let result_path = handoff_dir.join(file_name);
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&result_path)
        .map_err(|source| {
            ElevationHandoffError::io("failed to reserve result file", &result_path, source)
        })?;

    Ok(result_path)
}

fn elevated_result_root() -> PathBuf {
    std::env::temp_dir()
        .join("kiki-dcs-patcher")
        .join("elevated-results")
}

fn validate_elevated_result_path(path: &Path) -> Result<PathBuf, ElevationHandoffError> {
    if !path.is_absolute() {
        return Err(ElevationHandoffError::PathValidation {
            fault: PathValidationFault::NotAbsolute,
        });
    }

    let root = elevated_result_root();
    let parent = path.parent().ok_or(ElevationHandoffError::PathValidation {
        fault: PathValidationFault::MissingParent,
    })?;
    let canonical_root = std::fs::canonicalize(&root).map_err(|source| {
        ElevationHandoffError::io("failed to canonicalize result root", &root, source)
    })?;
    let canonical_parent = std::fs::canonicalize(parent).map_err(|source| {
        ElevationHandoffError::io("failed to canonicalize parent directory", parent, source)
    })?;
    let grandparent = canonical_parent
        .parent()
        .ok_or(ElevationHandoffError::PathValidation {
            fault: PathValidationFault::MissingHandoffRoot,
        })?;
    if grandparent != canonical_root {
        return Err(ElevationHandoffError::PathValidation {
            fault: PathValidationFault::OutsideTempRoot,
        });
    }
    ensure_no_symlink_components(path, &root)?;
    let handoff_dir = parent.file_name().and_then(|name| name.to_str()).ok_or(
        ElevationHandoffError::PathValidation {
            fault: PathValidationFault::InvalidHandoffDir,
        },
    )?;
    if handoff_dir.is_empty() {
        return Err(ElevationHandoffError::PathValidation {
            fault: PathValidationFault::EmptyHandoffDir,
        });
    }

    match path.extension().and_then(|ext| ext.to_str()) {
        Some("json") => {}
        _ => {
            return Err(ElevationHandoffError::PathValidation {
                fault: PathValidationFault::InvalidExtension,
            })
        }
    }

    let file_name = path.file_name().and_then(|name| name.to_str()).ok_or(
        ElevationHandoffError::PathValidation {
            fault: PathValidationFault::InvalidFileName,
        },
    )?;
    if file_name.is_empty() {
        return Err(ElevationHandoffError::PathValidation {
            fault: PathValidationFault::EmptyFileName,
        });
    }

    Ok(path.to_path_buf())
}

fn ensure_no_symlink_components(path: &Path, root: &Path) -> Result<(), ElevationHandoffError> {
    let mut current = Some(path);
    while let Some(candidate) = current {
        let metadata = std::fs::symlink_metadata(candidate).map_err(|source| {
            ElevationHandoffError::io("failed to read metadata", candidate, source)
        })?;
        if metadata.file_type().is_symlink() {
            return Err(ElevationHandoffError::path_symlink_traversal(candidate));
        }
        if candidate == root {
            break;
        }
        current = candidate.parent();
    }

    Ok(())
}

#[cfg(windows)]
fn open_elevated_result_for_read(path: &Path) -> Result<File, ElevationHandoffError> {
    use std::os::windows::fs::OpenOptionsExt;

    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|source| {
            ElevationHandoffError::io("failed to open result file for reading", path, source)
        })
}

#[cfg(not(windows))]
fn open_elevated_result_for_read(path: &Path) -> Result<File, ElevationHandoffError> {
    std::fs::OpenOptions::new()
        .read(true)
        .open(path)
        .map_err(|source| {
            ElevationHandoffError::io("failed to open result file for reading", path, source)
        })
}

#[cfg(windows)]
fn open_elevated_result_for_write(path: &Path) -> Result<File, ElevationHandoffError> {
    use std::os::windows::fs::OpenOptionsExt;

    std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|source| {
            ElevationHandoffError::io("failed to open result file for writing", path, source)
        })
}

#[cfg(not(windows))]
fn open_elevated_result_for_write(path: &Path) -> Result<File, ElevationHandoffError> {
    std::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(|source| {
            ElevationHandoffError::io("failed to open result file for writing", path, source)
        })
}

fn write_elevated_result(
    path: &Path,
    result: &ElevatedCommandResult,
) -> Result<(), ElevationHandoffError> {
    let path = validate_elevated_result_path(path)?;
    let payload = serde_json::to_vec(result).map_err(|source| {
        ElevationHandoffError::json("failed to serialize elevated command result", &path, source)
    })?;
    let mut file = open_elevated_result_for_write(&path)?;
    use std::io::Write;
    file.write_all(&payload).map_err(|source| {
        ElevationHandoffError::io("failed to write result payload", &path, source)
    })?;
    file.sync_all()
        .map_err(|source| ElevationHandoffError::io("failed to sync result file", &path, source))
}

fn read_elevated_result(path: &Path) -> Result<ElevatedCommandResult, ElevationHandoffError> {
    let path = validate_elevated_result_path(path)?;
    let mut payload = Vec::new();
    let mut file = open_elevated_result_for_read(&path)?;
    file.read_to_end(&mut payload).map_err(|source| {
        ElevationHandoffError::io("failed to read result payload", &path, source)
    })?;
    serde_json::from_slice(&payload).map_err(|source| {
        ElevationHandoffError::json(
            "failed to deserialize elevated command result",
            &path,
            source,
        )
    })
}

fn cleanup_elevated_result(path: &Path) {
    let Ok(path) = validate_elevated_result_path(path) else {
        return;
    };
    let _ = std::fs::remove_file(&path);
    if let Some(parent) = path.parent() {
        let _ = std::fs::remove_dir(parent);
    }
}

#[cfg(windows)]
fn child_exit_code(handle: *mut std::ffi::c_void) -> Result<u32, ElevationHandoffError> {
    unsafe extern "system" {
        fn GetExitCodeProcess(handle: *mut std::ffi::c_void, exit_code: *mut u32) -> i32;
    }

    if handle.is_null() {
        return Err(ElevationHandoffError::NullProcessHandle);
    }

    let mut exit_code = 1u32;
    // SAFETY: `handle` must be a valid process handle that remains open for the
    // duration of the call, and `&mut exit_code` is a valid writable out-pointer.
    let ok = unsafe { GetExitCodeProcess(handle, &mut exit_code) };
    if ok == 0 {
        Err(ElevationHandoffError::ExitCodeQuery {
            source: std::io::Error::last_os_error(),
        })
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
        cleanup_elevated_result, command_blocked_result, file_matches_command_success,
        format_scope_summary, read_elevated_result, should_relaunch_elevated,
        validate_elevated_result_path, write_elevated_result, Commands, ElevatedCommandResult,
        ElevatedFileResult, ElevationHandoffError, PathValidationFault,
    };
    use kiki_tools::patcher::{
        PatchFileDiagnostic, PatchFileState, PatchScope, PatchScopeReport, PatchStatus,
        PatchStatusReport, TransactionState,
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
            scope: PatchScope::Root,
            is_internal: false,
            target_path: std::path::PathBuf::from("RadioCommandDialogsPanel.lua"),
            state: PatchFileState::Patched,
            detail: "patched".to_string(),
        };
        let vanilla = PatchFileDiagnostic {
            file_id: "RadioCommandDialogsPanel".to_string(),
            scope: PatchScope::Root,
            is_internal: false,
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
    fn command_blocked_result_formats_file_states() {
        let report = PatchStatusReport {
            status: PatchStatus::Partial,
            transaction_state: Some(TransactionState::Committed),
            root_scope: PatchScopeReport {
                scope: PatchScope::Root,
                status: PatchStatus::Vanilla,
                detail: String::new(),
                requires_elevation: true,
                files: Vec::new(),
            },
            saved_games_scope: PatchScopeReport {
                scope: PatchScope::SavedGames,
                status: PatchStatus::Partial,
                detail: "present: VAICOMPRO.export; absent: Export, KikiExport".to_string(),
                requires_elevation: false,
                files: Vec::new(),
            },
            files: vec![PatchFileDiagnostic {
                file_id: "Export".to_string(),
                scope: PatchScope::SavedGames,
                is_internal: false,
                target_path: std::path::PathBuf::from("Export.lua"),
                state: PatchFileState::Patched,
                detail:
                    "target contains the expected append signature; unmanaged append-mode status uses signature-based classification"
                        .to_string(),
            }],
        };

        let result = command_blocked_result(report, "Apply refused".to_string());

        assert!(!result.success);
        assert!(result.message.contains("Apply refused"));
        assert_eq!(result.files.len(), 1);
        assert!(result.files[0].message.contains("[Patched]"));
    }

    #[test]
    fn scope_summary_includes_scope_detail_when_present() {
        let report = PatchStatusReport {
            status: PatchStatus::Partial,
            transaction_state: Some(TransactionState::Committed),
            root_scope: PatchScopeReport {
                scope: PatchScope::Root,
                status: PatchStatus::Vanilla,
                detail: String::new(),
                requires_elevation: false,
                files: Vec::new(),
            },
            saved_games_scope: PatchScopeReport {
                scope: PatchScope::SavedGames,
                status: PatchStatus::Partial,
                detail: "present: VAICOMPRO.export; absent: Export, KikiExport".to_string(),
                requires_elevation: false,
                files: Vec::new(),
            },
            files: Vec::new(),
        };

        assert_eq!(
            format_scope_summary(&report),
            "Root: Vanilla | Saved Games: Partial (present: VAICOMPRO.export; absent: Export, KikiExport)"
        );
    }

    #[test]
    fn elevated_result_handoff_roundtrips() {
        let root = std::env::temp_dir()
            .join("kiki-dcs-patcher")
            .join("elevated-results");
        let handoff_dir = root.join("roundtrip-test");
        std::fs::create_dir_all(&handoff_dir).expect("create result dir");

        let good_path = handoff_dir.join("handoff-roundtrip.json");
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&good_path)
            .expect("reserve result file");
        let bad_path = std::env::temp_dir().join("handoff-roundtrip.json");
        let result = ElevatedCommandResult {
            success: false,
            message: "Command completed with errors.".to_string(),
            files: vec![ElevatedFileResult {
                file_name: "common".to_string(),
                success: false,
                message: "write failed".to_string(),
            }],
        };

        assert!(validate_elevated_result_path(&bad_path).is_err());
        write_elevated_result(&good_path, &result).expect("write elevated result");
        let loaded = read_elevated_result(&good_path).expect("read elevated result");
        assert_eq!(loaded, result);

        cleanup_elevated_result(&good_path);
    }

    #[test]
    fn elevated_result_handoff_rejects_symlinked_file() {
        let root = std::env::temp_dir()
            .join("kiki-dcs-patcher")
            .join("elevated-results");
        let handoff_dir = root.join("symlink-file-test");
        std::fs::create_dir_all(&handoff_dir).expect("create result dir");

        let target_path = handoff_dir.join("real.json");
        std::fs::write(&target_path, b"{}").expect("create target file");
        let symlink_path = handoff_dir.join("link.json");
        if create_test_file_symlink(&target_path, &symlink_path).is_err() {
            let _ = std::fs::remove_file(&target_path);
            let _ = std::fs::remove_dir(&handoff_dir);
            return;
        }

        assert!(validate_elevated_result_path(&symlink_path).is_err());

        let _ = std::fs::remove_file(&symlink_path);
        let _ = std::fs::remove_file(&target_path);
        let _ = std::fs::remove_dir(&handoff_dir);
    }

    #[cfg(unix)]
    fn create_test_file_symlink(
        target: &std::path::Path,
        link: &std::path::Path,
    ) -> std::io::Result<()> {
        std::os::unix::fs::symlink(target, link)
    }

    #[cfg(windows)]
    fn create_test_file_symlink(
        target: &std::path::Path,
        link: &std::path::Path,
    ) -> std::io::Result<()> {
        std::os::windows::fs::symlink_file(target, link)
    }

    #[test]
    fn path_validation_fault_display_is_lowercase_prose() {
        for (variant, expected) in [
            (PathValidationFault::NotAbsolute, "path must be absolute"),
            (
                PathValidationFault::MissingParent,
                "path had no parent directory",
            ),
            (
                PathValidationFault::MissingHandoffRoot,
                "path had no handoff root directory",
            ),
            (
                PathValidationFault::OutsideTempRoot,
                "must live under the patcher temp result directory",
            ),
            (
                PathValidationFault::InvalidHandoffDir,
                "path had an invalid handoff directory",
            ),
            (
                PathValidationFault::EmptyHandoffDir,
                "path had an empty handoff directory",
            ),
            (
                PathValidationFault::InvalidExtension,
                "must use a .json extension",
            ),
            (
                PathValidationFault::InvalidFileName,
                "path had an invalid file name",
            ),
            (
                PathValidationFault::EmptyFileName,
                "path had an empty file name",
            ),
        ] {
            assert_eq!(variant.to_string(), expected);
        }
    }

    #[test]
    fn elevation_handoff_error_display_is_well_formed_for_every_variant() {
        let sample_path = std::path::PathBuf::from("/tmp/sample");
        let variants: Vec<ElevationHandoffError> = vec![
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::NotAbsolute,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::MissingParent,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::MissingHandoffRoot,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::OutsideTempRoot,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::InvalidHandoffDir,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::EmptyHandoffDir,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::InvalidExtension,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::InvalidFileName,
            },
            ElevationHandoffError::PathValidation {
                fault: PathValidationFault::EmptyFileName,
            },
            ElevationHandoffError::path_symlink_traversal(&sample_path),
            ElevationHandoffError::io(
                "failed to sample",
                &sample_path,
                std::io::Error::other("sample"),
            ),
            ElevationHandoffError::json(
                "failed to sample",
                &sample_path,
                serde_json::from_str::<()>("invalid").unwrap_err(),
            ),
            ElevationHandoffError::Launch {
                source: std::io::Error::other("sample"),
            },
            ElevationHandoffError::ExitCodeQuery {
                source: std::io::Error::other("sample"),
            },
            ElevationHandoffError::MissingProcessHandle,
            ElevationHandoffError::NullProcessHandle,
            ElevationHandoffError::NotSupported,
            ElevationHandoffError::SystemTime {
                source: std::time::UNIX_EPOCH
                    .duration_since(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1))
                    .unwrap_err(),
            },
        ];

        for err in variants {
            let s = err.to_string();
            assert!(!s.is_empty(), "empty Display for {err:?}");
            let first = s.chars().next().unwrap();
            assert!(
                first.is_ascii_lowercase() || first == '"',
                "Display for {err:?} must start with lowercase ASCII or debug-printed path, got {first:?}"
            );
            let last = s.chars().last().unwrap();
            assert!(
                !matches!(last, '.' | '!' | '?'),
                "Display for {err:?} must not end with '.', '!', or '?', got {last:?}"
            );
            assert!(
                !s.contains('{') && !s.contains('}'),
                "Display for {err:?} contains unresolved format braces: {s:?}"
            );
        }
    }
}
