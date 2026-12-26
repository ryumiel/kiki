use log::info;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use kiki_api::world_model::{ActiveTx, ToolValidationContext};
use kiki_core::contracts;
use kiki_core::intents::catalog::{IntentCatalog, IntentEntry};

pub(crate) fn normalize_checklist_intent(intent: &str) -> String {
    intent
        .strip_prefix("CHECKLIST.")
        .map(|suffix| format!("CHK.{suffix}"))
        .unwrap_or_else(|| intent.to_string())
}

pub struct SystemConfig {
    pub kill_switch_enabled: bool,
    pub cooldowns: HashMap<String, Duration>,
}

impl Default for SystemConfig {
    fn default() -> Self {
        let mut cooldowns = HashMap::new();
        cooldowns.insert(
            "SYS.RESET_SEAT_POSITION".to_string(),
            Duration::from_secs(5),
        );
        cooldowns.insert(
            "SYS.TOGGLE_PERF_OVERLAY".to_string(),
            Duration::from_secs(1),
        );

        Self {
            kill_switch_enabled: false,
            cooldowns,
        }
    }
}

pub struct ToolBridge {
    config: SystemConfig,
    last_execution: HashMap<String, Instant>,
    catalog: Arc<IntentCatalog>,
}

impl ToolBridge {
    pub fn new(catalog: Arc<IntentCatalog>) -> Self {
        Self {
            config: SystemConfig::default(),
            last_execution: HashMap::new(),
            catalog,
        }
    }

    pub fn catalog(&self) -> &IntentCatalog {
        &self.catalog
    }

    pub fn set_kill_switch(&mut self, enabled: bool) {
        self.config.kill_switch_enabled = enabled;
    }

    pub fn execute(
        &mut self,
        ctx: &ToolValidationContext,
        request: contracts::ToolRequest,
    ) -> contracts::ToolResponse {
        self.execute_with_audience(ctx, request, None)
    }

    pub(crate) fn execute_with_audience(
        &mut self,
        ctx: &ToolValidationContext,
        request: contracts::ToolRequest,
        audience: Option<kiki_core::routing::CommAudience>,
    ) -> contracts::ToolResponse {
        let normalized_intent = normalize_checklist_intent(&request.intent);
        let normalized = normalized_request(&request, &normalized_intent);
        let mut blocked_reason = self.blocked_reason_for_request(ctx, &normalized);

        if blocked_reason.is_none() && audience == Some(kiki_core::routing::CommAudience::OwnFlight)
        {
            let category = self
                .catalog
                .find_by_id(&normalized.intent)
                .and_then(|intent| intent.routing_category);
            if category != Some(kiki_core::intents::catalog::RoutingCategory::Wingman)
                || recipient_from_payload(&normalized).is_some()
            {
                blocked_reason = Some("RECIPIENT_MISMATCH".into());
            } else if !ctx
                .recipients_on_active_freq
                .iter()
                .any(|(_, category)| category.eq_ignore_ascii_case("Flight"))
            {
                blocked_reason = Some("FREQ_NO_RECIPIENT".into());
            }
        }

        if blocked_reason.is_none() && normalized.intent.starts_with("SYS.") {
            blocked_reason = self.execute_system_action(&normalized.intent);
        }

        let executed = blocked_reason.is_none();

        contracts::ToolResponse {
            outcome: None,
            version: request.version,
            executed,
            blocked_reason,
            suggestions: None,
            trace_id: request.trace_id,
            timestamp: request.timestamp,
        }
    }

    pub fn blocked_reason_for_intent(
        &self,
        ctx: &ToolValidationContext,
        intent: &str,
    ) -> Option<String> {
        let normalized_intent = normalize_checklist_intent(intent);
        let request = contracts::ToolRequest {
            expected_context: None,
            version: contracts::CONTRACT_VERSION.to_string(),
            intent: normalized_intent,
            payload: None,
            context_id: "capabilities".to_string(),
            trace_id: None,
            timestamp: None,
        };
        self.blocked_reason_for_request(ctx, &request)
    }

