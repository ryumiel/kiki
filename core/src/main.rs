mod context;
mod contracts;
mod ingest;
mod logging;
mod overlay;
mod rules;
mod tool_bridge;

fn main() {
    let ingest = ingest::IngestCoordinator::new();
    let snapshot = ingest.ingest_snapshot();

    let rules = rules::RuleEngine::new();
    let _outcomes = rules.evaluate(&snapshot);

    let tool_bridge = tool_bridge::ToolBridge::new();
    let _result = tool_bridge.execute(&snapshot, tool_bridge::ToolRequest::new("CORE.INIT"));

    let overlay = overlay::Overlay::new();
    overlay.render_card(overlay::OverlayCard::status(
        "Core Initialized",
        overlay::CardStatus::Executed,
    ));

    let logger = logging::EventLogger::new();
    logger.record("core_initialized");

    let _contract_version = contracts::CONTRACT_VERSION;
    let summary = snapshot.summary();
    println!(
        "Core ready: phase={:?}, radio_selected={}",
        summary.phase, summary.has_radio
    );
}
