mod checklists;
mod context;
mod contracts;
mod ingest;
mod logging;
mod overlay;
mod rules;
mod sim;
mod tool_bridge;
mod transport;

fn main() {
    let ingest = ingest::IngestCoordinator::new();
    let snapshot = ingest.ingest_snapshot();

    let _checklists = checklists::load_definitions();
    let _harness_outcomes = sim::run_snapshot_harness();

    let mut rules = rules::RuleEngine::new();
    let _outcomes = rules.evaluate(&snapshot);

    let tool_bridge = tool_bridge::ToolBridge::new();
    let tool_request = contracts::ToolRequest {
        version: contracts::CONTRACT_VERSION.to_string(),
        intent: "SYS.RESET_SEAT_POSITION".to_string(),
        payload: None,
        context_id: "local".to_string(),
        trace_id: None,
        timestamp: None,
    };
    let _result = tool_bridge.execute(&snapshot, tool_request);

    let overlay = overlay::Overlay::new();
    overlay.render_card(overlay::OverlayCard::executed(
        "System",
        "SYS.RESET_SEAT_POSITION",
    ));
    overlay.render_subtitle("Core initialized", contracts::OverlaySeverity::Info);

    if let Ok(agent_client) = transport::AgentClient::new("ws://127.0.0.1:7210") {
        if let Ok(mut session) = agent_client.open_session() {
            let _ = session.send_transcript("Texaco, Sniper 3, request refuel");
            if let Ok(tool_request) = session.receive_tool_request() {
                let intent = tool_request.intent.clone();
                let response = tool_bridge.execute(&snapshot, tool_request);
                if response.executed {
                    overlay.render_card(overlay::OverlayCard::executed("Agent", &intent));
                } else if let Some(reason) = response.blocked_reason.as_deref() {
                    overlay.render_card(overlay::OverlayCard::blocked("Agent", &intent, reason));
                }
                let _ = session.send_tool_response(response);
            }
        }
    }

    let logger = logging::EventLogger::new();
    logger.record("core_initialized");

    let _contract_version = contracts::CONTRACT_VERSION;
    let summary = snapshot.summary();
    println!(
        "Core ready: phase={:?}, confidence={:.2}, radio_selected={}",
        summary.phase, summary.phase_confidence, summary.has_radio
    );
}