    pub fn blocked_reason_for_request(
        &self,
        ctx: &ToolValidationContext,
        request: &contracts::ToolRequest,
    ) -> Option<String> {
        if request.intent.starts_with("COMMS.") {
            self.evaluate_comms(ctx, request)
        } else if request.intent.starts_with("SYS.") {
            if contracts::SYSTEM_INTENTS.contains(&request.intent.as_str()) {
                self.evaluate_system(request)
            } else {
                Some("INTENT_UNKNOWN".to_string())
            }
        } else if request.intent.starts_with("CHK.") {
            if contracts::CHECKLIST_INTENTS.contains(&request.intent.as_str()) {
                None
            } else {
                Some("INTENT_UNKNOWN".to_string())
            }
        } else if request.intent.starts_with("JESTER.") {
            if self.catalog.find_by_id(&request.intent).is_some() {
                self.evaluate_jester(ctx, request)
            } else {
                Some("INTENT_UNKNOWN".to_string())
            }
        } else {
            Some("INTENT_UNKNOWN".to_string())
        }
    }

    pub fn cooldown_remaining_ms(&self, intent: &str) -> Option<u64> {
        let cooldown = self.config.cooldowns.get(intent)?;
        let last = self.last_execution.get(intent)?;
        let elapsed = last.elapsed();
        if elapsed >= *cooldown {
            return Some(0);
        }

        let remaining = cooldown.saturating_sub(elapsed).as_millis();
        Some(remaining as u64)
    }

    fn evaluate_comms(
        &self,
        ctx: &ToolValidationContext,
        request: &contracts::ToolRequest,
    ) -> Option<String> {
        let intent = match self.catalog.find_by_id(&request.intent) {
            Some(intent) => intent,
            None => return Some("INTENT_UNKNOWN".to_string()),
        };

        // Recognized commands without a verified wire mapping must not enter
        // the execution queue, including through the CLI validation bypass.
        if intent.vaicom_message_key.is_none() || intent.vaicom_message_id.is_none() {
            return Some("NOT_IMPLEMENTED".to_string());
        }

        if request.context_id == "cli" {
            return None;
        }

        let input = resolve_input_source(request, ctx);

        if intent.routing_category == Some(kiki_core::intents::catalog::RoutingCategory::Ground) {
            if input != InputSource::Ics {
                return Some("WRONG_INPUT".to_string());
            }
            if ctx.weight_on_wheels != Some(true) {
                return Some("GROUND_ONLY".to_string());
            }
            return self.evaluate_phase_gate(ctx, intent);
        }

        let blocked_reason = match input {
            InputSource::Radio => {
                if let Some(recipient_name) = recipient_from_payload(request) {
                    self.validate_with_recipient(ctx, intent, recipient_name)
                } else {
                    self.validate_from_active_radio(ctx, intent)
                }
            }
            InputSource::Ics => Some("WRONG_INPUT".to_string()),
            InputSource::None => Some("RADIO_NOT_ACTIVE".to_string()),
        };

        blocked_reason.or_else(|| self.evaluate_phase_gate(ctx, intent))
    }

    fn validate_with_recipient(
        &self,
        ctx: &ToolValidationContext,
        intent: &IntentEntry,
        recipient_name: &str,
    ) -> Option<String> {
        let recipient = ctx
            .all_recipients
            .iter()
            .find(|(callsign, _, _)| callsign.eq_ignore_ascii_case(recipient_name));

        let (_, recipient_category, _) = match recipient {
            Some(recipient) => recipient,
            None => return Some("RECIPIENT_NOT_AVAILABLE".to_string()),
        };

        if !is_category_compatible(intent.routing_category, recipient_category) {
            return Some("RECIPIENT_MISMATCH".to_string());
        }

        // WorldModel provides one entry per primary/alternate frequency.
        // Keep the resolved recipient category and inspect all its channels.
        let mut frequencies = ctx
            .all_recipients
            .iter()
            .filter(|(name, category, _)| {
                name.eq_ignore_ascii_case(recipient_name)
                    && category.eq_ignore_ascii_case(recipient_category)
            })
            .filter_map(|(_, _, frequency)| *frequency)
            .peekable();
        if frequencies.peek().is_some()
            && !frequencies.any(|frequency| ctx.any_radio_tuned_to_khz(frequency))
        {
            return Some("RADIO_NOT_TUNED".to_string());
        }

        None
    }

