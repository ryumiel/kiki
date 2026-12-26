use super::CoreRuntime;
use crate::tool_bridge::normalize_checklist_intent;
use kiki_api::world_model::ToolValidationContext;
use kiki_core::checklists::runner::{ChecklistEvidence, ChecklistOperationReason};
use kiki_core::checklists::ChecklistStatus as EngineChecklistStatus;
use kiki_core::context::FlightPhase;
use kiki_core::context_v2::{ContextSnapshotV2, ControlValue};
use kiki_core::contracts::{ToolRequest, ToolResponse};

const LANDING_CHECKLIST_ID: &str = "CHK.LANDING";
const LANDING_GEAR_LAMP_IDS: [&str; 3] = [
    "PLT_GEAR_L_IND_L",
    "PLT_GEAR_NOSE_IND_L",
    "PLT_GEAR_R_IND_L",
];

fn checklist_blocked_reason(reason: ChecklistOperationReason) -> &'static str {
    match reason {
        ChecklistOperationReason::UnknownChecklist => "INTENT_UNKNOWN",
        ChecklistOperationReason::Started
        | ChecklistOperationReason::Advanced
        | ChecklistOperationReason::Aborted
        | ChecklistOperationReason::Reset => "WRONG_INPUT",
        ChecklistOperationReason::AlreadyActive
        | ChecklistOperationReason::WrongChecklist
        | ChecklistOperationReason::Inactive
        | ChecklistOperationReason::Terminal
        | ChecklistOperationReason::EvidenceMismatch
        | ChecklistOperationReason::EvidenceUnavailable => "WRONG_INPUT",
    }
}

fn checklist_failure_suggestions(reason: ChecklistOperationReason) -> Option<Vec<String>> {
    let suggestion = match reason {
        ChecklistOperationReason::Started
        | ChecklistOperationReason::Advanced
        | ChecklistOperationReason::Aborted
        | ChecklistOperationReason::Reset => return None,
        ChecklistOperationReason::UnknownChecklist => "Use a known checklist ID.",
        ChecklistOperationReason::AlreadyActive => {
            "Advance or abort the active checklist before starting another."
        }
        ChecklistOperationReason::WrongChecklist => "Use the active checklist ID.",
        ChecklistOperationReason::Inactive => "Start the checklist before advancing or aborting.",
        ChecklistOperationReason::Terminal => {
            "Start the checklist again before advancing or aborting."
        }
        ChecklistOperationReason::EvidenceMismatch => {
            "Correct the current checklist item before advancing."
        }
        ChecklistOperationReason::EvidenceUnavailable => {
            "Telemetry cannot verify this step; say advance to continue."
        }
    };
    Some(vec![suggestion.to_string()])
}

enum ChecklistAction {
    Start,
    Advance,
    Abort,
}

