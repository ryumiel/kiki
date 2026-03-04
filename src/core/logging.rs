mod events;

pub use events::{SessionEvent, SessionEventKind, ToolLog};

use crate::core::session_log::SessionLog;
use std::path::PathBuf;

pub struct EventLogger {
    log: Option<SessionLog>,
}

impl Default for EventLogger {
    fn default() -> Self {
        Self::new(None)
    }
}

impl EventLogger {
    pub fn new(session_dir: Option<PathBuf>) -> Self {
        let log = session_dir.and_then(|dir| {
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

    pub fn record(&self, event: &str) {
        println!("LOG {}", event);
    }

    pub fn record_tool(&self, log: ToolLog<'_>) {
        // Extract fields before format_tool_log consumes `log`
        let intent = log.intent.to_string();
        let executed = log.executed;
        let trace_id = log.trace_id.map(|s| s.to_string());

        let payload = events::format_tool_log(log);
        self.record(&payload);

        if let Some(ref session_log) = self.log {
            let event = SessionEvent::now(SessionEventKind::ToolExecuted {
                intent,
                executed,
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

/// Initialize the logging backend for the application.
///
/// Respects `RUST_LOG` env var for filtering. Defaults to `info` level.
/// Format: message only (matches existing println! conventions).
///
/// Called once by each binary entry point (Tauri launcher, headless CLI).
pub fn init_logging() {
    use std::io::Write;

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format(|buf, record| writeln!(buf, "{}", record.args()))
        .init();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("jarvis-event-logger-test-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn event_logger_none_works_without_panic() {
        let logger = EventLogger::new(None);
        logger.record("test event");
        logger.record_tool(ToolLog {
            intent: "TEST.INTENT",
            executed: true,
            blocked_reason: None,
            trace_id: None,
        });
        // No panic = success
    }

    #[test]
    fn event_logger_with_session_dir_writes_to_file() {
        let dir = make_temp_dir();
        let logger = EventLogger::new(Some(dir.clone()));
        logger.record_tool(ToolLog {
            intent: "COMMS.FOO",
            executed: true,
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
}