    fn validate_from_active_radio(
        &self,
        ctx: &ToolValidationContext,
        intent: &IntentEntry,
    ) -> Option<String> {
        if ctx.recipients_on_active_freq.is_empty() {
            return Some("FREQ_NO_RECIPIENT".to_string());
        }

        let compatible = ctx
            .recipients_on_active_freq
            .iter()
            .any(|(_, category)| is_category_compatible(intent.routing_category, category));

        if !compatible {
            return Some("RECIPIENT_MISMATCH".to_string());
        }

        None
    }

    fn evaluate_system(&self, request: &contracts::ToolRequest) -> Option<String> {
        if self.config.kill_switch_enabled {
            return Some("KILL_SWITCH_ENABLED".to_string());
        }

        if let Some(cooldown) = self.config.cooldowns.get(&request.intent) {
            if let Some(last) = self.last_execution.get(&request.intent) {
                if last.elapsed() < *cooldown {
                    return Some("COOLDOWN_ACTIVE".to_string());
                }
            }
        }

        None
    }

    fn execute_system_action(&mut self, intent: &str) -> Option<String> {
        let result = match intent {
            "SYS.RESET_SEAT_POSITION" => self.execute_seat_reset(),
            "SYS.TOGGLE_PERF_OVERLAY" => self.execute_overlay_toggle(),
            _ => Some("NOT_IMPLEMENTED".to_string()),
        };

        if result.is_none() {
            self.last_execution
                .insert(intent.to_string(), Instant::now());
        }

        result
    }

    fn evaluate_jester(
        &self,
        ctx: &ToolValidationContext,
        request: &contracts::ToolRequest,
    ) -> Option<String> {
        if request.context_id == "cli" {
            return None;
        }

        let input = resolve_input_source(request, ctx);
        if input != InputSource::Ics {
            return Some("WRONG_INPUT".to_string());
        }

        self.catalog
            .find_by_id(&request.intent)
            .and_then(|intent| self.evaluate_phase_gate(ctx, intent))
    }

    fn evaluate_phase_gate(
        &self,
        ctx: &ToolValidationContext,
        intent: &IntentEntry,
    ) -> Option<String> {
        let allowed_phases = intent.allowed_phases.as_ref()?;
        if !ctx.phase_confidence.is_finite() || ctx.phase_confidence < 0.5 {
            return None;
        }
        if !ctx.phase_gate_has_finite_lua_ias {
            return None;
        }
        if allowed_phases.contains(&ctx.current_phase) {
            return None;
        }
        Some("PHASE_BLOCKED".to_string())
    }

    fn execute_seat_reset(&self) -> Option<String> {
        #[cfg(windows)]
        {
            use winapi::um::winuser::{keybd_event, KEYEVENTF_KEYUP, VK_F12};
            unsafe {
                keybd_event(VK_F12 as u8, 0, 0, 0);
                std::thread::sleep(std::time::Duration::from_millis(50));
                keybd_event(VK_F12 as u8, 0, KEYEVENTF_KEYUP, 0);
            }
            info!("Executed seat reset (F12)");
            None
        }
        #[cfg(not(windows))]
        {
            info!("Seat reset not implemented on this platform");
            Some("NOT_IMPLEMENTED".to_string())
        }
    }

    fn execute_overlay_toggle(&self) -> Option<String> {
        info!("Overlay toggle requested (IPC to desktop client)");
        None
    }

    #[cfg(test)]
    pub fn clear_cooldowns(&mut self) {
        self.last_execution.clear();
    }
}

fn normalized_request(
    request: &contracts::ToolRequest,
    normalized_intent: &str,
) -> contracts::ToolRequest {
    contracts::ToolRequest {
        expected_context: None,
        version: request.version.clone(),
        intent: normalized_intent.to_string(),
        payload: request.payload.clone(),
        context_id: request.context_id.clone(),
        trace_id: request.trace_id.clone(),
        timestamp: request.timestamp.clone(),
    }
}