fn parse_checklist_action(payload: &serde_json::Value) -> Option<ChecklistAction> {
    let object = payload.as_object()?;
    if object.len() != 1 {
        return None;
    }
    match object.get("action")?.as_str()? {
        "start" => Some(ChecklistAction::Start),
        "advance" => Some(ChecklistAction::Advance),
        "abort" => Some(ChecklistAction::Abort),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct ChecklistEpisode {
    admission_consumed: bool,
    departure_observed: bool,
}

enum ChecklistPhaseObservation {
    Evaluated(Option<EngineChecklistStatus>),
    AcceptedAction {
        pre_action_status: Option<EngineChecklistStatus>,
        starts_new_run: bool,
    },
}

impl ChecklistEpisode {
    fn begin_new_run(&mut self, phase: FlightPhase) {
        self.admission_consumed = phase == FlightPhase::Approach;
        self.departure_observed = false;
    }

    fn observe_active(&mut self, phase: FlightPhase) {
        if phase == FlightPhase::Approach {
            self.admission_consumed = true;
            self.departure_observed = false;
        } else {
            self.departure_observed = true;
        }
    }

    /// Returns true when an evaluated terminal state belongs to a departed
    /// episode and can be cleared before an eligible new Approach admission.
    fn reconcile(&mut self, phase: FlightPhase, observation: ChecklistPhaseObservation) -> bool {
        let status = match observation {
            ChecklistPhaseObservation::Evaluated(status) => status,
            ChecklistPhaseObservation::AcceptedAction {
                pre_action_status,
                starts_new_run,
            } => {
                if starts_new_run {
                    self.begin_new_run(phase);
                } else if pre_action_status == Some(EngineChecklistStatus::Active) {
                    self.observe_active(phase);
                }
                return false;
            }
        };

        match (phase, status) {
            (FlightPhase::Approach, Some(EngineChecklistStatus::Active)) => {
                self.observe_active(phase);
                false
            }
            (
                FlightPhase::Approach,
                Some(EngineChecklistStatus::Completed | EngineChecklistStatus::Aborted),
            ) if self.departure_observed => {
                self.admission_consumed = false;
                self.departure_observed = false;
                true
            }
            (FlightPhase::Approach, _) => false,
            (_, Some(EngineChecklistStatus::Active)) => {
                self.observe_active(phase);
                false
            }
            (_, Some(EngineChecklistStatus::Completed | EngineChecklistStatus::Aborted)) => {
                self.admission_consumed = false;
                self.departure_observed = false;
                true
            }
            (_, Some(EngineChecklistStatus::Inactive) | None) => false,
        }
    }
}

impl CoreRuntime {
    fn note_checklist_change(&self) {
        if let Some(fence) = &self.context_fence {
            let context = fence.lock().expect("context dispatch fence");
            context
                .checklist_revision
                .try_update(
                    std::sync::atomic::Ordering::AcqRel,
                    std::sync::atomic::Ordering::Acquire,
                    |revision| revision.checked_add(1),
                )
                .expect("checklist revision exhausted");
        }
    }

    pub(crate) fn evaluate_rules(&mut self, snapshot: &ContextSnapshotV2) {
        let phase = snapshot.derived.phase;
        if self.checklist_episode.reconcile(
            phase,
            ChecklistPhaseObservation::Evaluated(self.checklist_engine.status()),
        ) {
            if self.checklist_engine.reset().executed {
                self.note_checklist_change();
            }
            self.live_feedback.reset_checklist();
        }

        let outcomes = self.rules.evaluate(snapshot);
        let mut started = false;

        for outcome in outcomes {
            if let kiki_core::rules::RuleOutcome::ChecklistSuggested(id) = outcome {
                if id == LANDING_CHECKLIST_ID && !self.checklist_episode.admission_consumed {
                    let owner = self.context_fence.as_ref().and_then(|fence| {
                        let current = fence.lock().expect("context dispatch fence");
                        current.player_available.then(|| current.binding.clone())
                    });
                    let before = self.checklist_engine.status();
                    self.checklist_engine.maybe_start(snapshot, &id);
                    started = before != self.checklist_engine.status();
                    if started {
                        self.checklist_owner = owner;
                        self.checklist_episode.reconcile(
                            phase,
                            ChecklistPhaseObservation::AcceptedAction {
                                pre_action_status: before,
                                starts_new_run: true,
                            },
                        );
                    } else if self.checklist_engine.status().is_some() {
                        self.checklist_episode.admission_consumed = true;
                    }
                }
            }
        }

        if started {
            self.note_checklist_change();
            self.live_feedback
                .automatic_checklist(&self.checklist_engine, ChecklistOperationReason::Started);
            return;
        }

        if self.checklist_engine.status() == Some(EngineChecklistStatus::Active) {
            let result = self.checklist_engine.evaluate(self.checklist_evidence());
            if result.executed {
                self.note_checklist_change();
            }
            self.live_feedback
                .automatic_checklist(&self.checklist_engine, result.reason);
        }
    }

    pub(super) fn execute_checklist_action(
        &mut self,
        request: &ToolRequest,
        validation_ctx: &ToolValidationContext,
    ) -> ToolResponse {
        let version = &request.version;
        let timestamp = request.timestamp.as_deref();
        let trace_id = request.trace_id.as_deref();
        let checklist_id = normalize_checklist_intent(&request.intent);
        if !kiki_core::contracts::CHECKLIST_INTENTS.contains(&checklist_id.as_str()) {
            return self.checklist_response(
                false,
                "INTENT_UNKNOWN",
                Some(vec!["Use a known checklist ID.".to_string()]),
                version,
                timestamp,
                trace_id,
            );
        }

        let Some(payload) = request.payload.as_ref() else {
            return self.checklist_response(
                false,
                "WRONG_INPUT",
                Some(vec![
                    "Include one action: start, advance, or abort.".to_string()
                ]),
                version,
                timestamp,
                trace_id,
            );
        };
        let Some(action) = parse_checklist_action(payload) else {
            return self.checklist_response(
                false,
                "WRONG_INPUT",
                Some(vec![
                    "Use exactly one action: start, advance, or abort.".to_string()
                ]),
                version,
                timestamp,
                trace_id,
            );
        };

        let starts_checklist = matches!(action, ChecklistAction::Start);
        let pre_action_status = self.checklist_engine.status();
        // Recheck at the local mutation, where checklist execution differs
        // from queued DCS writes whose sender checks the fence at delivery.
        let fence = self.context_fence.clone();
        let admission = fence
            .as_ref()
            .map(|fence| fence.lock().expect("context dispatch fence"));
        if request.expected_context.as_ref().is_some_and(|expected| {
            admission
                .as_ref()
                .is_none_or(|current| !current.permits(expected))
        }) {
            return self.checklist_response(
                false,
                "context_changed",
                None,
                version,
                timestamp,
                trace_id,
            );
        }
        let result = match action {
            ChecklistAction::Start => self.checklist_engine.start(&checklist_id),
            ChecklistAction::Advance => self
                .checklist_engine
                .advance(&checklist_id, self.checklist_evidence()),
            ChecklistAction::Abort => self.checklist_engine.abort(&checklist_id),
        };
        if starts_checklist && result.executed {
            self.checklist_owner = admission
                .as_ref()
                .and_then(|current| current.player_available.then(|| current.binding.clone()));
        }
        drop(admission);
        if result.executed {
            self.note_checklist_change();
            self.checklist_episode.reconcile(
                validation_ctx.current_phase,
                ChecklistPhaseObservation::AcceptedAction {
                    pre_action_status,
                    starts_new_run: starts_checklist,
                },
            );
        }

        self.live_feedback
            .explicit_checklist(&self.checklist_engine, &result, trace_id);
        self.checklist_response(
            result.executed,
            checklist_blocked_reason(result.reason),
            self.checklist_suggestions(result.reason),
            version,
            timestamp,
            trace_id,
        )
    }

    pub(crate) fn checklist_readout(
        &self,
        binding: &kiki_core::mission_context::Binding,
    ) -> serde_json::Value {
        let state = self.checklist_engine.state().filter(|_| {
            self.checklist_owner
                .as_ref()
                .is_some_and(|owner| owner.player_matches(binding))
        });
        let status = match state.map(|s| &s.status) {
            Some(EngineChecklistStatus::Active) => "active",
            Some(EngineChecklistStatus::Completed) => "completed",
            Some(EngineChecklistStatus::Aborted) => "aborted",
            _ => "inactive",
        };
        let active = state.filter(|s| s.status == EngineChecklistStatus::Active);
        serde_json::json!({
            "status": status,
            "session_id": state.map(|s| s.session_id.to_string()),
            "checklist_id": state.map(|s| &s.definition.id),
            "current_step": active.and_then(|s| s.definition.steps.get(s.current_index)),
            "step_index": active.map(|s| s.current_index),
        })
    }

    fn checklist_evidence(&self) -> ChecklistEvidence {
        if !self.dcs_connected() {
            return ChecklistEvidence::default();
        }

        let mut gear = [None; 3];
        for (slot, control_id) in gear.iter_mut().zip(LANDING_GEAR_LAMP_IDS) {
            *slot = match self.ingest.observed_control_value(control_id) {
                Some(ControlValue::Bool(value)) => Some(value),
                _ => None,
            };
        }
        ChecklistEvidence::with_landing_gear(gear[0], gear[1], gear[2])
    }

    fn checklist_suggestions(&self, reason: ChecklistOperationReason) -> Option<Vec<String>> {
        let mut suggestions = checklist_failure_suggestions(reason).unwrap_or_default();
        if let Some(state) = self.checklist_state_suggestion() {
            suggestions.insert(0, state);
        }
        (!suggestions.is_empty()).then_some(suggestions)
    }

    fn checklist_state_suggestion(&self) -> Option<String> {
        let status = match self.checklist_engine.status()? {
            EngineChecklistStatus::Active => "active",
            EngineChecklistStatus::Completed => "completed",
            EngineChecklistStatus::Aborted => "aborted",
            EngineChecklistStatus::Inactive => return None,
        };
        Some(format!(
            "{} is {status}: {}.",
            self.checklist_engine.active_checklist_id()?,
            self.checklist_engine.current_step()?
        ))
    }

    fn checklist_response(
        &self,
        executed: bool,
        reason: &str,
        suggestions: Option<Vec<String>>,
        version: &str,
        timestamp: Option<&str>,
        trace_id: Option<&str>,
    ) -> ToolResponse {
        ToolResponse {
            outcome: None,
            version: version.to_string(),
            executed,
            blocked_reason: (!executed).then(|| reason.to_string()),
            suggestions,
            trace_id: trace_id.map(str::to_string),
            timestamp: timestamp.map(str::to_string),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::DCS_STALE_TIMEOUT_SECS;
    use kiki_api::world_model::WorldModel;
    use kiki_core::contracts::{OverlayPayload, OverlaySeverity};
    use kiki_dcs::ingest::IngestCoordinator;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};
    use tokio::sync::{broadcast, mpsc};

    fn checklist_gear_controls() -> HashMap<String, kiki_dcs::dcs_bios::ControlDef> {
        LANDING_GEAR_LAMP_IDS
            .into_iter()
            .enumerate()
            .map(|(index, id)| {
                (
                    id.to_string(),
                    kiki_dcs::dcs_bios::ControlDef {
                        identifier: id.to_string(),
                        category: "test".to_string(),
                        description: "gear lamp".to_string(),
                        outputs: vec![kiki_dcs::dcs_bios::OutputDef::Integer {
                            address: 0x1200 + (index as u16 * 2),
                            mask: 1,
                            shift_by: 0,
                            max_value: 1,
                        }],
                    },
                )
            })
            .collect()
    }

    fn checklist_gear_controls_with_non_boolean_lamp(
    ) -> HashMap<String, kiki_dcs::dcs_bios::ControlDef> {
        let mut controls = checklist_gear_controls();
        controls.get_mut(LANDING_GEAR_LAMP_IDS[0]).unwrap().outputs =
            vec![kiki_dcs::dcs_bios::OutputDef::Integer {
                address: 0x1200,
                mask: 0b11,
                shift_by: 0,
                max_value: 2,
            }];
        controls
    }

    fn telemetry_packet(address: u16, value: u16) -> Vec<u8> {
        let mut packet = vec![0x55, 0x55, 0x55, 0x55];
        packet.extend(address.to_le_bytes());
        packet.extend(2_u16.to_le_bytes());
        packet.extend(value.to_le_bytes());
        packet
    }

    fn checklist_request(action: &str) -> ToolRequest {
        ToolRequest {
            expected_context: None,
            version: "1".to_string(),
            intent: "CHK.LANDING".to_string(),
            payload: Some(serde_json::json!({ "action": action })),
            context_id: "ctx-checklist".to_string(),
            trace_id: Some(format!("checklist-{action}")),
            timestamp: None,
        }
    }

    #[test]
    fn checklist_alias_starts_the_same_run_as_the_canonical_intent() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let ctx = WorldModel::default().validation_context();
        let start = ToolRequest {
            intent: "CHECKLIST.LANDING".into(),
            ..checklist_request("start")
        };
        assert!(runtime.process_tool_request(&ctx, start).executed);
        assert_eq!(
            runtime.checklist_engine.active_checklist_id(),
            Some("CHK.LANDING")
        );
        assert!(
            runtime
                .process_tool_request(&ctx, checklist_request("abort"))
                .executed
        );
    }

    #[test]
    fn checklist_mutation_rechecks_context_after_request_admission() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot-a"));
        let expected = world.context.lifecycle.binding();
        runtime.context_fence = Some(world.context.dispatch_fence.clone());
        let validation = world.validation_context();
        assert!(world
            .context
            .dispatch_fence
            .lock()
            .unwrap()
            .permits(&expected));
        world.context.active("mission", Some("pilot-b"));

        let request = ToolRequest {
            expected_context: Some(expected),
            version: kiki_core::contracts::CONTRACT_VERSION.into(),
            intent: "CHK.LANDING".into(),
            payload: Some(serde_json::json!({"action": "start"})),
            context_id: "rio-context-v1".into(),
            trace_id: None,
            timestamp: None,
        };
        let response = runtime.execute_checklist_action(&request, &validation);
        assert!(!response.executed);
        assert_eq!(response.blocked_reason.as_deref(), Some("context_changed"));
        assert_eq!(runtime.checklist_engine.status(), None);
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn checklist_start_is_executed_by_runtime_and_emits_current_step() {
        use kiki_core::contracts::ToolRequest;

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let plays = crate::live_feedback::record(&mut runtime, true);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Approach;
        let response = runtime.process_tool_request(
            &validation_ctx,
            ToolRequest {
                expected_context: None,
                version: "1".to_string(),
                intent: "CHK.LANDING".to_string(),
                payload: Some(serde_json::json!({ "action": "start" })),
                context_id: "ctx-checklist".to_string(),
                trace_id: Some("checklist-start".to_string()),
                timestamp: None,
            },
        );

        assert!(response.executed);
        assert_eq!(response.blocked_reason, None);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Checklist {
                status: kiki_core::contracts::ChecklistStatus::Active,
                current_step,
                trace_id: Some(trace_id),
                ..
            }) if current_step == "Fuel state — CHECK" && trace_id == "checklist-start"
        ));
        assert!(overlay_rx.try_recv().is_err());
        assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconConfirmed]);
    }

    #[test]
    fn malformed_checklist_action_is_rejected_without_execution_feedback() {
        use kiki_core::contracts::ToolRequest;

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let validation_ctx = WorldModel::default().validation_context();
        for payload in [
            serde_json::json!({ "action": "start", "extra": true }),
            serde_json::json!(["start"]),
            serde_json::json!({ "action": { "start": null } }),
        ] {
            let response = runtime.process_tool_request(
                &validation_ctx,
                ToolRequest {
                    expected_context: None,
                    version: "1".to_string(),
                    intent: "CHK.LANDING".to_string(),
                    payload: Some(payload),
                    context_id: "ctx-checklist".to_string(),
                    trace_id: None,
                    timestamp: None,
                },
            );

            assert!(!response.executed);
            assert_eq!(response.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        }
        assert_eq!(runtime.checklist_engine.status(), None);
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn unknown_or_missing_checklist_action_does_not_acknowledge_execution() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let validation_ctx = WorldModel::default().validation_context();

        let unknown = runtime.process_tool_request(
            &validation_ctx,
            ToolRequest {
                expected_context: None,
                intent: "CHK.UNKNOWN".to_string(),
                ..checklist_request("start")
            },
        );
        assert!(!unknown.executed);
        assert_eq!(unknown.blocked_reason.as_deref(), Some("INTENT_UNKNOWN"));

        let missing = runtime.process_tool_request(
            &validation_ctx,
            ToolRequest {
                expected_context: None,
                payload: None,
                ..checklist_request("start")
            },
        );
        assert!(!missing.executed);
        assert_eq!(missing.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn qualified_flap_phase_reaches_existing_landing_checklist_trigger() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let plays = crate::live_feedback::record(&mut runtime, true);
        let mut world = WorldModel::default();
        world.update_from_lua(&kiki_core::context_v2::LuaSnapshot {
            ias_kts: Some(180.0),
            altitude_ft: Some(5000.0),
            ..Default::default()
        });
        let gauges = serde_json::from_value(serde_json::json!({
            "source": {"profile_fingerprint":"fixture", "expected_aircraft":"F-14B",
                "expected_dcs_version":"fixture", "expected_sources":{}, "observed_fingerprints":{},
                "exporter_matches":true, "aircraft_matches":true},
            "unavailable_reason":null, "outputs":[{
                "identifier":"PLT_FLAPS_IND", "component_id":"flaps", "output_index":0,
                "output_spec":{}, "role":"indication", "role_status":"verified",
                "raw":65535, "export_fraction":1.0, "draw_argument":1.0, "argument_number":null,
                "reading":null, "units":null, "categorical_state":"DN_indication",
                "status":"source-derived-categorical", "reason":"fixture"
            }]
        }))
        .unwrap();
        let bios = std::collections::HashMap::from([
            (
                "PLT_GUN_RATE_HIGH".into(),
                kiki_core::context_v2::ControlValue::Bool(true),
            ),
            (
                "PLT_GEAR_LEVER".into(),
                kiki_core::context_v2::ControlValue::Bool(false),
            ),
        ]);
        world.update_from_reconstructed_telemetry(&bios, gauges);
        let current = world.snapshot_for_publication();
        assert_eq!(current.derived.phase, FlightPhase::Approach);
        runtime.evaluate_rules(&current);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.admission_consumed);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Checklist { trace_id: None, .. })
        ));
        assert!(overlay_rx.try_recv().is_err());
        assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconConfirmed]);
    }

    #[test]
    fn approach_episode_keeps_terminal_checklist_until_departure_rearms_it() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.admission_consumed);

        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Approach;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Aborted)
        );

        let departure = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Enroute,
                ..Default::default()
            },
            ..Default::default()
        };
        runtime.evaluate_rules(&departure);
        assert_eq!(runtime.checklist_engine.status(), None);
        assert!(!runtime.checklist_episode.admission_consumed);

        // A departure preserves an active checklist. If that departed episode
        // terminates, the next eligible Approach clears it before admission.
        runtime.rules = kiki_core::rules::RuleEngine::new();
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        runtime.evaluate_rules(&departure);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.departure_observed);
        validation_ctx.current_phase = FlightPhase::Enroute;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        runtime.rules = kiki_core::rules::RuleEngine::new();
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(!runtime.checklist_episode.departure_observed);
    }

    #[test]
    fn approach_owned_or_explicit_episode_clears_departure_marker() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Enroute;
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };
        let departure = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Enroute,
                ..Default::default()
            },
            ..Default::default()
        };

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        runtime.evaluate_rules(&departure);
        assert!(runtime.checklist_episode.departure_observed);
        validation_ctx.current_phase = FlightPhase::Approach;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        assert!(!runtime.checklist_episode.departure_observed);
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Aborted)
        );

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(!runtime.checklist_episode.departure_observed);
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Aborted)
        );
    }

    #[test]
    fn approach_terminal_completion_stays_consumed_before_and_after_reentry_evaluation() {
        for evaluate_reentry_before_completion in [false, true] {
            let (command_tx, _command_rx) = mpsc::channel(1);
            let (overlay_tx, _overlay_rx) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
            let mut validation_ctx = WorldModel::default().validation_context();
            validation_ctx.current_phase = FlightPhase::Enroute;
            let departure = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Enroute,
                    ..Default::default()
                },
                ..Default::default()
            };
            let approach = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Approach,
                    phase_confidence: 0.8,
                    ..Default::default()
                },
                ..Default::default()
            };

            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request("start"))
                    .executed
            );
            runtime.evaluate_rules(&departure);
            assert!(runtime.checklist_episode.departure_observed);
            validation_ctx.current_phase = FlightPhase::Approach;
            if evaluate_reentry_before_completion {
                runtime.evaluate_rules(&approach);
            }

            for _ in 0..8 {
                assert!(
                    runtime
                        .process_tool_request(&validation_ctx, checklist_request("advance"))
                        .executed
                );
            }
            assert_eq!(
                runtime.checklist_engine.status(),
                Some(EngineChecklistStatus::Completed)
            );
            assert!(runtime.checklist_episode.admission_consumed);
            assert!(!runtime.checklist_episode.departure_observed);

            // Force an otherwise eligible suggestion after the terminal state.
            runtime.rules = kiki_core::rules::RuleEngine::new();
            runtime.evaluate_rules(&approach);
            assert_eq!(
                runtime.checklist_engine.status(),
                Some(EngineChecklistStatus::Completed)
            );
            assert_eq!(
                runtime.checklist_engine.current_step(),
                Some("Final call — PREP")
            );
        }
    }

    #[test]
    fn rejected_checklist_requests_do_not_reconcile_phase_observations() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Enroute;
        let departure = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Enroute,
                ..Default::default()
            },
            ..Default::default()
        };

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        runtime.evaluate_rules(&departure);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        let before = (
            runtime.checklist_engine.status(),
            runtime.checklist_engine.current_step().map(str::to_string),
            runtime.checklist_episode.admission_consumed,
            runtime.checklist_episode.departure_observed,
        );

        let mismatch = runtime.process_tool_request(&validation_ctx, checklist_request("advance"));
        assert!(!mismatch.executed);
        assert_eq!(mismatch.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        assert_eq!(
            (
                runtime.checklist_engine.status(),
                runtime.checklist_engine.current_step().map(str::to_string),
                runtime.checklist_episode.admission_consumed,
                runtime.checklist_episode.departure_observed,
            ),
            before
        );

        validation_ctx.current_phase = FlightPhase::Approach;

        for request in [
            ToolRequest {
                expected_context: None,
                payload: Some(serde_json::json!(["abort"])),
                ..checklist_request("abort")
            },
            ToolRequest {
                expected_context: None,
                intent: "CHK.UNKNOWN".to_string(),
                ..checklist_request("abort")
            },
            checklist_request("start"),
            ToolRequest {
                expected_context: None,
                intent: "CHK.STARTUP".to_string(),
                ..checklist_request("advance")
            },
        ] {
            assert!(
                !runtime
                    .process_tool_request(&validation_ctx, request)
                    .executed
            );
            assert_eq!(
                (
                    runtime.checklist_engine.status(),
                    runtime.checklist_engine.current_step().map(str::to_string),
                    runtime.checklist_episode.admission_consumed,
                    runtime.checklist_episode.departure_observed,
                ),
                before
            );
        }

        validation_ctx.current_phase = FlightPhase::Enroute;
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        let terminal = (
            runtime.checklist_engine.status(),
            runtime.checklist_engine.current_step().map(str::to_string),
            runtime.checklist_episode.admission_consumed,
            runtime.checklist_episode.departure_observed,
        );
        validation_ctx.current_phase = FlightPhase::Approach;
        for action in ["advance", "abort"] {
            assert!(
                !runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
            assert_eq!(
                (
                    runtime.checklist_engine.status(),
                    runtime.checklist_engine.current_step().map(str::to_string),
                    runtime.checklist_episode.admission_consumed,
                    runtime.checklist_episode.departure_observed,
                ),
                terminal
            );
        }
    }

    #[test]
    fn outside_approach_completion_rearms_only_after_later_approach() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let mut validation_ctx = WorldModel::default().validation_context();
        validation_ctx.current_phase = FlightPhase::Enroute;
        for action in [
            "start", "advance", "advance", "advance", "advance", "advance", "advance", "advance",
            "advance",
        ] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Completed)
        );
        assert!(runtime.checklist_episode.departure_observed);

        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };
        runtime.rules = kiki_core::rules::RuleEngine::new();
        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.status(),
            Some(EngineChecklistStatus::Active)
        );
        assert!(runtime.checklist_episode.admission_consumed);
        assert!(!runtime.checklist_episode.departure_observed);
    }

    #[test]
    fn observed_landing_gear_advances_once_and_mismatch_holds_with_warning() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();

        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }

        let advanced = runtime.process_tool_request(&validation_ctx, checklist_request("advance"));
        assert!(advanced.executed);
        assert_eq!(
            runtime.checklist_engine.current_step(),
            Some("Flaps — FULL")
        );

        // Return to the gear step with explicit fallback, then prove a complete
        // current false indication is held rather than acknowledged as advanced.
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut mismatch_overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("start"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        let held = runtime.process_tool_request(&validation_ctx, checklist_request("advance"));
        assert!(!held.executed);
        assert_eq!(held.blocked_reason.as_deref(), Some("WRONG_INPUT"));
        assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
        assert!((0..8).any(|_| {
            matches!(
                mismatch_overlay_rx.try_recv(),
                Ok(OverlayPayload::Subtitle {
                    severity: Some(OverlaySeverity::Warning),
                    ..
                })
            )
        }));
    }

    #[test]
    fn observed_landing_gear_auto_advances_once_and_emits_the_next_card() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        while overlay_rx.try_recv().is_ok() {}

        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.current_step(),
            Some("Flaps — FULL")
        );
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Checklist {
                current_step,
                next_step: Some(next_step),
                ..
            }) if current_step == "Flaps — FULL" && next_step == "DLC — ARM / AS REQUIRED"
        ));

        runtime.evaluate_rules(&approach);
        assert_eq!(
            runtime.checklist_engine.current_step(),
            Some("Flaps — FULL")
        );
        assert!(overlay_rx.try_recv().is_err());
    }

    #[test]
    fn missing_gear_receipt_never_auto_advances_and_allows_explicit_fallback() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        runtime.evaluate_rules(&approach);
        assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
    }

    #[test]
    fn stale_or_disconnected_gear_evidence_never_auto_advances_and_allows_explicit_fallback() {
        for stale in [false, true] {
            let (command_tx, _command_rx) = mpsc::channel(1);
            let (overlay_tx, _overlay_rx) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
            runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
            let validation_ctx = WorldModel::default().validation_context();
            let approach = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Approach,
                    phase_confidence: 0.8,
                    ..Default::default()
                },
                ..Default::default()
            };

            for action in ["start", "advance", "advance"] {
                assert!(
                    runtime
                        .process_tool_request(&validation_ctx, checklist_request(action))
                        .executed
                );
            }
            if stale {
                for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
                    runtime.process_telemetry(&telemetry_packet(address, value));
                }
                runtime.last_telemetry_at =
                    Some(Instant::now() - Duration::from_secs(DCS_STALE_TIMEOUT_SECS + 1));
            }
            runtime.evaluate_rules(&approach);
            assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request("advance"))
                    .executed
            );
        }
    }

    #[test]
    fn expired_gear_receipts_require_fresh_complete_frames_after_reconnect() {
        for evaluate_during_gap in [false, true] {
            let (command_tx, _command_rx) = mpsc::channel(1);
            let (overlay_tx, _overlay_rx) = broadcast::channel(4);
            let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
            runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
            let validation_ctx = WorldModel::default().validation_context();
            let approach = ContextSnapshotV2 {
                derived: kiki_core::context_v2::DerivedState {
                    phase: FlightPhase::Approach,
                    phase_confidence: 0.8,
                    ..Default::default()
                },
                ..Default::default()
            };

            for action in ["start", "advance", "advance"] {
                assert!(
                    runtime
                        .process_tool_request(&validation_ctx, checklist_request(action))
                        .executed
                );
            }
            for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
                runtime.process_telemetry(&telemetry_packet(address, value));
            }

            runtime.last_telemetry_at =
                Some(Instant::now() - Duration::from_secs(DCS_STALE_TIMEOUT_SECS + 1));
            if evaluate_during_gap {
                runtime.evaluate_rules(&approach);
                assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
            }

            runtime.process_telemetry(&telemetry_packet(0x1300, 1));
            runtime.evaluate_rules(&approach);
            assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));

            for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
                runtime.process_telemetry(&telemetry_packet(address, value));
            }
            runtime.evaluate_rules(&approach);
            assert_eq!(
                runtime.checklist_engine.current_step(),
                Some("Flaps — FULL")
            );
        }
    }

    #[test]
    fn non_boolean_gear_evidence_never_auto_advances_and_allows_explicit_fallback() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(4);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls_with_non_boolean_lamp());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 1), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        runtime.evaluate_rules(&approach);
        assert_eq!(runtime.checklist_engine.current_step(), Some("Gear — DOWN"));
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("advance"))
                .executed
        );
    }

    #[test]
    fn telemetry_mismatch_warns_once_until_evidence_becomes_unavailable() {
        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, mut overlay_rx) = broadcast::channel(16);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let plays = crate::live_feedback::record(&mut runtime, true);
        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        let validation_ctx = WorldModel::default().validation_context();
        let approach = ContextSnapshotV2 {
            derived: kiki_core::context_v2::DerivedState {
                phase: FlightPhase::Approach,
                phase_confidence: 0.8,
                ..Default::default()
            },
            ..Default::default()
        };

        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        while overlay_rx.try_recv().is_ok() {}

        runtime.evaluate_rules(&approach);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Subtitle {
                severity: Some(OverlaySeverity::Warning),
                ..
            })
        ));

        runtime.evaluate_rules(&approach);
        assert!(overlay_rx.try_recv().is_err());

        runtime.ingest = IngestCoordinator::new(checklist_gear_controls());
        runtime.evaluate_rules(&approach);
        assert!(overlay_rx.try_recv().is_err());

        for (address, value) in [(0x1200, 1), (0x1202, 0), (0x1204, 1)] {
            runtime.process_telemetry(&telemetry_packet(address, value));
        }
        runtime.evaluate_rules(&approach);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Subtitle {
                severity: Some(OverlaySeverity::Warning),
                ..
            })
        ));

        assert_eq!(*plays.lock(), [crate::audio::SfxId::EarconConfirmed; 3]);
        assert!(
            runtime
                .process_tool_request(&validation_ctx, checklist_request("abort"))
                .executed
        );
        for action in ["start", "advance", "advance"] {
            assert!(
                runtime
                    .process_tool_request(&validation_ctx, checklist_request(action))
                    .executed
            );
        }
        while overlay_rx.try_recv().is_ok() {}
        runtime.evaluate_rules(&approach);
        assert!(matches!(
            overlay_rx.try_recv(),
            Ok(OverlayPayload::Subtitle {
                severity: Some(OverlaySeverity::Warning),
                ..
            })
        ));
    }
}
