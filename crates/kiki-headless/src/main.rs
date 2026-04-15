use std::sync::Arc;

use kiki_runtime::event_bus::{LoggingEventBus, RuntimeEventBus};
use kiki_runtime::headless::NullUxEventSink;
use kiki_runtime::ux_events::UxEventSink;
use kiki_runtime::wiring::RuntimeWiring;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    kiki_core::logging::init_logging();

    // Resolve the single process-scoped NetworkConfig at the edge.
    // Threaded into `RuntimeWiring::new` so every listener and handshake
    // in this headless process observes the same bind address and ports.
    let network = kiki_core::bootstrap::resolve_network_config();
    let rt = tokio::runtime::Handle::current();
    let wiring = RuntimeWiring::new(rt, network)?;
    wiring.restore_settings();

    #[cfg(windows)]
    {
        let _ = wiring.wire_vr();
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
