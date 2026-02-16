//! Platform detection utilities for the launcher.
//!
//! Keep in sync with `jarvis_utils::backup::wsl::is_wsl()`.

/// Detect WSL markers in /proc/version content.
/// This is the testable pure function — no I/O, fully deterministic.
#[allow(dead_code)]
pub fn is_wsl_from_proc_content(content: &str) -> bool {
    let lower = content.to_lowercase();
    lower.contains("microsoft") || lower.contains("wsl")
}

/// Detect if running inside Windows Subsystem for Linux.
/// Reads `/proc/version` and delegates to `is_wsl_from_proc_content`.
#[allow(dead_code)]
pub fn is_wsl() -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(content) = std::fs::read_to_string("/proc/version") {
            return is_wsl_from_proc_content(&content);
        }
    }
    false
}

/// Check if system tray is likely functional based on D-Bus availability.
/// Pure function accepting the env var value for testability.
/// Returns true if D-Bus session bus address is present (tray likely works).
#[cfg(target_os = "linux")]
pub fn is_tray_functional(dbus_session_bus: Option<&str>) -> bool {
    dbus_session_bus.is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wsl_detection_microsoft() {
        let content =
            "Linux version 5.15.90.1-microsoft-standard-WSL2 #1 SMP Fri Jan 27 02:56:13 UTC 2023";
        assert!(is_wsl_from_proc_content(content));
    }

    #[test]
    fn test_wsl_detection_wsl() {
        let content =
            "Linux version 5.10.16.3-microsoft-standard #1 SMP Wed May 12 00:21:55 UTC 2021";
        assert!(is_wsl_from_proc_content(content));
    }

    #[test]
    fn test_wsl_detection_native() {
        let content = "Linux version 6.1.0-17-generic (buildd@lcy02-amd64-030) (gcc-12 (Debian 12.2.0-14) 12.2.0, GNU ld (GNU Binutils for Debian) 2.40) #17-Ubuntu SMP PREEMPT_DYNAMIC Fri Nov  3 13:26:08 UTC 2023";
        assert!(!is_wsl_from_proc_content(content));
    }

    #[test]
    fn test_wsl_detection_empty() {
        assert!(!is_wsl_from_proc_content(""));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_tray_functional_with_dbus() {
        assert!(is_tray_functional(Some("unix:path=/run/user/1000/bus")));
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn test_tray_functional_without_dbus() {
        assert!(!is_tray_functional(None));
    }

    #[test]
    fn test_is_wsl_smoke() {
        // Smoke test: just call it, no assertion
        // (same pattern as jarvis-utils)
        let _ = is_wsl();
    }
}
