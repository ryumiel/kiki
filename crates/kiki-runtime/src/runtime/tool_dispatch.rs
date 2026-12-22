#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
use super::PTT_COMMITTED_RADIO;
use super::{dcs_attachment, simulation, CoreRuntime, PTT_FLIGHT_BINDING};
use kiki_api::world_model::{ToolValidationContext, WorldModel};
use kiki_api::ApiRuntime;
use kiki_core::contracts::{ToolRequest, ToolResponse};
use kiki_core::intents::capabilities::CallabilityEntry;
use kiki_core::routing::RecipientClass;
use kiki_dcs::dcs_lua::commands::DcsCommandBuilder;
use kiki_dcs::dcs_lua::DcsCommand;
use log::warn;

impl CoreRuntime {
    pub fn process_tool_request(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse {
        self.process_request_with_audience(validation_ctx, request, None)
    }

    fn process_request_with_audience(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
        audience: Option<kiki_core::routing::CommAudience>,
    ) -> ToolResponse {
        if self
            .headless_admission
            .as_ref()
            .is_some_and(|admission| !admission.allows_work())
        {
            return self.finish_response(
                &request.intent,
                ToolResponse {
                    outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                    version: request.version,
                    executed: false,
                    blocked_reason: Some("COMMAND_QUEUE_CLOSED".into()),
                    suggestions: None,
                    trace_id: request.trace_id,
                    timestamp: request.timestamp,
                },
            );
        }
        let context_fence = self.context_fence.clone();
        let expected_context = request.expected_context.clone();
        let admission = context_fence
            .as_ref()
            .map(|fence| fence.lock().expect("context dispatch fence"));
        let requires_binding = request.context_id == "rio-context-v1"
            || audience == Some(kiki_core::routing::CommAudience::OwnFlight);
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let stale_radio = PTT_COMMITTED_RADIO
            .try_with(|radio| {
                admission.as_ref().is_none_or(|fence| {
                    radio.with_dispatch_context(fence, || ())
                        != kiki_api::world_model::RadioAccess::Current(())
                })
            })
            .unwrap_or(false);
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let stale_radio = false;
        if stale_radio
            || (requires_binding && request.expected_context.is_none())
            || request.expected_context.as_ref().is_some_and(|expected| {
                admission
                    .as_ref()
                    .is_none_or(|current| !current.permits(expected))
            })
        {
            return self.finish_response(
                &request.intent,
                ToolResponse {
                    outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                    version: request.version,
                    executed: false,
                    blocked_reason: Some("context_changed".into()),
                    suggestions: None,
                    trace_id: request.trace_id,
                    timestamp: request.timestamp,
                },
            );
        }
        drop(admission);
        if let Some(sim) = &self.simulation {
            if let Some(trace) = request.trace_id.as_ref() {
                if let Some((fingerprint, response)) = sim.results.get(trace) {
                    if fingerprint == &serde_json::to_string(&request).unwrap_or_default() {
                        return response.clone();
                    }
                    return self.finish_response(
                        &request.intent,
                        ToolResponse {
                            outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                            executed: false,
                            blocked_reason: Some("INTENT_UNKNOWN".into()),
                            suggestions: Some(vec![
                                "SIMULATION: conflicting duplicate trace".into()
                            ]),
                            ..response.clone()
                        },
                    );
                }
            }
            if sim.results.len() >= 1024 {
                return self.finish_response(
                    &request.intent,
                    ToolResponse {
                        outcome: Some(kiki_core::contracts::ToolOutcome::Blocked),
                        version: request.version,
                        executed: false,
                        blocked_reason: Some("NOT_IMPLEMENTED".into()),
                        suggestions: Some(vec![
                            "SIMULATION: deduplication capacity reached; restart explicitly".into(),
                        ]),
                        trace_id: request.trace_id,
                        timestamp: request.timestamp,
                    },
                );
            }
        }
        let fingerprint = serde_json::to_string(&request).unwrap_or_default();
        let intent = request.intent.clone();
        let payload = request.payload.clone();
        let trace_id = request.trace_id.clone();
        let session_event_coordinator = self.session_event_coordinator.clone();

        if let (Some(coordinator), Some(trace_id)) =
            (session_event_coordinator.as_ref(), trace_id.as_deref())
        {
            coordinator.queue_action_dispatched(trace_id, &intent);
        }

        let mut simulated_context;
        let validation_ctx = if self
            .simulation
            .as_ref()
            .is_some_and(|sim| sim.scenario == simulation::SimulationScenario::Stale)
        {
            simulated_context = validation_ctx.clone();
            simulated_context.all_recipients.clear();
            simulated_context.recipients_on_active_freq.clear();
            &simulated_context
        } else {
            validation_ctx
        };
        let is_checklist = self.simulation.is_none()
            && (intent.starts_with("CHK.") || intent.starts_with("CHECKLIST."));

        // ToolBridge executes system actions itself. Reject unsupported
        // simulation intents before that side-effecting boundary is reached.
        let mut response = if self.simulation.is_some() && !intent.starts_with("COMMS.") {
            ToolResponse {
                outcome: None,
                version: request.version,
                executed: false,
                blocked_reason: Some("NOT_IMPLEMENTED".into()),
                suggestions: Some(vec!["SIMULATION: only COMMS execution is supported".into()]),
                trace_id: request.trace_id,
                timestamp: request.timestamp,
            }
        } else if is_checklist {
            self.execute_checklist_action(&request, validation_ctx)
        } else {
            self.tool_bridge
                .execute_with_audience(validation_ctx, request, audience)
        };

        if let Some(sim) = &mut self.simulation {
            if response.executed {
                sim.apply(&mut response, &intent);
            }
        } else if response.executed {
            if intent.starts_with("COMMS.") {
                // Match ToolBridge's explicit-recipient interpretation; absent,
                // non-string, and empty values retain DCS's default selection.
                let recipient = payload
                    .as_ref()
                    .and_then(|payload| payload.get("recipient"))
                    .and_then(|value| value.as_str())
                    .filter(|value| !value.is_empty());
                let cmd = DcsCommandBuilder::comm_send_addressed(&intent, recipient, audience);
                self.admit_command(cmd, &mut response, expected_context.as_ref());
            } else if intent.starts_with("JESTER.") {
                let mapping = kiki_core::aircraft::AircraftCommands::load_f14()
                    .lookup_by_intent_id(&intent)
                    .filter(|entry| entry.verified);
                // Callers supply semantic parameters; Core owns catalog mappings
                // and the conversion to raw device values.
                let parameter_value = mapping.and_then(|entry| {
                    entry.value_parameter.as_ref().map(|parameter| {
                        kiki_dcs::vaicom::jester::tuning::parameter_value(
                            &parameter.name,
                            &parameter.encoding,
                            payload.as_ref(),
                        )
                    })
                });
                let invalid_arguments =
                    mapping.is_some_and(|entry| {
                        if parameter_value.as_ref().is_some_and(Result::is_err) {
                            return true;
                        }
                        if entry.value_parameter.is_none()
                            && entry.device_id.zip(entry.command_id).is_some_and(
                                |(device, command)| dcs_attachment::is_radar_knob(device, command),
                            )
                        {
                            return payload.as_ref().is_some_and(|p| {
                                p.as_object()
                                    .is_none_or(|fields| fields.keys().any(|k| k != "input"))
                            });
                        }
                        let raw_override = entry.device_id == Some(1)
                            && payload.as_ref().is_some_and(|p| {
                                [
                                    "device",
                                    "device_id",
                                    "command",
                                    "command_id",
                                    "value",
                                    "sequence",
                                ]
                                .iter()
                                .any(|key| p.get(key).is_some())
                            });
                        let unexpected_parameter = entry.value_parameter.is_none()
                            && payload.as_ref().is_some_and(|p| {
                                ["index", "channel", "band", "mode", "degrees"]
                                    .iter()
                                    .any(|key| p.get(key).is_some())
                            });
                        raw_override || unexpected_parameter
                    });
                let direct_action = mapping
                    .filter(|entry| matches!(entry.command_type.as_str(), "direct" | "set"))
                    .filter(|_| !invalid_arguments)
                    .and_then(|entry| {
                        let value = match &parameter_value {
                            Some(result) => *result.as_ref().ok()?,
                            None => entry.value.filter(|value| value.is_finite())?,
                        };
                        Some(DcsCommandBuilder::device_action(
                            entry.device_id?,
                            entry.command_id?,
                            Some(value),
                        ))
                    });
                let mut sequence_override: Option<Vec<u8>> = None;

                if let Some(ref payload) = payload {
                    if let Some(seq) = payload.get("sequence").and_then(|v| v.as_array()) {
                        let mut parsed: Vec<u8> = Vec::with_capacity(seq.len());
                        let mut ok = true;

                        for item in seq {
                            let Some(n) = item.as_u64() else {
                                ok = false;
                                break;
                            };
                            if n > u8::MAX as u64 {
                                ok = false;
                                break;
                            }
                            parsed.push(n as u8);
                        }

                        if ok && !parsed.is_empty() {
                            sequence_override = Some(parsed);
                        }
                    }
                }

                // Overrides apply only to known menu commands. Direct mappings
                // always come from Core's catalog, never caller device fields.
                let resolved_sequence = mapping
                    .filter(|entry| entry.command_type == "menu")
                    .and_then(|_| {
                        sequence_override.or_else(|| {
                            self.tool_bridge
                                .catalog()
                                .find_by_id(&intent)
                                .and_then(|entry| entry.sequence.clone())
                        })
                    })
                    .filter(|sequence| !sequence.is_empty());

                if invalid_arguments {
                    response.executed = false;
                    response.blocked_reason = Some("INVALID_ARGUMENTS".into());
                } else if let Some(cmd) = direct_action {
                    self.admit_command(cmd, &mut response, expected_context.as_ref());
                } else if let Some(sequence) = resolved_sequence {
                    let cmd = kiki_dcs::dcs_lua::protocol::DcsCommand::JesterCommand {
                        id: format!("jester-{}", uuid::Uuid::new_v4()),
                        payload: kiki_dcs::dcs_lua::protocol::JesterCommandPayload {
                            sequence,
                            intent_id: Some(intent.clone()),
                        },
                    };
                    self.admit_command(cmd, &mut response, expected_context.as_ref());
                } else {
                    response.executed = false;
                    response.blocked_reason = Some("NOT_IMPLEMENTED".to_string());
                    log::warn!(
                        "[Core] No verified Jester execution mapping found for intent {}",
                        intent
                    );
                }
            }
        }

        if response.outcome.is_none() {
            response.outcome = Some(if response.executed {
                kiki_core::contracts::ToolOutcome::Executed
            } else {
                kiki_core::contracts::ToolOutcome::Blocked
            });
        }
        if let (Some(sim), Some(trace)) = (&mut self.simulation, response.trace_id.clone()) {
            sim.results.insert(trace, (fingerprint, response.clone()));
        }
        let queued = matches!(
            response.outcome,
            Some(kiki_core::contracts::ToolOutcome::Queued)
        );
        if response.executed {
            if let (Some(coordinator), Some(trace_id)) =
                (session_event_coordinator.as_ref(), trace_id.as_deref())
            {
                if queued {
                    coordinator.queue_action_queued(trace_id, &intent);
                } else {
                    coordinator.queue_action_completed(trace_id, &intent);
                }
                if !coordinator.has_voice_correlation(trace_id) {
                    coordinator.flush_action_outcomes(trace_id);
                }
            }
        } else if let (Some(reason), Some(coordinator), Some(trace_id)) = (
            response.blocked_reason.as_deref(),
            session_event_coordinator.as_ref(),
            trace_id.as_deref(),
        ) {
            coordinator.queue_action_blocked(trace_id, &intent, reason);
            if !coordinator.has_voice_correlation(trace_id) {
                coordinator.flush_action_outcomes(trace_id);
            }
        }

        self.logger.record_tool(kiki_core::logging::ToolLog {
            intent: &intent,
            executed: response.executed,
            outcome: response.outcome.clone(),
            blocked_reason: response.blocked_reason.as_deref(),
            trace_id: trace_id.as_deref(),
        });

        if is_checklist {
            self.publish_result(crate::live_feedback::ResultFact::ChecklistResponse(
                &response,
            ));
            response
        } else {
            self.finish_response(&intent, response)
        }
    }

    pub(crate) fn publish_result(&self, result: crate::live_feedback::ResultFact<'_>) {
        self.live_feedback.publish(result);
    }

    pub(crate) fn finish_response(&self, intent: &str, response: ToolResponse) -> ToolResponse {
        if let Some(outcome) = response.outcome.clone() {
            self.publish_result(crate::live_feedback::ResultFact::Action {
                intent,
                outcome,
                reason: response.blocked_reason.as_deref(),
                trace: response.trace_id.as_deref(),
            });
        }
        response
    }

    /// Admission is the only synchronous fact available for queued DCS commands.
    fn admit_command(
        &self,
        cmd: kiki_dcs::dcs_lua::protocol::DcsCommand,
        response: &mut ToolResponse,
        expected: Option<&kiki_core::mission_context::Binding>,
    ) {
        use kiki_core::contracts::ToolOutcome;
        use tokio::sync::mpsc::error::TrySendError;
        let cmd = match expected {
            Some(binding) => DcsCommand::Bound {
                expected_context: binding.clone(),
                command: Box::new(cmd),
            },
            None => cmd,
        };
        let try_send = || self.command_tx.try_send(cmd);
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let radio = PTT_COMMITTED_RADIO.try_with(Clone::clone).ok();
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let radio: Option<kiki_api::world_model::CommittedRadioContext> = None;
        let admission = self
            .context_fence
            .as_ref()
            .map(|fence| fence.lock().expect("context dispatch fence"));
        let queued = match (radio, &admission) {
            (Some(radio), Some(fence)) if radio.binding() == expected => {
                match radio.with_dispatch_context(fence, try_send) {
                    kiki_api::world_model::RadioAccess::Current(result) => Some(result),
                    _ => None,
                }
            }
            (Some(_), _) => None,
            (None, _) => {
                let permitted = expected.is_none_or(|expected| {
                    admission
                        .as_ref()
                        .is_some_and(|current| current.permits(expected))
                });
                permitted.then(try_send)
            }
        };
        drop(admission);
        let Some(queued) = queued else {
            response.executed = false;
            response.outcome = Some(ToolOutcome::Blocked);
            response.blocked_reason = Some("context_changed".into());
            return;
        };
        match queued {
            Ok(()) => {
                response.outcome = Some(ToolOutcome::Queued);
            }
            Err(error) => {
                let reason = match error {
                    TrySendError::Full(_) => "COMMAND_QUEUE_FULL",
                    TrySendError::Closed(_) => "COMMAND_QUEUE_CLOSED",
                };
                response.executed = false;
                response.outcome = Some(ToolOutcome::Blocked);
                response.blocked_reason = Some(reason.to_string());
                warn!("Command admission rejected: {}", reason);
            }
        }
    }
}

impl ApiRuntime for CoreRuntime {
    fn local_tool_catalog(&self, world: &WorldModel) -> serde_json::Value {
        crate::core_tools::local_catalog(self, world)
    }

