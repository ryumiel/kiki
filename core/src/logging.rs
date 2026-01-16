mod events;

pub use events::ToolLog;

pub struct EventLogger;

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
