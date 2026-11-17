use crate::session_log::SessionLog;
use std::path::PathBuf;

use super::events;
use super::{SessionEvent, SessionEventKind, ToolLog};

pub struct EventLogger {
    log: Option<SessionLog>,
}

impl Default for EventLogger {
    fn default() -> Self {
        Self::new(None)
    }
}

impl EventLogger {
    /// Create a logger backed by a new session file when a captured directory is supplied.
    ///
    /// Missing ancestors of the supplied session directory are created before the session file.
    /// A preparation or file-creation error is diagnostic-only so startup and console logging
    /// remain available without persisted session events.
    pub fn new(session_dir: Option<PathBuf>) -> Self {
        let log = session_dir.and_then(|dir| {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                eprintln!("[EventLogger] Failed to prepare session log directory: {e}");
                return None;
            }

            match SessionLog::create(&dir) {
                Ok(l) => Some(l),
                Err(e) => {
                    eprintln!("[EventLogger] Failed to create session log: {e}");
                    None
                }
            }
        });
        Self { log }
    }

    #[cfg(any(target_os = "macos", windows))]
    pub fn current_session_reader(&self) -> Option<std::fs::File> {
        self.log.as_ref()?.reader().ok()
    }

    pub fn record(&self, event: &str) {
        println!("LOG {}", event);
    }

    pub fn record_tool(&self, log: ToolLog<'_>) {
        // Extract fields before format_tool_log consumes `log`
        let intent = log.intent.to_string();
        let executed = log.executed;
        let outcome = log.outcome.clone();
        let blocked_reason = log.blocked_reason.map(str::to_string);
        let trace_id = log.trace_id.map(|s| s.to_string());

        let payload = events::format_tool_log(log);
        self.record(&payload);

        if let Some(ref session_log) = self.log {
            let event = SessionEvent::now(SessionEventKind::ToolExecuted {
                intent,
                executed,
                outcome,
                blocked_reason,
                trace_id,
            });
            if let Err(e) = session_log.append(&event) {
                eprintln!("[EventLogger] Failed to write session event: {e}");
            }
        }
    }

    pub fn record_error(&self, message: &str) {
        eprintln!("ERROR {}", message);

        if let Some(ref session_log) = self.log {
            let event = SessionEvent::now(SessionEventKind::Error {
                message: message.to_string(),
            });
            if let Err(e) = session_log.append(&event) {
                eprintln!("[EventLogger] Failed to write session event: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// Create an isolated per-test temp dir (auto-removed on drop).
    ///
    /// Bind the return value to a named local; `let _ = ...` drops (and deletes) it immediately.
    fn make_temp_dir() -> TempDir {
        TempDir::with_prefix("kiki-event-logger-test-").unwrap()
    }

    #[test]
    fn event_logger_none_works_without_panic() {
        let logger = EventLogger::new(None);
        logger.record("test event");
        logger.record_tool(ToolLog {
            intent: "TEST.INTENT",
            executed: true,
            outcome: None,
            blocked_reason: None,
            trace_id: None,
        });
        // No panic = success
    }

    #[test]
    fn event_logger_with_session_dir_writes_to_file() {
        let root = make_temp_dir();
        let dir = root.path().join("data").join("sessions");
        assert!(!dir.exists());

        let logger = EventLogger::new(Some(dir.clone()));
        logger.record_tool(ToolLog {
            intent: "COMMS.FOO",
            executed: true,
            outcome: None,
            blocked_reason: None,
            trace_id: Some("trace-abc"),
        });

        let files: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(files.len(), 1, "one session log file should be created");

        let content = std::fs::read_to_string(files[0].path()).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 1);
        let parsed: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
        assert_eq!(parsed["kind"], "ToolExecuted");
        assert_eq!(parsed["intent"], "COMMS.FOO");
    }

    #[test]
    fn event_logger_preserves_obstructing_session_ancestor() {
        let root = make_temp_dir();
        let obstacle = root.path().join("data");
        std::fs::write(&obstacle, "keep this file").unwrap();
        let session_dir = obstacle.join("sessions");

        let logger = EventLogger::new(Some(session_dir.clone()));
        logger.record_error("storage unavailable");

        assert!(obstacle.is_file());
        assert_eq!(
            std::fs::read_to_string(&obstacle).unwrap(),
            "keep this file"
        );
        assert!(
            !session_dir.exists(),
            "a failed preparation must not replace the obstructing file"
        );
    }
}
