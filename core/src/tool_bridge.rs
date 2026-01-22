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
}
