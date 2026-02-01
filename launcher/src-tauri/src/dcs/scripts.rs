use crate::overlay::events::{emit_event, OverlayEvent};
use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use windows::core::PCWSTR;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};

#[tauri::command]
pub fn install_vaicom_scripts() -> Result<String, String> {
    emit_event(OverlayEvent::Update {
        text: "Installing VAICOM scripts...".to_string(),
        duration: None,
    });
    let result = run_elevated_helper("install");
    match &result {
        Ok(msg) => emit_event(OverlayEvent::Update {
            text: format!("VAICOM Installed: {}", msg),
            duration: Some(5),
        }),
        Err(e) => emit_event(OverlayEvent::Update {
            text: format!("Installation Failed: {}", e),
            duration: Some(5),
        }),
    }
    result
}

#[tauri::command]
pub fn restore_dcs_scripts() -> Result<String, String> {
    emit_event(OverlayEvent::Update {
        text: "Restoring DCS scripts...".to_string(),
        duration: None,
    });
    let result = run_elevated_helper("restore");
    match &result {
        Ok(msg) => emit_event(OverlayEvent::Update {
            text: format!("Scripts Restored: {}", msg),
            duration: Some(5),
        }),
        Err(e) => emit_event(OverlayEvent::Update {
            text: format!("Restore Failed: {}", e),
            duration: Some(5),
        }),
    }
    result
}

fn run_elevated_helper(action: &str) -> Result<String, String> {
    let mut helper_path =
        std::env::current_exe().map_err(|e| format!("Failed to get current exe path: {}", e))?;
    helper_path.pop();
    helper_path.push("elevated-helper.exe");

    if !helper_path.exists() {
        let mut workspace_path = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_path_buf();

        if workspace_path.ends_with("src-tauri") {
            workspace_path.pop();
            workspace_path.pop();
        } else if workspace_path.ends_with("launcher") {
            workspace_path.pop();
        }

        let debug_path = workspace_path
            .join("target")
            .join("debug")
            .join("elevated-helper.exe");
        let release_path = workspace_path
            .join("target")
            .join("release")
            .join("elevated-helper.exe");

        if debug_path.exists() {
            helper_path = debug_path;
        } else if release_path.exists() {
            helper_path = release_path;
        } else {
            return Err(format!(
                "elevated-helper.exe not found. Looked in: {:?}, {:?}, {:?}",
                helper_path, debug_path, release_path
            ));
        }
    }

    let verb: Vec<u16> = OsStr::new("runas").encode_wide().chain(Some(0)).collect();
    let file: Vec<u16> = helper_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let params: Vec<u16> = OsStr::new(action).encode_wide().chain(Some(0)).collect();

    let mut info = SHELLEXECUTEINFOW::default();
    info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = PCWSTR(verb.as_ptr());
    info.lpFile = PCWSTR(file.as_ptr());
    info.lpParameters = PCWSTR(params.as_ptr());
    info.nShow = 5;

    unsafe {
        ShellExecuteExW(&mut info)
            .map_err(|e| format!("Failed to start elevated helper (UAC cancelled?): {}", e))?;

        if !info.hProcess.is_invalid() {
            let _ = WaitForSingleObject(info.hProcess, INFINITE);
            let _ = CloseHandle(info.hProcess);
        }
    }

    let temp_dir = std::env::var("TEMP").map_err(|_| "TEMP env var not found")?;
    let result_path = std::path::Path::new(&temp_dir).join("jarvis-elevated-result.json");

    if !result_path.exists() {
        return Err("Elevated helper completed but result file not found".to_string());
    }

    let result_json = fs::read_to_string(&result_path)
        .map_err(|e| format!("Failed to read result file: {}", e))?;

    let _ = fs::remove_file(&result_path);

    let result: serde_json::Value = serde_json::from_str(&result_json)
        .map_err(|e| format!("Failed to parse result JSON: {}", e))?;

    let success = result["success"].as_bool().unwrap_or(false);
    let message = result["message"].as_str().unwrap_or("Unknown result");

    if success {
        Ok(message.to_string())
    } else {
        Err(message.to_string())
    }
}