    fn call_local_observed_read(
        &self,
        world: &kiki_api::world_model::WorldModel,
        name: &str,
        arguments: &serde_json::Value,
        binding: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        crate::core_tools::local_observed_read(self, world, name, arguments, binding)
    }

    fn call_local_read(
        &self,
        world: &WorldModel,
        name: &str,
        arguments: &serde_json::Value,
        binding: &serde_json::Value,
    ) -> Option<serde_json::Value> {
        crate::core_tools::local_read(self, world, name, arguments, binding)
    }

    fn call_local_tool(
        &mut self,
        world: &WorldModel,
        name: &str,
        arguments: &serde_json::Value,
        binding: &serde_json::Value,
        trace_id: Option<&str>,
    ) -> Option<serde_json::Value> {
        crate::core_tools::local_call(self, world, name, arguments, binding, trace_id)
    }

    fn process_tool_request(
        &mut self,
        validation_ctx: &ToolValidationContext,
        request: ToolRequest,
    ) -> ToolResponse {
        self.process_tool_request(validation_ctx, request)
    }

    fn resolve_capabilities(
        &self,
        validation_ctx: &ToolValidationContext,
        recipient_class_filter: Option<RecipientClass>,
    ) -> Vec<CallabilityEntry> {
        self.resolve_capabilities(validation_ctx, recipient_class_filter)
    }
}

impl kiki_speech::dispatch::IntentExecutor for CoreRuntime {
    fn execute(
        &mut self,
        validation_ctx: &kiki_api::world_model::ToolValidationContext,
        request: kiki_core::contracts::ToolRequest,
        audience: Option<kiki_core::routing::CommAudience>,
    ) -> kiki_core::contracts::ToolResponse {
        let mut request = request;
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        if let Ok(binding) = PTT_COMMITTED_RADIO.try_with(|radio| radio.binding().cloned()) {
            request.expected_context = binding;
        }
        if audience == Some(kiki_core::routing::CommAudience::OwnFlight) {
            request.expected_context = PTT_FLIGHT_BINDING.try_with(Clone::clone).ok();
        }
        self.process_request_with_audience(validation_ctx, request, audience)
    }
}

#[cfg(test)]
mod tests {
    use super::{CoreRuntime, WorldModel};
    use crate::session_events::SessionEventCoordinator;
    use crate::ux_events::CollectingEventSink;
    use std::sync::Arc;
    use tokio::sync::{broadcast, mpsc};