impl Default for ToolBridge {
    fn default() -> Self {
        let catalog = Arc::new(
            IntentCatalog::load(std::path::Path::new("contracts/intents"))
                .or_else(|_| IntentCatalog::load(std::path::Path::new("../contracts/intents")))
                .or_else(|_| IntentCatalog::load(std::path::Path::new("../../contracts/intents")))
                .unwrap_or_else(|_| {
                    IntentCatalog::load(std::path::Path::new("nonexistent")).unwrap()
                }),
        );
        Self::new(catalog)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputSource {
    Radio,
    Ics,
    None,
}

fn resolve_input_source(
    request: &contracts::ToolRequest,
    ctx: &ToolValidationContext,
) -> InputSource {
    if let Some(input) = request
        .payload
        .as_ref()
        .and_then(|payload| payload.get("input"))
        .and_then(|value| value.as_str())
    {
        return match input {
            "radio" => InputSource::Radio,
            "ics" => InputSource::Ics,
            _ => InputSource::None,
        };
    }

    match ctx.active_tx {
        ActiveTx::Radio(_) => {
            if ctx.active_radio_is_intercom {
                InputSource::Ics
            } else {
                InputSource::Radio
            }
        }
        ActiveTx::None => InputSource::None,
    }
}

fn recipient_from_payload(request: &contracts::ToolRequest) -> Option<&str> {
    request
        .payload
        .as_ref()
        .and_then(|payload| payload.get("recipient"))
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
}

fn is_category_compatible(
    intent_category: Option<kiki_core::intents::catalog::RoutingCategory>,
    vaicom_reccat: &str,
) -> bool {
    match intent_category {
        Some(cat) => cat.is_compatible_with_reccat(vaicom_reccat),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_api::world_model::ActiveTx;
    use kiki_core::context::FlightPhase;

    fn make_bridge() -> ToolBridge {
        let manifest_dir = std::env::current_dir().expect("test package directory");
        let catalog = Arc::new(
            IntentCatalog::load(&manifest_dir.join("../../contracts/intents"))
                .unwrap_or_else(|e| panic!("Failed to load intent catalog: {e}")),
        );
        ToolBridge::new(catalog)
    }

    fn make_request(intent: &str) -> contracts::ToolRequest {
        contracts::ToolRequest {
            expected_context: None,
            version: contracts::CONTRACT_VERSION.to_string(),
            intent: intent.to_string(),
            payload: None,
            context_id: "test".to_string(),
            trace_id: Some("trace-123".to_string()),
            timestamp: Some("2024-01-01T00:00:00Z".to_string()),
        }
    }

    #[test]
    fn checklist_alias_and_canonical_intent_pass_bridge_validation() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::None, &[], &[], &[], None);
        for intent in ["CHECKLIST.LANDING", "CHK.LANDING"] {
            assert_eq!(bridge.blocked_reason_for_intent(&ctx, intent), None);
            assert!(bridge.execute(&ctx, make_request(intent)).executed);
        }
    }

    fn make_request_with_context(intent: &str, context_id: &str) -> contracts::ToolRequest {
        contracts::ToolRequest {
            expected_context: None,
            context_id: context_id.to_string(),
            ..make_request(intent)
        }
    }

    fn test_ctx(
        active_tx: ActiveTx,
        radio_freqs: &[u32],
        recipients_on_freq: &[(&str, &str)],
        all_recipients: &[(&str, &str, Option<u32>)],
        wow: Option<bool>,
    ) -> ToolValidationContext {
        ToolValidationContext {
            active_tx,
            radio_freqs_khz: radio_freqs.to_vec(),
            recipients_on_active_freq: recipients_on_freq
                .iter()
                .map(|(callsign, category)| (callsign.to_string(), category.to_string()))
                .collect(),
            all_recipients: all_recipients
                .iter()
                .map(|(callsign, category, freq)| {
                    (callsign.to_string(), category.to_string(), *freq)
                })
                .collect(),
            weight_on_wheels: wow,
            active_radio_is_intercom: false,
            current_phase: FlightPhase::Enroute,
            phase_confidence: 0.8,
            phase_gate_has_finite_lua_ias: true,
        }
    }

    fn test_ctx_with_phase(
        active_tx: ActiveTx,
        radio_freqs: &[u32],
        recipients_on_freq: &[(&str, &str)],
        all_recipients: &[(&str, &str, Option<u32>)],
        wow: Option<bool>,
        current_phase: FlightPhase,
        phase_confidence: f32,
    ) -> ToolValidationContext {
        ToolValidationContext {
            current_phase,
            phase_confidence,
            ..test_ctx(
                active_tx,
                radio_freqs,
                recipients_on_freq,
                all_recipients,
                wow,
            )
        }
    }

    #[test]
    fn unknown_intent_is_blocked_as_intent_unknown() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::Radio(0), &[], &[], &[], Some(false));
        let request = make_request("UNKNOWN.INTENT");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(response.blocked_reason, Some("INTENT_UNKNOWN".to_string()));
    }

    #[test]
    fn recognized_unmapped_commands_are_blocked_for_requests_and_capabilities() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::None, &[], &[], &[], Some(false));
        for intent in [
            "COMMS.CARRIER_BOLTER",
            "COMMS.CARRIER_WAVEOFF",
            "COMMS.CARRIER_DECLARE_EMERGENCY",
            "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
        ] {
            assert_eq!(
                bridge.blocked_reason_for_intent(&ctx, intent).as_deref(),
                Some("NOT_IMPLEMENTED")
            );
            for context in ["test", "cli"] {
                let response = bridge.execute(&ctx, make_request_with_context(intent, context));
                assert!(!response.executed, "{intent}");
                assert_eq!(response.blocked_reason.as_deref(), Some("NOT_IMPLEMENTED"));
            }
        }
    }

    #[test]
    fn rio_valid_recipient_with_matching_category_executes() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::None,
            &[265_000],
            &[],
            &[("Texaco", "Tanker", Some(265_000))],
            Some(false),
        );
        let mut request = make_request("COMMS.TANKER_REQUEST_REFUEL");
        request.payload = Some(serde_json::json!({ "recipient": "Texaco", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn rio_unknown_recipient_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::None,
            &[265_000],
            &[],
            &[("Texaco", "Tanker", Some(265_000))],
            Some(false),
        );
        let mut request = make_request("COMMS.TANKER_REQUEST_REFUEL");
        request.payload = Some(serde_json::json!({ "recipient": "Unknown", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RECIPIENT_NOT_AVAILABLE".to_string())
        );
    }

    #[test]
    fn rio_recipient_with_wrong_category_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::None,
            &[251_000],
            &[],
            &[("Batumi Tower", "ATC", Some(251_000))],
            Some(false),
        );
        let mut request = make_request("COMMS.AWACS_PICTURE");
        request.payload =
            Some(serde_json::json!({ "recipient": "Batumi Tower", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RECIPIENT_MISMATCH".to_string())
        );
    }

    #[test]
    fn rio_recipient_with_no_radio_tuned_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::None,
            &[251_000],
            &[],
            &[("Texaco", "Tanker", Some(265_000))],
            Some(false),
        );
        let mut request = make_request("COMMS.TANKER_REQUEST_REFUEL");
        request.payload = Some(serde_json::json!({ "recipient": "Texaco", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(response.blocked_reason, Some("RADIO_NOT_TUNED".to_string()));
    }

    #[test]
    fn desktop_ptt_active_freq_match_and_category_match_executes() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::Radio(1),
            &[265_000],
            &[("Texaco", "Tanker")],
            &[],
            Some(false),
        );
        let request = make_request("COMMS.TANKER_REQUEST_REFUEL");

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn recipient_alternate_frequency_admission_stays_category_scoped() {
        for primary in [Some(3_950), None] {
            for (radio, allowed) in [(125_000, true), (126_000, false)] {
                let mut bridge = make_bridge();
                let ctx = test_ctx_with_phase(
                    ActiveTx::None,
                    &[radio],
                    &[],
                    &[
                        ("Khanskaya", "ATC", primary),
                        ("KHANSKAYA", "ATC", Some(125_000)),
                        ("Khanskaya", "AWACS", Some(126_000)),
                    ],
                    Some(true),
                    FlightPhase::Taxi,
                    0.8,
                );
                let mut request = make_request("COMMS.ATC_REQUEST_TAKEOFF");
                request.payload =
                    Some(serde_json::json!({"recipient":"khanskaya", "input":"radio"}));
                let response = bridge.execute(&ctx, request);
                assert_eq!(response.executed, allowed, "{response:?}");
                assert_eq!(
                    response.blocked_reason.as_deref(),
                    if allowed {
                        None
                    } else {
                        Some("RADIO_NOT_TUNED")
                    }
                );
            }
        }
    }

    #[test]
    fn desktop_ptt_active_with_no_recipient_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::Radio(0), &[251_000], &[], &[], Some(false));
        let request = make_request("COMMS.ATC_INBOUND");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("FREQ_NO_RECIPIENT".to_string())
        );
    }

    #[test]
    fn desktop_ptt_active_with_category_mismatch_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::Radio(0),
            &[251_000],
            &[("Batumi Tower", "ATC")],
            &[],
            Some(false),
        );
        let request = make_request("COMMS.AWACS_PICTURE");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RECIPIENT_MISMATCH".to_string())
        );
    }

    #[test]
    fn desktop_without_ptt_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::None, &[251_000], &[], &[], Some(false));
        let request = make_request("COMMS.ATC_INBOUND");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RADIO_NOT_ACTIVE".to_string())
        );
    }

    #[test]
    fn jester_on_ics_executes() {
        let mut bridge = make_bridge();
        let mut ctx = test_ctx(ActiveTx::Radio(2), &[], &[], &[], Some(false));
        ctx.active_radio_is_intercom = true;
        let request = make_request("JESTER.RADAR_TWS");

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn jester_on_radio_is_blocked_wrong_input() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::Radio(0), &[251_000], &[], &[], Some(false));
        let request = make_request("JESTER.RADAR_TWS");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(response.blocked_reason, Some("WRONG_INPUT".to_string()));
    }

    #[test]
    fn ground_on_ics_with_weight_on_wheels_executes() {
        let mut bridge = make_bridge();
        let mut ctx = test_ctx(ActiveTx::Radio(2), &[], &[], &[], Some(true));
        ctx.active_radio_is_intercom = true;
        let request = make_request("COMMS.GROUND_POWER_ON");

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn ground_on_ics_when_airborne_is_blocked() {
        let mut bridge = make_bridge();
        let mut ctx = test_ctx(ActiveTx::Radio(2), &[], &[], &[], Some(false));
        ctx.active_radio_is_intercom = true;
        let request = make_request("COMMS.GROUND_POWER_ON");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(response.blocked_reason, Some("GROUND_ONLY".to_string()));
    }

    #[test]
    fn ground_on_radio_is_blocked_wrong_input() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::Radio(0), &[251_000], &[], &[], Some(true));
        let request = make_request("COMMS.GROUND_POWER_ON");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(response.blocked_reason, Some("WRONG_INPUT".to_string()));
    }

    #[test]
    fn cli_context_bypasses_validation() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::None, &[], &[], &[], Some(false));
        let request = make_request_with_context("COMMS.ATC_INBOUND", "cli");

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn checklist_intents_remain_allowed() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::None, &[], &[], &[], Some(false));
        let request = make_request("CHK.LANDING");

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
    }

    #[test]
    fn system_kill_switch_behavior_is_unchanged() {
        let mut bridge = make_bridge();
        bridge.set_kill_switch(true);
        let ctx = test_ctx(ActiveTx::Radio(0), &[], &[], &[], Some(false));
        let request = make_request("SYS.RESET_SEAT_POSITION");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("KILL_SWITCH_ENABLED".to_string())
        );
    }

    #[test]
    fn system_cooldown_behavior_is_unchanged() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(ActiveTx::Radio(0), &[], &[], &[], Some(false));

        let response1 = bridge.execute(&ctx, make_request("SYS.TOGGLE_PERF_OVERLAY"));
        assert!(response1.executed);

        let response2 = bridge.execute(&ctx, make_request("SYS.TOGGLE_PERF_OVERLAY"));
        assert!(!response2.executed);
        assert_eq!(
            response2.blocked_reason,
            Some("COOLDOWN_ACTIVE".to_string())
        );
    }

    #[test]
    fn phase_gating_rollout_intents_allow_and_block_expected_phases() {
        let mut bridge = make_bridge();

        let cases = [
            (
                "COMMS.ATC_REQUEST_TAXI_TO_RUNWAY",
                vec![FlightPhase::Startup, FlightPhase::Taxi],
                FlightPhase::Enroute,
                "ATC",
                251_000,
            ),
            (
                "COMMS.ATC_REQUEST_TAXI_FOR_TAKEOFF",
                vec![FlightPhase::Startup, FlightPhase::Taxi],
                FlightPhase::Enroute,
                "ATC",
                251_000,
            ),
            (
                "COMMS.ATC_REQUEST_TAKEOFF",
                vec![
                    FlightPhase::Startup,
                    FlightPhase::Taxi,
                    FlightPhase::Takeoff,
                ],
                FlightPhase::Approach,
                "ATC",
                251_000,
            ),
            (
                "COMMS.ATC_TOWER_REQUEST_TAKEOFF",
                vec![
                    FlightPhase::Startup,
                    FlightPhase::Taxi,
                    FlightPhase::Takeoff,
                ],
                FlightPhase::Approach,
                "ATC",
                251_000,
            ),
            (
                "COMMS.ATC_REQUEST_LANDING",
                vec![FlightPhase::Approach, FlightPhase::Landing],
                FlightPhase::Startup,
                "ATC",
                251_000,
            ),
            (
                "COMMS.BALL_CALL",
                vec![FlightPhase::Approach, FlightPhase::Landing],
                FlightPhase::Taxi,
                "Carrier",
                308_000,
            ),
            (
                "COMMS.CARRIER_CALL_BALL",
                vec![FlightPhase::Approach, FlightPhase::Landing],
                FlightPhase::Taxi,
                "Carrier",
                308_000,
            ),
        ];

        for (intent, allowed, blocked_phase, category, freq) in cases {
            for allowed_phase in allowed {
                let ctx = test_ctx_with_phase(
                    ActiveTx::Radio(0),
                    &[freq],
                    &[("Recipient", category)],
                    &[],
                    Some(false),
                    allowed_phase,
                    0.8,
                );
                let response = bridge.execute(&ctx, make_request(intent));
                assert!(
                    response.executed,
                    "{intent} should execute in {allowed_phase:?}, got {:?}",
                    response.blocked_reason
                );
            }

            let ctx = test_ctx_with_phase(
                ActiveTx::Radio(0),
                &[freq],
                &[("Recipient", category)],
                &[],
                Some(false),
                blocked_phase,
                0.8,
            );
            let response = bridge.execute(&ctx, make_request(intent));
            assert!(
                !response.executed,
                "{intent} should block in {blocked_phase:?}"
            );
            assert_eq!(response.blocked_reason, Some("PHASE_BLOCKED".to_string()));
        }
    }

    #[test]
    fn unannotated_catalog_intent_is_not_phase_gated() {
        let mut bridge = make_bridge();
        let ctx = test_ctx_with_phase(
            ActiveTx::Radio(0),
            &[251_000],
            &[("Batumi Tower", "ATC")],
            &[],
            Some(false),
            FlightPhase::Shutdown,
            1.0,
        );
        let response = bridge.execute(&ctx, make_request("COMMS.ATC_INBOUND"));

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn phase_gate_fails_open_for_default_low_and_non_finite_confidence() {
        let mut bridge = make_bridge();
        for confidence in [0.0, 0.3, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let ctx = test_ctx_with_phase(
                ActiveTx::Radio(0),
                &[308_000],
                &[("Kennedy Tower", "Carrier")],
                &[],
                Some(false),
                FlightPhase::Taxi,
                confidence,
            );
            let response = bridge.execute(&ctx, make_request("COMMS.BALL_CALL"));
            assert!(
                response.executed,
                "confidence {confidence:?} should fail open, got {:?}",
                response.blocked_reason
            );
        }
    }

    #[test]
    fn phase_gate_fails_open_without_latest_lua_ias_source() {
        let mut bridge = make_bridge();
        let mut ctx = test_ctx_with_phase(
            ActiveTx::Radio(0),
            &[308_000],
            &[("Kennedy Tower", "Carrier")],
            &[],
            Some(false),
            FlightPhase::Taxi,
            0.8,
        );
        ctx.phase_gate_has_finite_lua_ias = false;

        let response = bridge.execute(&ctx, make_request("COMMS.CARRIER_CALL_BALL"));

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn existing_non_phase_blockers_precede_phase_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx_with_phase(
            ActiveTx::None,
            &[308_000],
            &[],
            &[],
            Some(false),
            FlightPhase::Taxi,
            0.8,
        );
        let response = bridge.execute(&ctx, make_request("COMMS.BALL_CALL"));

        assert_eq!(
            response.blocked_reason,
            Some("RADIO_NOT_ACTIVE".to_string())
        );
    }

    #[test]
    fn cli_and_system_intents_are_not_phase_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx_with_phase(
            ActiveTx::None,
            &[],
            &[],
            &[],
            Some(false),
            FlightPhase::Taxi,
            0.8,
        );

        let mut comms_request = make_request_with_context("COMMS.BALL_CALL", "cli");
        comms_request.payload = Some(serde_json::json!({ "input": "radio" }));
        let comms_response = bridge.execute(&ctx, comms_request);
        assert!(comms_response.executed);
        assert!(comms_response.blocked_reason.is_none());

        bridge.set_kill_switch(true);
        let system_response = bridge.execute(&ctx, make_request("SYS.RESET_SEAT_POSITION"));
        assert_eq!(
            system_response.blocked_reason,
            Some("KILL_SWITCH_ENABLED".to_string())
        );
    }

    // ── Carrier-vs-ATC discrimination (issue #71) ──────────────────────

    #[test]
    fn rio_carrier_intent_with_carrier_recipient_executes() {
        let mut bridge = make_bridge();
        let ctx = test_ctx_with_phase(
            ActiveTx::None,
            &[308_000],
            &[],
            &[("Kennedy Tower", "Carrier", Some(308_000))],
            Some(false),
            FlightPhase::Approach,
            0.8,
        );
        let mut request = make_request("COMMS.BALL_CALL");
        request.payload =
            Some(serde_json::json!({ "recipient": "Kennedy Tower", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn rio_carrier_intent_with_atc_recipient_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::None,
            &[251_000],
            &[],
            &[("Batumi Tower", "ATC", Some(251_000))],
            Some(false),
        );
        let mut request = make_request("COMMS.BALL_CALL");
        request.payload =
            Some(serde_json::json!({ "recipient": "Batumi Tower", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RECIPIENT_MISMATCH".to_string())
        );
    }

    #[test]
    fn rio_atc_intent_with_atc_recipient_executes() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::None,
            &[251_000],
            &[],
            &[("Batumi Tower", "ATC", Some(251_000))],
            Some(false),
        );
        let mut request = make_request("COMMS.ATC_INBOUND");
        request.payload =
            Some(serde_json::json!({ "recipient": "Batumi Tower", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn rio_atc_intent_with_carrier_recipient_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::None,
            &[308_000],
            &[],
            &[("Kennedy Tower", "Carrier", Some(308_000))],
            Some(false),
        );
        let mut request = make_request("COMMS.ATC_INBOUND");
        request.payload =
            Some(serde_json::json!({ "recipient": "Kennedy Tower", "input": "radio" }));

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RECIPIENT_MISMATCH".to_string())
        );
    }

    #[test]
    fn ptt_carrier_intent_with_carrier_on_freq_executes() {
        let mut bridge = make_bridge();
        let ctx = test_ctx_with_phase(
            ActiveTx::Radio(0),
            &[308_000],
            &[("Kennedy Tower", "Carrier")],
            &[],
            Some(false),
            FlightPhase::Approach,
            0.8,
        );
        let request = make_request("COMMS.BALL_CALL");

        let response = bridge.execute(&ctx, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn ptt_carrier_intent_with_atc_on_freq_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::Radio(0),
            &[251_000],
            &[("Batumi Tower", "ATC")],
            &[],
            Some(false),
        );
        let request = make_request("COMMS.BALL_CALL");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RECIPIENT_MISMATCH".to_string())
        );
    }

    #[test]
    fn ptt_atc_intent_with_carrier_on_freq_is_blocked() {
        let mut bridge = make_bridge();
        let ctx = test_ctx(
            ActiveTx::Radio(0),
            &[308_000],
            &[("Kennedy Tower", "Carrier")],
            &[],
            Some(false),
        );
        let request = make_request("COMMS.ATC_INBOUND");

        let response = bridge.execute(&ctx, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RECIPIENT_MISMATCH".to_string())
        );
    }
}
