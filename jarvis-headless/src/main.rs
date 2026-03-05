use std::sync::Arc;

use jarvis_platform::event_bus::{LoggingEventBus, RuntimeEventBus};
use jarvis_platform::headless::NullUxEventSink;
use jarvis_platform::ux_events::UxEventSink;
use jarvis_platform::wiring::RuntimeWiring;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    naval_aviation_core::logging::init_logging();

    let rt = tokio::runtime::Handle::current();
    let wiring = RuntimeWiring::new(rt)?;
    wiring.restore_settings();

    #[cfg(windows)]
    {
        if let Err(e) = wiring.wire_vr() {
            log::warn!("VR overlay failed to initialize: {e}");
        }
    }

    let event_sink: Arc<dyn UxEventSink> = Arc::new(NullUxEventSink);
    let event_bus: Arc<dyn RuntimeEventBus> = Arc::new(LoggingEventBus);
    wiring.start_services(event_sink, event_bus);

    if let Some(msg) = wiring.startup_speech_error_for_ui() {
        log::warn!("Speech pipeline warning: {msg}");
    }

    log::info!("Headless mode ready. Press Ctrl+C to stop.");
    tokio::signal::ctrl_c().await?;
    log::info!("Shutting down...");
    wiring.shutdown();
    Ok(())
}
