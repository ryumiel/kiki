use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use crate::context::ContextSnapshot;
use crate::contracts;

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
    allowlist: HashSet<String>,
    config: SystemConfig,
    last_execution: HashMap<String, Instant>,
}

impl ToolBridge {
    pub fn new() -> Self {
        let mut allowlist = HashSet::new();

        for intent in contracts::COMMS_INTENTS {
            allowlist.insert(intent.to_string());
        }
        for intent in contracts::CHECKLIST_INTENTS {
            allowlist.insert(intent.to_string());
        }
        for intent in contracts::SYSTEM_INTENTS {
            allowlist.insert(intent.to_string());
        }
        for intent in contracts::JESTER_INTENTS {
            allowlist.insert(intent.to_string());
        }

        Self {
            allowlist,
            config: SystemConfig::default(),
            last_execution: HashMap::new(),
        }
    }

    pub fn set_kill_switch(&mut self, enabled: bool) {
        self.config.kill_switch_enabled = enabled;
    }

    pub fn execute(
        &mut self,
        snapshot: &ContextSnapshot,
        request: contracts::ToolRequest,
    ) -> contracts::ToolResponse {
        let allowlisted = self.allowlist.contains(request.intent.as_str());

        let blocked_reason = if !allowlisted {
            Some("INTENT_NOT_ALLOWLISTED".to_string())
        } else if request.intent.starts_with("COMMS.") {
            self.evaluate_comms(snapshot, &request)
        } else if request.intent.starts_with("SYS.") {
            self.evaluate_and_execute_system(&request)
        } else if request.intent.starts_with("CHK.") {
            None
        } else if request.intent.starts_with("JESTER.") {
            self.evaluate_jester(&request)
        } else {
            Some("NOT_IMPLEMENTED".to_string())
        };

        let executed = blocked_reason.is_none();

        contracts::ToolResponse {
            version: request.version,
            executed,
            blocked_reason,
            trace_id: request.trace_id,
            timestamp: request.timestamp,
        }
    }

    fn evaluate_comms(
        &self,
        snapshot: &ContextSnapshot,
        request: &contracts::ToolRequest,
    ) -> Option<String> {
        if request.intent == "COMMS.GROUND_POWER_ON" {
            return None;
        }

        let radio_selected = snapshot
            .radio
            .as_ref()
            .map(|radio| radio.is_selected())
            .unwrap_or(false);

        if !radio_selected {
            return Some("RADIO_NOT_SELECTED".to_string());
        }

        if snapshot.phase_confidence < 0.4 {
            return Some("LOW_CONFIDENCE".to_string());
        }

        if let Some(payload) = request.payload.as_ref() {
            if let Some(missing) = payload
                .get("missingSlots")
                .and_then(|value| value.as_array())
            {
                if !missing.is_empty() {
                    return Some("MISSING_SLOTS".to_string());
                }
            }
        }

        None
    }

    fn evaluate_and_execute_system(&mut self, request: &contracts::ToolRequest) -> Option<String> {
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

        let result = match request.intent.as_str() {
            "SYS.RESET_SEAT_POSITION" => self.execute_seat_reset(),
            "SYS.TOGGLE_PERF_OVERLAY" => self.execute_overlay_toggle(),
            _ => Some("NOT_IMPLEMENTED".to_string()),
        };

        if result.is_none() {
            self.last_execution
                .insert(request.intent.clone(), Instant::now());
        }

        result
    }

    fn evaluate_jester(&self, _request: &contracts::ToolRequest) -> Option<String> {
        // Jester commands are validated at the JesterController level
        // ToolBridge just verifies intent is allowlisted (already done)
        // Actual execution happens via runtime.rs DcsCommand::JesterCommand
        None // Allow execution, core runtime handles the actual command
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
            println!("[ToolBridge] Executed seat reset (F12)");
            None
        }
        #[cfg(not(windows))]
        {
            println!("[ToolBridge] Seat reset not implemented on this platform");
            Some("NOT_IMPLEMENTED".to_string())
        }
    }

    fn execute_overlay_toggle(&self) -> Option<String> {
        println!("[ToolBridge] Overlay toggle requested (IPC to desktop client)");
        None
    }

    #[cfg(test)]
    pub fn clear_cooldowns(&mut self) {
        self.last_execution.clear();
    }
}

impl Default for ToolBridge {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{AircraftConfig, ContextSnapshot, FlightPhase, Kinematics, RadioState};

    fn make_request(intent: &str) -> contracts::ToolRequest {
        contracts::ToolRequest {
            version: contracts::CONTRACT_VERSION.to_string(),
            intent: intent.to_string(),
            payload: None,
            context_id: "test".to_string(),
            trace_id: Some("trace-123".to_string()),
            timestamp: Some("2024-01-01T00:00:00Z".to_string()),
        }
    }

    fn snapshot_with_radio(has_radio: bool, confidence: f32) -> ContextSnapshot {
        ContextSnapshot {
            timestamp: None,
            kinematics: Kinematics::default(),
            config: AircraftConfig::default(),
            radio: if has_radio {
                Some(RadioState {
                    selected: Some("UHF".to_string()),
                    frequency_mhz: Some(251.0),
                })
            } else {
                None
            },
            phase: FlightPhase::Enroute,
            phase_confidence: confidence,
        }
    }

