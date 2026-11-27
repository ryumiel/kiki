pub use kiki_core::intents::capabilities::CallabilityEntry;

use crate::tool_bridge::ToolBridge;
use kiki_api::world_model::ToolValidationContext;
use kiki_core::contracts;
use kiki_core::intents::catalog::{IntentCatalog, RecipientClass};

pub fn resolve_capabilities(
    catalog: &IntentCatalog,
    validation_ctx: &ToolValidationContext,
    bridge: &ToolBridge,
    recipient_class_filter: Option<RecipientClass>,
) -> Vec<CallabilityEntry> {
    let mut entries = Vec::new();

    for class in catalog.loaded_classes() {
        if recipient_class_filter.is_some() && recipient_class_filter != Some(class) {
            continue;
        }

        for intent in catalog.intents_for_class(class) {
            let blocked_reason = bridge.blocked_reason_for_intent(validation_ctx, &intent.id);
            let kind = if intent.id.starts_with("JESTER.") {
                "jester"
            } else {
                "comms"
            };

            entries.push(CallabilityEntry {
                id: intent.id.clone(),
                kind: kind.to_string(),
                recipient_class: Some(class),
                routing_category: intent.routing_category,
                callable: blocked_reason.is_none(),
                blocked_reason,
                cooldown_remaining_ms: bridge.cooldown_remaining_ms(&intent.id),
            });
        }
    }

    if recipient_class_filter.is_none() {
        for id in contracts::CHECKLIST_INTENTS {
            let blocked_reason = bridge.blocked_reason_for_intent(validation_ctx, id);
            entries.push(CallabilityEntry {
                id: id.to_string(),
                kind: "checklist".to_string(),
                recipient_class: None,
                routing_category: None,
                callable: blocked_reason.is_none(),
                blocked_reason,
                cooldown_remaining_ms: bridge.cooldown_remaining_ms(id),
            });
        }

        for id in contracts::SYSTEM_INTENTS {
            let blocked_reason = bridge.blocked_reason_for_intent(validation_ctx, id);
            entries.push(CallabilityEntry {
                id: id.to_string(),
                kind: "system".to_string(),
                recipient_class: None,
                routing_category: None,
                callable: blocked_reason.is_none(),
                blocked_reason,
                cooldown_remaining_ms: bridge.cooldown_remaining_ms(id),
            });
        }
    }

    entries.sort_by(|a, b| a.id.cmp(&b.id));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_api::world_model::{ActiveTx, ToolValidationContext};
    use kiki_core::context::FlightPhase;
    use std::sync::Arc;

    fn make_bridge() -> ToolBridge {
        let manifest_dir = std::env::current_dir().expect("test package directory");
        let catalog = Arc::new(
            IntentCatalog::load(&manifest_dir.join("../../contracts/intents"))
                .unwrap_or_else(|e| panic!("Failed to load intent catalog: {e}")),
        );
        ToolBridge::new(catalog)
    }

    fn validation_ctx(current_phase: FlightPhase) -> ToolValidationContext {
        ToolValidationContext {
            active_tx: ActiveTx::Radio(0),
            radio_freqs_khz: vec![251_000, 308_000],
            recipients_on_active_freq: vec![("Batumi Tower".to_string(), "ATC".to_string())],
            all_recipients: vec![],
            weight_on_wheels: Some(false),
            active_radio_is_intercom: false,
            current_phase,
            phase_confidence: 0.8,
            phase_gate_has_finite_lua_ias: true,
        }
    }

    fn entry_reason(entries: &[CallabilityEntry], id: &str) -> (bool, Option<String>) {
        let entry = entries
            .iter()
            .find(|entry| entry.id == id)
            .unwrap_or_else(|| panic!("{id} should be present"));
        (entry.callable, entry.blocked_reason.clone())
    }

    #[test]
    fn unsupported_carrier_intents_remain_visible_but_not_callable() {
        let bridge = make_bridge();
        let mut ctx = validation_ctx(FlightPhase::Approach);
        ctx.recipients_on_active_freq = vec![("Stennis".into(), "Carrier".into())];
        ctx.all_recipients = vec![("Stennis".into(), "Carrier".into(), Some(251_000))];

        for filter in [None, Some(RecipientClass::Carrier)] {
            let entries = resolve_capabilities(bridge.catalog(), &ctx, &bridge, filter);
            // The carrier radio context is usable for a mapped command.
            assert_eq!(
                entry_reason(&entries, "COMMS.CARRIER_COMMENCING"),
                (true, None)
            );
            for id in [
                "COMMS.CARRIER_BOLTER",
                "COMMS.CARRIER_WAVEOFF",
                "COMMS.CARRIER_DECLARE_EMERGENCY",
                "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
            ] {
                let entry = entries.iter().find(|entry| entry.id == id).unwrap();
                assert_eq!(entry.kind, "comms");
                assert_eq!(entry.recipient_class, Some(RecipientClass::Carrier));
                assert_eq!(
                    entry.routing_category,
                    Some(kiki_core::routing::RoutingCategory::Carrier)
                );
                assert!(!entry.callable, "{id}");
                assert_eq!(entry.blocked_reason.as_deref(), Some("NOT_IMPLEMENTED"));
            }
        }
    }

    #[test]
    fn capability_snapshot_reflects_phase_gating_from_tool_bridge() {
        let bridge = make_bridge();
        let catalog = bridge.catalog();

        let allowed = resolve_capabilities(
            catalog,
            &validation_ctx(FlightPhase::Approach),
            &bridge,
            None,
        );
        assert_eq!(
            entry_reason(&allowed, "COMMS.ATC_REQUEST_LANDING"),
            (true, None)
        );

        let blocked = resolve_capabilities(
            catalog,
            &validation_ctx(FlightPhase::Startup),
            &bridge,
            None,
        );
        assert_eq!(
            entry_reason(&blocked, "COMMS.ATC_REQUEST_LANDING"),
            (false, Some("PHASE_BLOCKED".to_string()))
        );
        assert_eq!(entry_reason(&blocked, "COMMS.ATC_INBOUND"), (true, None));
        assert_ne!(
            entry_reason(&blocked, "SYS.RESET_SEAT_POSITION").1,
            Some("PHASE_BLOCKED".to_string())
        );

        let blocked_alias = resolve_capabilities(
            catalog,
            &validation_ctx(FlightPhase::Enroute),
            &bridge,
            None,
        );
        assert_eq!(
            entry_reason(&blocked_alias, "COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF"),
            (false, Some("PHASE_BLOCKED".to_string()))
        );
    }
}
