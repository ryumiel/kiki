mod events;

pub use events::ToolLog;

pub struct EventLogger;

impl Default for EventLogger {
    fn default() -> Self {
        Self::new()
    }
}

impl EventLogger {
    pub fn new() -> Self {
        Self
    }

    pub fn record(&self, event: &str) {
        println!("LOG {}", event);
    }

    pub fn record_tool(&self, log: ToolLog<'_>) {
        let payload = events::format_tool_log(log);
        self.record(&payload);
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