    #[test]
    fn test_unknown_intent_blocked() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(true, 0.8);
        let request = make_request("UNKNOWN.INTENT");

        let response = bridge.execute(&snapshot, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("INTENT_NOT_ALLOWLISTED".to_string())
        );
    }

    #[test]
    fn test_comms_without_radio_blocked() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(false, 0.8);
        let request = make_request("COMMS.TANKER_REQUEST_REFUEL");

        let response = bridge.execute(&snapshot, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("RADIO_NOT_SELECTED".to_string())
        );
    }

    #[test]
    fn test_comms_low_confidence_blocked() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(true, 0.3);
        let request = make_request("COMMS.TANKER_REQUEST_REFUEL");

        let response = bridge.execute(&snapshot, request);

        assert!(!response.executed);
        assert_eq!(response.blocked_reason, Some("LOW_CONFIDENCE".to_string()));
    }

    #[test]
    fn test_comms_with_missing_slots_blocked() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(true, 0.8);
        let mut request = make_request("COMMS.TANKER_REQUEST_REFUEL");
        request.payload = Some(serde_json::json!({
            "missingSlots": ["tanker_callsign"]
        }));

        let response = bridge.execute(&snapshot, request);

        assert!(!response.executed);
        assert_eq!(response.blocked_reason, Some("MISSING_SLOTS".to_string()));
    }

    #[test]
    fn test_comms_executes_when_valid() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(true, 0.8);
        let request = make_request("COMMS.TANKER_REQUEST_REFUEL");

        let response = bridge.execute(&snapshot, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn test_checklist_always_allowed() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(false, 0.1);
        let request = make_request("CHK.LANDING");

        let response = bridge.execute(&snapshot, request);

        assert!(response.executed);
    }

    #[test]
    fn test_jester_always_allowed() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(false, 0.1);
        let request = make_request("JESTER.RADAR_TWS");

        let response = bridge.execute(&snapshot, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }

    #[test]
    fn test_system_kill_switch_blocks() {
        let mut bridge = ToolBridge::new();
        bridge.set_kill_switch(true);
        let snapshot = snapshot_with_radio(true, 0.8);
        let request = make_request("SYS.RESET_SEAT_POSITION");

        let response = bridge.execute(&snapshot, request);

        assert!(!response.executed);
        assert_eq!(
            response.blocked_reason,
            Some("KILL_SWITCH_ENABLED".to_string())
        );
    }

    #[test]
    fn test_system_cooldown_blocks_rapid_execution() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(true, 0.8);

        let response1 = bridge.execute(&snapshot, make_request("SYS.TOGGLE_PERF_OVERLAY"));
        assert!(response1.executed);

        let response2 = bridge.execute(&snapshot, make_request("SYS.TOGGLE_PERF_OVERLAY"));
        assert!(!response2.executed);
        assert_eq!(
            response2.blocked_reason,
            Some("COOLDOWN_ACTIVE".to_string())
        );
    }

    #[test]
    fn test_system_cooldown_clears_allows_execution() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(true, 0.8);

        let response1 = bridge.execute(&snapshot, make_request("SYS.TOGGLE_PERF_OVERLAY"));
        assert!(response1.executed);

        bridge.clear_cooldowns();

        let response2 = bridge.execute(&snapshot, make_request("SYS.TOGGLE_PERF_OVERLAY"));
        assert!(response2.executed);
    }

    #[test]
    fn test_response_preserves_trace_id() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(true, 0.8);
        let request = make_request("CHK.STARTUP");

        let response = bridge.execute(&snapshot, request);

        assert_eq!(response.trace_id, Some("trace-123".to_string()));
    }

    #[test]
    fn test_all_comms_intents_allowlisted() {
        let bridge = ToolBridge::new();
        for intent in contracts::COMMS_INTENTS {
            assert!(bridge.allowlist.contains(intent), "Missing: {}", intent);
        }
    }

    #[test]
    fn test_all_checklist_intents_allowlisted() {
        let bridge = ToolBridge::new();
        for intent in contracts::CHECKLIST_INTENTS {
            assert!(bridge.allowlist.contains(intent), "Missing: {}", intent);
        }
    }

    #[test]
    fn test_all_system_intents_allowlisted() {
        let bridge = ToolBridge::new();
        for intent in contracts::SYSTEM_INTENTS {
            assert!(bridge.allowlist.contains(intent), "Missing: {}", intent);
        }
    }

    #[test]
    fn test_all_jester_intents_allowlisted() {
        let bridge = ToolBridge::new();
        for intent in contracts::JESTER_INTENTS {
            assert!(bridge.allowlist.contains(intent), "Missing: {}", intent);
        }
    }

    #[test]
    fn test_ground_power_bypasses_radio_checks() {
        let mut bridge = ToolBridge::new();
        let snapshot = snapshot_with_radio(false, 0.0);
        let request = make_request("COMMS.GROUND_POWER_ON");

        let response = bridge.execute(&snapshot, request);

        assert!(response.executed);
        assert!(response.blocked_reason.is_none());
    }
}