    #[test]
    fn process_tool_request_writes_jsonl_to_session_dir() {
        use kiki_core::contracts::ToolRequest;
        use tempfile::TempDir;

        // Isolated per-test temp dir; auto-removed on drop.
        let session_dir = TempDir::with_prefix("kiki-runtime-jsonl-test-").unwrap();

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(1);
        let mut runtime = CoreRuntime::new(
            command_tx,
            false,
            overlay_tx,
            Some(session_dir.path().to_path_buf()),
            None,
            None,
        );

        // Build a minimal ToolValidationContext from a default WorldModel
        let world_model = WorldModel::default();
        let validation_ctx = world_model.validation_context();

        let request = ToolRequest {
            expected_context: None,
            version: "1".to_string(),
            intent: "TEST.NOOP".to_string(),
            payload: None,
            context_id: "test-ctx-001".to_string(),
            trace_id: Some("test-trace-001".to_string()),
            timestamp: None,
        };
        runtime.process_tool_request(&validation_ctx, request);

        // Verify JSONL file was created with at least one valid line
        let files: Vec<_> = std::fs::read_dir(session_dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert!(!files.is_empty(), "session log file should be created");

        let content = std::fs::read_to_string(files[0].path()).unwrap();
        assert!(!content.is_empty(), "session log should have content");
        let first_line = content.lines().next().unwrap();
        let parsed: serde_json::Value = serde_json::from_str(first_line).unwrap();
        assert!(parsed.get("timestamp_ms").is_some());
        assert_eq!(parsed["kind"], "ToolExecuted");
        // With flatten+tag serde, intent is at the top level
        assert!(parsed.get("intent").is_some());
    }

    #[test]
    fn process_tool_request_emits_action_outcome_for_external_trace() {
        use kiki_core::contracts::ToolRequest;

        let (command_tx, _command_rx) = mpsc::channel(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(1);
        let mut runtime = CoreRuntime::new(command_tx, false, overlay_tx, None, None, None);
        let world_model = WorldModel::default();
        let validation_ctx = world_model.validation_context();
        let sink = Arc::new(CollectingEventSink::new());
        runtime.set_session_event_coordinator(Some(Arc::new(SessionEventCoordinator::new(
            sink.clone(),
        ))));

        let request = ToolRequest {
            expected_context: None,
            version: "1".to_string(),
            intent: "TEST.NOOP".to_string(),
            payload: None,
            context_id: "ctx-external-1".to_string(),
            trace_id: Some("trace-external".to_string()),
            timestamp: None,
        };

        runtime.process_tool_request(&validation_ctx, request);

        assert!(sink.events().iter().any(|(channel, payload)| {
            channel == "action-outcome" && payload["trace_id"] == "trace-external"
        }));
    }
}
