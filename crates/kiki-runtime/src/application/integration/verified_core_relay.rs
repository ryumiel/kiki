//! Protected relay transport with a local runtime source supplied by Integration.

use std::{
    io,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::core_tools::{mission_ref, owns_world, relay_capabilities};
#[cfg(test)]
use crate::{application::integration::activity::MissionObservation, core_tools::flight_status};
use serde_json::{json, Value};

#[path = "condition_delivery.rs"]
mod record_delivery;
use record_delivery::RecordDelivery;
#[path = "local_core_observation.rs"]
mod local_core_observation;
#[path = "world_model.rs"]
mod world_model;

fn attach_instruction_refs(frame: &mut Value, raw: &std::ffi::OsStr) -> io::Result<()> {
    let invalid = || {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid DCS instruction references",
        )
    };
    let definition = frame.get_mut("activity_definition").ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::Unsupported,
            "DCS instructions require Activity definitions",
        )
    })?;
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Reference {
        source: String,
        path: String,
        role: String,
    }
    let refs: Vec<Reference> =
        serde_json::from_str(raw.to_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
    if definition["activity_id"] != "dcs"
        || !(1..=16).contains(&refs.len())
        || refs.iter().any(|r| {
            r.role != "assistant"
                || r.source.is_empty()
                || r.source.len() > 64
                || !r
                    .source
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || r.path.chars().count() > 512
                || r.path.rsplit('/').next().is_none_or(|name| name.len() <= 3)
                || !r.path.to_ascii_lowercase().ends_with(".md")
                || r.path.contains(['\\', ':', '\r', '\n', '\0'])
                || r.path
                    .split('/')
                    .any(|p| matches!(p, "" | "." | "..") || p.eq_ignore_ascii_case(".git"))
        })
    {
        return Err(invalid());
    }
    definition["instruction_refs"] = Value::Array(
        refs.into_iter()
            .map(|r| json!({"source":r.source, "path":r.path, "role":r.role}))
            .collect(),
    );
    Ok(())
}

#[test]
fn required_instruction_refs_never_downgrade() {
    let refs = r#"[{"source":"manual","path":"guide.md","role":"assistant"}]"#;
    assert!(attach_instruction_refs(&mut json!({}), refs.as_ref()).is_err());
    let mut frame = json!({"activity_definition":{"activity_id":"dcs"}});
    let mut other = json!({"activity_definition":{"activity_id":"other"}});
    assert!(attach_instruction_refs(&mut other, refs.as_ref()).is_err());
    for bad in [
        r#"[{"source":"manual","path":".md","role":"assistant"}]"#,
        r#"[{"source":"manual","path":"dir/.md","role":"assistant"}]"#,
        r#"[{"source":"manual","path":"dir/.GiT/guide.md","role":"assistant"}]"#,
        r#"[{"source":"manual","path":"dir//guide.md","role":"assistant"}]"#,
        "[]",
        "null",
        r#"[{"source":"manual","path":"../guide.md","role":"assistant"}]"#,
        r#"[{"source":"manual","path":"guide.md","role":"assistant","body":"bad"}]"#,
    ] {
        assert!(attach_instruction_refs(&mut frame, bad.as_ref()).is_err());
    }
    attach_instruction_refs(&mut frame, refs.as_ref()).unwrap();
    assert_eq!(
        frame["activity_definition"]["instruction_refs"][0]["path"],
        "guide.md"
    );
}

pub(crate) const TIMER_FEATURE: &str = "rio-mission-timers/1";
pub(crate) const WORLD_FEATURE: &str = "world-model/2";
use local_core_observation::{LocalCoreObserver, Observation};
#[path = "records.rs"]
mod records;
use crate::application::integration::flight_note_store::FlightNoteStore;

use crate::application::integration::{
    activity,
    core_relay_write::{
        CoreRelayWriteGate, Invocation, LocalCoreWriter, MissionRef, PublicationRef,
        VerifiedPublication, Withdrawal,
    },
};

pub(crate) const FEATURE: &str = "scoped-relay/1";
pub(crate) const ACTIVITY_FEATURE: &str = "core-activity-registration/1";
pub(crate) const NOTICE_FEATURE: &str = "core-relay-notices/1";
pub(crate) const RECORDS_FEATURE: &str = "core-relay-records/2";

type Write = dyn Fn(&str, &MissionRef, &[u8]) -> io::Result<Value> + Send + Sync;
struct PinnedWriter(Box<Write>);

impl LocalCoreWriter for PinnedWriter {
    type Output = Value;

    fn try_submit(
        &self,
        instance: &str,
        mission: &MissionRef,
        request: &[u8],
    ) -> io::Result<Value> {
        (self.0)(instance, mission, request)
    }
}

#[derive(Clone)]
struct VerifiedLocalCore {
    observation: Observation,
    capabilities: Value,
    writer: Arc<PinnedWriter>,
}

impl VerifiedLocalCore {
    fn same_runtime(&self, other: &Self) -> bool {
        self.observation.instance == other.observation.instance
            && Arc::ptr_eq(&self.writer, &other.writer)
    }

    fn unchanged(&self, other: &Self) -> bool {
        self.same_runtime(other)
            && self.observation.mission == other.observation.mission
            && self.capabilities == other.capabilities
    }
}

type LocalSource =
    dyn Fn(Option<&activity::MissionObservation>) -> Option<VerifiedLocalCore> + Send;

/// Offers Integration's local Core on a protected connection. Rio's enrollment
/// grant independently authorizes publication during feature negotiation.
pub struct VerifiedCoreRelay {
    local: Box<LocalSource>,
    projector: activity::Projector,
    gate: CoreRelayWriteGate<PinnedWriter>,
    publish_activity_definition: bool,
    world_enabled: bool,
    rio_timers: bool,
    world: Option<world_model::Publisher>,
    record_delivery: Option<RecordDelivery>,
    phase: Phase,
}

enum Phase {
    Disabled,
    Idle {
        previous: Option<PublicationRef>,
    },
    Publishing {
        request: u32,
        previous: Option<PublicationRef>,
        local: VerifiedLocalCore,
        deadline: Instant,
    },
    Active {
        reference: PublicationRef,
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        core_ref: Option<String>,
        local: VerifiedLocalCore,
        timer_cursor: u64,
        validity_last: Option<Value>,
    },
    Withdrawing {
        withdrawal: Withdrawal,
        deadline: Instant,
    },
}

impl VerifiedCoreRelay {
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn publishes_selected_core(
        &self,
        activities: &kiki_desktop_contracts::activity::ActivityClient,
    ) -> bool {
        use kiki_desktop_contracts::activity::Selection;
        let Phase::Active {
            core_ref: Some(published),
            ..
        } = &self.phase
        else {
            return false;
        };
        matches!(
            activities.snapshot().and_then(|s| s.selection.as_ref()),
            Some(Selection::Module { core_ref, .. }) if core_ref == published
        )
    }

    pub(crate) fn select_supervised_activity(
        &self,
        activities: &kiki_desktop_contracts::activity::ActivityClient,
        id: u32,
    ) -> Option<Value> {
        use kiki_desktop_contracts::activity::{Activity, Target};

        if !matches!(self.phase, Phase::Active { .. }) {
            return None;
        }
        let snapshot = activities.snapshot()?;
        let [core] = snapshot.cores.as_slice() else {
            return None;
        };
        if snapshot.selection.is_some() {
            return None;
        }
        activities.start(
            id,
            Activity::Module(core.activity.clone()),
            Some(Target::CoreRef(&core.core_ref)),
        )
    }

    pub(crate) fn with_preferences(
        mut self,
        preferences: kiki_core::conversation_prompts::PromptPair,
    ) -> Self {
        self.projector.set_preferences(preferences);
        self
    }

    #[cfg(test)]
    pub(crate) fn negotiate_inert_replay(&mut self, hello: &Value) {
        let features = hello["optional_features"].as_array().unwrap();
        for required in [
            FEATURE,
            ACTIVITY_FEATURE,
            NOTICE_FEATURE,
            RECORDS_FEATURE,
            kiki_desktop_contracts::activity::FEATURE,
            kiki_desktop_contracts::activity::MODULE_FEATURE,
        ] {
            assert!(
                features.iter().any(|feature| feature == required),
                "{required}"
            );
        }
        self.negotiate_with_store(hello, || None);
        self.projector
            .set_preferences(kiki_core::conversation_prompts::PromptPair {
                user_profile: "Inert owner profile".into(),
                ai_persona: "Inert owner style".into(),
            });
    }

    pub(crate) fn negotiate_activity_definition(&mut self, hello: &Value) {
        self.negotiate_with_store(hello, || FlightNoteStore::default_profile().ok());
    }

    fn negotiate_with_store(
        &mut self,
        hello: &Value,
        store: impl FnOnce() -> Option<FlightNoteStore>,
    ) {
        self.publish_activity_definition =
            hello["optional_features"]
                .as_array()
                .is_some_and(|features| {
                    features.iter().any(|feature| feature == ACTIVITY_FEATURE)
                        && features.iter().any(|feature| {
                            feature == kiki_desktop_contracts::activity::MODULE_FEATURE
                        })
                });
        self.world_enabled = self.publish_activity_definition
            && hello["optional_features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|v| v == FEATURE))
            && hello["optional_features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|v| v == WORLD_FEATURE));
        self.rio_timers = self.world_enabled
            && hello["optional_features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|v| v == TIMER_FEATURE));
        self.world = None;
        if self.publish_activity_definition
            && hello["optional_features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|feature| feature == NOTICE_FEATURE))
        {
            let mut delivery = RecordDelivery::default();
            if hello["optional_features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|feature| feature == RECORDS_FEATURE))
            {
                delivery.enable_records(records::Records::new(store()));
            }
            self.record_delivery = Some(delivery);
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn retire_local(&mut self) {
        self.local = Box::new(|_| None);
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn local_retirement_complete(&self) -> bool {
        matches!(self.phase, Phase::Idle { .. } | Phase::Disabled)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn replace_local(&mut self, mut replacement: Self) -> io::Result<()> {
        if !self.local_retirement_complete() {
            return Err(unavailable());
        }
        std::mem::swap(&mut self.local, &mut replacement.local);
        Ok(())
    }

    pub(crate) fn from_local_runtime(
        instance: String,
        world: &Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
        runtime: &Arc<tokio::sync::RwLock<crate::runtime::CoreRuntime>>,
    ) -> Self {
        let observer = LocalCoreObserver::new(instance, world, runtime);
        let writer_world = Arc::downgrade(world);
        let writer_runtime = Arc::downgrade(runtime);
        let writer = Arc::new(PinnedWriter(Box::new(move |instance, mission, request| {
            let (Some(world), Some(runtime)) = (writer_world.upgrade(), writer_runtime.upgrade())
            else {
                return Ok(Value::Null);
            };
            let request: Value = serde_json::from_slice(request)?;
            if retryable_read(&request) {
                let (Ok(world), Ok(runtime)) = (world.try_read(), runtime.try_read()) else {
                    return Err(io::ErrorKind::WouldBlock.into());
                };
                if !owns_world(&runtime, &world)
                    || mission_ref(&world, instance).as_ref() != Some(mission)
                {
                    return Ok(Value::Null);
                }
                return crate::core_tools::run_observed_read_with_validity(
                    &runtime, &world, &request,
                );
            }
            let (Ok(world), Ok(mut runtime)) = (world.try_read(), runtime.try_write()) else {
                return Ok(Value::Null);
            };
            if !owns_world(&runtime, &world)
                || mission_ref(&world, instance).as_ref() != Some(mission)
            {
                return Ok(Value::Null);
            }
            // The verified write is a permit only. Direct Core callers still
            // use run_mutation and own their independent timer IDs.
            if matches!(
                request["capability_id"].as_str(),
                Some(records::START_TIMER | records::CANCEL_TIMER)
            ) {
                return Ok(json!({"timer_authorized":true}));
            }
            crate::core_tools::run_mutation(&world, &mut runtime, &request)
        })));
        Self::from_observer(move |frozen| {
            let observation = observer.observe_unless_frozen(frozen)?;
            Some(VerifiedLocalCore {
                capabilities: relay_capabilities(observation.mission.binding()),
                observation,
                writer: writer.clone(),
            })
        })
    }

    #[cfg(test)]
    fn from_source(local: impl Fn() -> Option<VerifiedLocalCore> + Send + 'static) -> Self {
        Self::from_observer(move |_| local())
    }

    fn from_observer(
        local: impl Fn(Option<&activity::MissionObservation>) -> Option<VerifiedLocalCore>
            + Send
            + 'static,
    ) -> Self {
        Self {
            local: Box::new(local),
            projector: activity::Projector::default(),
            gate: CoreRelayWriteGate::default(),
            publish_activity_definition: false,
            world_enabled: false,
            rio_timers: false,
            world: None,
            record_delivery: None,
            phase: Phase::Idle { previous: None },
        }
    }

    pub(crate) fn world_submitted(&mut self, frame: &Value) {
        if let Some(world) = &mut self.world {
            world.submitted(frame, Instant::now());
        }
    }

    /// The caller owns the next completion on this connection. Never start
    /// another publication or pull unrelated timers and results into it.
    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn prepare_input(
        &mut self,
        prepared: bool,
    ) -> impl FnOnce() -> io::Result<Vec<Value>> + '_ {
        // mission_ref reads the same dispatch fence as a committed radio.
        // Stage the verified rows before trying that fence. Busy can drop
        // the commit closure, but a cache-only retry must retain this cut.
        use world_model::CompletionRefresh;
        let ready = match (&mut self.phase, &mut self.world) {
            // An earlier completion batch may have waited on TLS. Consume
            // only the coalesced refresh acquired in that window.
            (Phase::Active { .. }, Some(model)) if prepared => {
                model.completion_refresh == CompletionRefresh::Staged || model.completion_tail
            }
            (Phase::Active { local, .. }, Some(model)) => {
                (self.local)(model.completion_tail.then_some(&local.observation.mission))
                    .filter(|current| current.unchanged(local))
                    .is_some_and(|current| {
                        let current = current.observation;
                        if current.mission.binding().is_none() {
                            return false;
                        }
                        if current.freshly_verified && !model.completion_tail {
                            model.capture_observation(&current);
                            local.observation.validity = current.validity;
                        }
                        true
                    })
            }
            _ => false,
        };
        move || {
            if !ready {
                return Ok(Vec::new());
            }
            let frames = self.commit_input()?;
            if let Some(model) = &mut self.world {
                model.completion_refresh = if prepared && !frames.is_empty() {
                    CompletionRefresh::Draining
                } else {
                    CompletionRefresh::Idle
                };
            }
            Ok(frames)
        }
    }

    #[cfg(test)]
    pub(crate) fn complete_input(&mut self) -> io::Result<Vec<Value>> {
        self.prepare_input(false)()
    }

    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    fn commit_input(&mut self) -> io::Result<Vec<Value>> {
        let mut frames = Vec::new();
        let Phase::Active {
            reference,
            local,
            validity_last,
            ..
        } = &mut self.phase
        else {
            return Ok(frames);
        };
        let Some(model) = self.world.as_mut() else {
            return Ok(frames);
        };
        // A blocked refresh can already have staged a verified cut. A cache
        // hit preserves that cut without attesting any new observations.
        if validity_last.as_ref() != Some(&local.observation.validity) {
            frames.push(Self::validity_frame(
                &mut self.projector,
                reference,
                &local.observation,
            )?);
            *validity_last = Some(local.observation.validity.clone());
        }
        if let Some(delta) = model.complete_input(reference)? {
            frames.push(delta);
        }
        Ok(frames)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn completion_tail(&self) -> bool {
        self.world
            .as_ref()
            .is_some_and(|model| model.completion_tail)
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn retire_input(&mut self) {
        // Keep the pending socket submission and remaining rows, but let a
        // subsequent input capture its own observations after cancellation.
        if let Some(model) = &mut self.world {
            model.completion_tail = false;
            model.completion_refresh = world_model::CompletionRefresh::Idle;
        }
    }

    fn validity_frame(
        projector: &mut activity::Projector,
        reference: &PublicationRef,
        current: &Observation,
    ) -> io::Result<Value> {
        let mut stamp = projector.accept(&current.instance, &current.mission, &current.validity)?;
        stamp["type"] = json!("core_relay_observation_validity");
        stamp["provider_id"] = json!(reference.provider);
        stamp["publication_id"] = json!(reference.publication);
        Ok(stamp)
    }

    pub(crate) fn is_server_frame(message: &Value) -> bool {
        matches!(
            message["type"].as_str(),
            Some(
                "core_relay_publish_reply"
                    | "core_relay_withdraw_reply"
                    | "core_relay_invoke"
                    | "core_relay_notice_scope"
                    | "world_resync"
                    | "core_relay_notice_status"
            )
        )
    }

    #[cfg(test)]
    pub(crate) fn refresh(
        &mut self,
        conversation: &str,
        reserve: impl FnOnce() -> Option<u32>,
    ) -> io::Result<Option<Value>> {
        self.refresh_with_observation_capacity(conversation, true, reserve)
    }

    pub(crate) fn refresh_with_observation_capacity(
        &mut self,
        conversation: &str,
        observation_capacity: bool,
        reserve: impl FnOnce() -> Option<u32>,
    ) -> io::Result<Option<Value>> {
        self.gate.set_conversation(conversation.to_owned());
        let frozen = !observation_capacity
            && self.world.as_ref().is_some_and(|model| {
                model.completion_tail
                    || model.completion_refresh == world_model::CompletionRefresh::Draining
            });
        let previous = match &mut self.phase {
            Phase::Disabled => return Ok(None),
            Phase::Idle { previous } => previous.clone(),
            Phase::Active {
                reference,
                local,
                timer_cursor,
                validity_last,
                ..
            } => match (self.local)(frozen.then_some(&local.observation.mission)) {
                Some(current) if current.unchanged(local) => {
                    let current = current.observation;
                    if current.mission.binding().is_none() {
                        return Ok(None);
                    }
                    let owns_records = self
                        .record_delivery
                        .as_ref()
                        .is_some_and(RecordDelivery::owns_records);
                    if let Some(delivery) = &mut self.record_delivery {
                        if current.freshly_verified || (frozen && !current.record_sample.is_null())
                        {
                            delivery.observe(reference, &current.record_sample);
                        }
                    }
                    if let Some(model) = self.world.as_mut().filter(|_| current.freshly_verified) {
                        use world_model::CompletionRefresh;
                        if frozen {
                            return Ok(None);
                        }
                        model.completion_refresh = if observation_capacity {
                            CompletionRefresh::Idle
                        } else {
                            CompletionRefresh::Staged
                        };
                        model.capture_observation(&current);
                        local.observation.validity.clone_from(&current.validity);
                    }
                    if !observation_capacity {
                        return Ok(None);
                    }
                    if current.freshly_verified && validity_last.as_ref() != Some(&current.validity)
                    {
                        *validity_last = Some(current.validity.clone());
                        return Self::validity_frame(&mut self.projector, reference, &current)
                            .map(Some);
                    }
                    if let Some(model) = self.world.as_mut().filter(|_| current.freshly_verified) {
                        if let Some(frame) = model.flush(reference, Instant::now())? {
                            return Ok(Some(frame));
                        }
                    }
                    if !owns_records {
                        if let Some((seq, id)) = current
                            .timer_completions
                            .iter()
                            .find(|(seq, _)| *seq > *timer_cursor)
                        {
                            *timer_cursor = *seq;
                            return Ok(Some(json!({"type":"core_relay_timer_elapsed",
                                "provider_id":reference.provider,"publication_id":reference.publication,"timer_id":id})));
                        }
                    }
                    if let Some(frame) = self
                        .record_delivery
                        .as_mut()
                        .and_then(|delivery| delivery.next_frame(reference))
                    {
                        return Ok(Some(frame));
                    }
                    return Ok(None);
                }
                Some(current) if current.same_runtime(local) => {
                    let previous = reference.clone();
                    return self.publish(current, Some(previous), reserve);
                }
                _ => {
                    let withdrawal = Withdrawal {
                        request_id: reserve().ok_or_else(unavailable)?,
                        publication: reference.clone(),
                    };
                    if !self.gate.begin_withdrawal(withdrawal.clone()) {
                        return Err(unavailable());
                    }
                    let frame = json!({"type":"core_relay_withdraw", "request_id":withdrawal.request_id,
                        "provider_id":withdrawal.publication.provider, "publication_id":withdrawal.publication.publication});
                    self.phase = Phase::Withdrawing {
                        withdrawal,
                        deadline: deadline(),
                    };
                    return Ok(Some(frame));
                }
            },
            Phase::Publishing { deadline, .. } | Phase::Withdrawing { deadline, .. } => {
                return if Instant::now() >= *deadline {
                    Err(unavailable())
                } else {
                    Ok(None)
                };
            }
        };
        // A verified runtime can register before it has a usable context.
        if let Some(current) =
            (self.local)(None).filter(|current| current.observation.freshly_verified)
        {
            self.publish(current, previous, reserve)
        } else {
            Ok(None)
        }
    }

    fn publish(
        &mut self,
        local: VerifiedLocalCore,
        previous: Option<PublicationRef>,
        reserve: impl FnOnce() -> Option<u32>,
    ) -> io::Result<Option<Value>> {
        let request = reserve().ok_or_else(unavailable)?;
        let stamp = self.projector.accept(
            &local.observation.instance,
            &local.observation.mission,
            &local.observation.validity,
        )?;
        let mut frame = self.projector.publication(
            stamp,
            &local.observation.mission,
            &local.capabilities,
            self.publish_activity_definition,
        );
        if let Some(raw) = std::env::var_os("KIKI_DCS_INSTRUCTION_REFS") {
            attach_instruction_refs(&mut frame, &raw)?;
        }
        self.world = local
            .observation
            .mission
            .binding()
            .filter(|_| self.world_enabled)
            .map(|binding| world_model::Publisher::register(&mut frame, binding))
            .transpose()?;
        if self.world.is_some() && !local.observation.player_available {
            // An active mission can have a revision before the first player epoch.
            frame["world_model"]["player"] = json!("unavailable");
        }
        frame["type"] = json!("core_relay_publish_v2");
        frame["request_id"] = json!(request);
        if !self.rio_timers
            || !self
                .record_delivery
                .as_ref()
                .is_some_and(RecordDelivery::owns_records)
        {
            frame["capabilities"]
                .as_array_mut()
                .expect("Core capabilities")
                .retain(|d| {
                    !matches!(
                        d["id"].as_str(),
                        Some(records::START_TIMER | records::CANCEL_TIMER)
                    )
                });
        }

        if self
            .record_delivery
            .as_ref()
            .is_some_and(RecordDelivery::owns_records)
            && local.observation.mission.binding().is_some()
        {
            let mut module = Vec::new();
            let base = frame["capabilities"]
                .as_array_mut()
                .expect("Core capabilities");

            for descriptor in base.iter_mut().filter_map(Value::as_object_mut) {
                descriptor.remove("purpose");
            }
            base.retain(|descriptor| {
                let id = &descriptor["id"];
                if id == records::START_TIMER || id == records::CANCEL_TIMER {
                    module.push(json!({"capability":descriptor}));
                    return false;
                }
                true
            });
            module.extend(records::capabilities());
            frame["module_capabilities"] = Value::Array(module);
        }
        if let Some(previous) = &previous {
            frame["previous_publication_id"] = json!(previous.publication);
        }
        self.phase = Phase::Publishing {
            request,
            previous,
            local,
            deadline: deadline(),
        };
        Ok(Some(frame))
    }

    pub(crate) fn receive(
        &mut self,
        conversation: &str,
        message: &Value,
    ) -> io::Result<Option<Value>> {
        self.gate.set_conversation(conversation.to_owned());
        match message["type"].as_str() {
            Some("world_resync") => {
                if !self.world_enabled {
                    return Err(unavailable());
                }
                if let (Phase::Active { reference, .. }, Some(model)) =
                    (&self.phase, &mut self.world)
                {
                    model.resync(reference, message)
                }
                Ok(None)
            }
            Some("core_relay_publish_reply") => {
                let Phase::Publishing {
                    request,
                    previous,
                    local,
                    ..
                } = &self.phase
                else {
                    return Ok(None);
                };
                if message["request_id"] != *request {
                    return Ok(None);
                }
                if message["result"] == "unavailable" {
                    self.gate.detach();
                    self.phase = Phase::Disabled;
                    return Ok(None);
                }
                if message["result"] != "ok" {
                    return Err(unavailable());
                }
                let reference = reference(message)?;
                let publication = VerifiedPublication {
                    instance: local.observation.instance.clone(),
                    reference: reference.clone(),
                    mission: local.observation.mission.binding().cloned(),
                    owned_writer: local.writer.clone(),
                };
                if !self.gate.publish(publication, previous.as_ref()) {
                    return Err(unavailable());
                }
                self.phase = Phase::Active {
                    reference,
                    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
                    core_ref: message["core_ref"].as_str().map(str::to_owned),
                    local: local.clone(),
                    // Only non-record clients receive the legacy completion stream.
                    timer_cursor: 0,
                    validity_last: Some(local.observation.validity.clone()),
                };
                Ok(None)
            }
            Some("core_relay_withdraw_reply") => {
                let Phase::Withdrawing { withdrawal, .. } = &self.phase else {
                    return Ok(None);
                };
                if message["request_id"] != withdrawal.request_id {
                    return Ok(None);
                }
                if message["result"] == "unavailable"
                    && reference(message)? == withdrawal.publication
                {
                    self.gate.detach();
                    self.phase = Phase::Disabled;
                    return Ok(None);
                }
                if message["result"] != "settled"
                    || reference(message)? != withdrawal.publication
                    || !self.gate.settled(withdrawal)
                {
                    return Err(unavailable());
                }
                self.phase = Phase::Idle {
                    previous: Some(withdrawal.publication.clone()),
                };
                Ok(None)
            }
            Some("core_relay_notice_scope" | "core_relay_notice_status") => {
                let delivery = self
                    .record_delivery
                    .as_mut()
                    .ok_or(io::ErrorKind::InvalidData)?;
                if message["type"] == "core_relay_notice_status" {
                    delivery.status(message);
                } else if message.get("retired_scope_id").is_some() {
                    delivery.retire_scope(conversation, message);
                } else if let Phase::Active {
                    reference, local, ..
                } = &self.phase
                {
                    delivery.scope(
                        conversation,
                        reference,
                        &local.observation.instance,
                        local.observation.mission.binding(),
                        message,
                    );
                }
                Ok(None)
            }
            Some("core_relay_invoke") => self.invoke(conversation, message).map(Some),
            _ => Err(io::ErrorKind::InvalidData.into()),
        }
    }

    pub(crate) fn reject_expired_read(
        &self,
        conversation: &str,
        message: &Value,
    ) -> io::Result<Option<Value>> {
        if message["type"] != "core_relay_invoke" || !retryable_read(message) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let reference = reference(message)?;
        let call = message["call_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let invocation_conversation = message["conversation_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let call_id = call.parse().map_err(|_| io::ErrorKind::InvalidData)?;
        if invocation_conversation == conversation {
            let _ = self.gate.reject(&Invocation {
                conversation,
                publication: &reference,
                call_id,
                request: &[],
            });
        }
        Ok(Some(
            json!({"type":"core_relay_result","provider_id":reference.provider,
            "publication_id":reference.publication,"conversation_id":invocation_conversation,
            "call_id":call,"result":"rejected"}),
        ))
    }

    fn invoke(&mut self, conversation: &str, message: &Value) -> io::Result<Value> {
        let reference = reference(message)?;
        let call = message["call_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let invocation_conversation = message["conversation_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut reply = json!({"type":"core_relay_result","provider_id":reference.provider,"publication_id":reference.publication,
            "conversation_id":invocation_conversation,"call_id":call,"result":"rejected"});
        let Phase::Active { local, .. } = &mut self.phase else {
            return Ok(reply);
        };
        if invocation_conversation != conversation
            || local.observation.mission.binding().is_none()
            || !((self.local)(None).is_some_and(|current| current.unchanged(local)))
        {
            return Ok(reply);
        }
        let request = serde_json::to_vec(message)?;
        let invocation = Invocation {
            conversation,
            publication: &reference,
            call_id: call.parse().map_err(|_| io::ErrorKind::InvalidData)?,
            request: &request,
        };
        let capability = message["capability_id"].as_str().unwrap_or_default();
        let scoped_timer = self
            .record_delivery
            .as_ref()
            .is_some_and(|delivery| delivery.observes_timer(capability));
        if matches!(capability, records::START_TIMER | records::CANCEL_TIMER)
            && !(self.rio_timers && scoped_timer)
        {
            return Ok(reply);
        }
        if message.get("scope_id").is_some() || scoped_timer {
            let Some(delivery) = &mut self.record_delivery else {
                return Ok(reply);
            };
            let Some(current) = (self.local)(None)
                .filter(|current| current.observation.freshly_verified && current.unchanged(local))
            else {
                return Ok(reply);
            };
            if !delivery.allows(&reference, message) {
                return Ok(reply);
            }
            if !scoped_timer {
                if self.gate.reject(&invocation).is_err() {
                    return Ok(reply);
                }
                reply["result"] = json!("executed");
                reply["output"] = delivery.invoke(message, &current.observation.record_sample)?;
                return Ok(reply);
            }
        }
        if !allows_invocation(local, message) {
            return Ok(reply);
        }
        if let Ok(submission) = self
            .gate
            .try_write_retryable(&invocation, retryable_read(message))
        {
            // An error after admission cannot prove that the Core did not act.
            // Closing the attachment lets Rio settle the write as unknown.
            let output = submission?;
            if output.is_null() {
                return Ok(reply);
            }
            if !output.is_object() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            reply["result"] = json!("executed");
            let mut output = output;
            if retryable_read(message) {
                if let Some(validity) = output
                    .as_object_mut()
                    .and_then(|object| object.remove("observation_validity"))
                {
                    // try_write_retryable returns synchronously under this relay's
                    // exclusive borrow. Validate and stamp before yielding the read.
                    let Some(binding) = local.observation.mission.binding() else {
                        return Err(unavailable());
                    };
                    let proof = &output["observation"];
                    let expected = json!({"core_instance_id":local.observation.instance,"mission_id":binding.mission,
                        "generation":binding.generation,"player_revision":binding.player_revision});
                    let deps = proof["scopes"].as_object().ok_or_else(unavailable)?;
                    if proof["binding"] != expected
                        || deps.is_empty()
                        || deps
                            .iter()
                            .any(|(key, value)| !value.is_string() || validity[key] != *value)
                    {
                        return Err(unavailable());
                    }
                    let stamp = self.projector.accept(
                        &local.observation.instance,
                        &local.observation.mission,
                        &validity,
                    )?;
                    output["observation"] =
                        json!({"context_scope_id":stamp["context_scope_id"],"dependencies":deps});
                    // Only independent refresh frames advance validity_last. Rio may
                    // expire this call before the result reaches its pending queue.
                    reply
                        .as_object_mut()
                        .unwrap()
                        .extend(stamp.as_object().unwrap().clone());
                }
            }
            reply["output"] = output;
        }
        Ok(reply)
    }
}

impl Drop for VerifiedCoreRelay {
    fn drop(&mut self) {
        self.gate.detach();
    }
}

// Opt in explicitly. Publication and binding checks still apply on every attempt.
const RETRYABLE_READ_IDS: &[&str] = &[
    "query_mission_time",
    "query_flight_state",
    "query_f14_display_status",
    "query_f14_stores",
    "list_f14_navigation_points",
    "query_checklist_status",
    "query_f14_navigation_status",
    "query_mission",
    "query_cockpit",
    "query_navigation",
    "query_radio_history",
];

fn retryable_read(message: &Value) -> bool {
    message["read_only"] == true
        && message["arguments"].is_object()
        && message["capability_id"]
            .as_str()
            .is_some_and(|id| RETRYABLE_READ_IDS.contains(&id))
}

// Allows for observed Windows scheduling delays while bounding event-loop latency.
const READ_RETRY_WINDOW: Duration = Duration::from_millis(250);

/// Retry only the local read contention signalled before a call is consumed.
/// Each attempt repeats attachment admission and the relay's binding checks.
pub(crate) async fn retry_relay_read<T>(
    mut attempt: impl FnMut(bool) -> io::Result<T>,
) -> io::Result<T> {
    let expires = tokio::time::Instant::now() + READ_RETRY_WINDOW;
    let mut first = true;
    loop {
        if !first && tokio::time::Instant::now() >= expires {
            return attempt(true);
        }
        first = false;
        match attempt(false) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                tokio::time::sleep_until(
                    (tokio::time::Instant::now() + Duration::from_millis(2)).min(expires),
                )
                .await;
            }
            result => return result,
        }
    }
}

fn allows_invocation(local: &VerifiedLocalCore, message: &Value) -> bool {
    local.capabilities.as_array().is_some_and(|capabilities| {
        capabilities.iter().any(|definition| {
            definition["id"] == message["capability_id"]
                && message["read_only"] == definition["readOnly"]
        })
    })
}

fn reference(message: &Value) -> io::Result<PublicationRef> {
    Ok(PublicationRef {
        provider: message["provider_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?
            .to_owned(),
        publication: message["publication_id"]
            .as_str()
            .ok_or(io::ErrorKind::InvalidData)?
            .to_owned(),
    })
}

fn unavailable() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotConnected,
        "verified Core relay unavailable",
    )
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(2)
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) fn full_observation_reads() -> u64 {
    local_core_observation::FULL_READS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(crate) fn relay_fixture(
    instance: &'static str,
    writes: Arc<std::sync::atomic::AtomicUsize>,
) -> VerifiedCoreRelay {
    let local = fixture_runtime(instance, writes);
    VerifiedCoreRelay::from_source(move || Some(local.clone()))
}

#[cfg(all(test, any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) fn input_relay_fixture(
    samples: Arc<parking_lot::Mutex<kiki_api::world_model::DcsSamples>>,
    large: bool,
    world: &Arc<tokio::sync::RwLock<kiki_api::world_model::WorldModel>>,
    runtime: &Arc<tokio::sync::RwLock<crate::runtime::CoreRuntime>>,
) -> VerifiedCoreRelay {
    let model = world.try_read().unwrap();
    let instance = model.context.lifecycle.core_instance_id.clone();
    let fence = model.context.dispatch_fence.clone();
    let observed = world.clone();
    let relay = VerifiedCoreRelay::from_local_runtime(instance, world, runtime);
    VerifiedCoreRelay::from_observer(move |frozen| {
        // Fail immediately instead of hanging in mission_ref on a recursive lock.
        assert!(
            observed.try_read().is_err() || fence.try_lock().is_ok(),
            "observer under radio dispatch fence"
        );
        let before = full_observation_reads();
        let mut next = (relay.local)(frozen)?;
        if frozen == Some(&next.observation.mission) {
            assert_eq!(before, full_observation_reads());
            assert!(!next.observation.freshly_verified);
        }
        if next.observation.freshly_verified {
            next.observation.dcs = samples.lock().clone();
            if large {
                let changed = next.observation.dcs.power.value == Some(true);
                next.observation.conditions =
                    world_model::large_replacement(if changed { 2 } else { 1 });
                next.observation.validity["bios"] = json!(if changed { "new" } else { "old" });
            }
        }
        Some(next)
    })
}

#[cfg(test)]
fn fixture_runtime(
    instance: &'static str,
    writes: Arc<std::sync::atomic::AtomicUsize>,
) -> VerifiedLocalCore {
    VerifiedLocalCore {
        observation: Observation {
            query_clock: None,
            lua: None,
            dcs: Default::default(),
            conditions: Default::default(),
            timer_completions: Vec::new(),
            record_sample: Value::Null,
            player_available: true,
            freshly_verified: true,
            validity: json!({}),
            instance: instance.into(),
            mission: MissionObservation::Current(MissionRef {
                mission: "fixture-mission".into(),
                generation: 1,
                player_revision: 0,
                catalog_revision: 0,
                aircraft: None,
            }),
        },
        capabilities: json!([{"id":"flight_state","readOnly":true,"tool":{"type":"function","name":"query_flight_state",
            "description":"Fixture state","parameters":{"type":"object","properties":{},"required":[],"additionalProperties":false}}}]),
        writer: Arc::new(PinnedWriter(Box::new(move |expected, _, request| {
            assert_eq!(expected, instance);
            assert!(!request.is_empty());
            writes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(json!({"fixture":instance}))
        }))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };

    #[test]
    fn retryable_reads_match_core_publication_profiles() {
        assert_eq!(relay_capabilities(None), json!([]));
        let mut published_reads = std::collections::BTreeSet::new();
        let mut mission = MissionRef {
            mission: "mission".into(),
            generation: 1,
            player_revision: 1,
            catalog_revision: 1,
            aircraft: None,
        };
        for aircraft in [None, Some("Trainer"), Some("F-14B"), Some("F-14A-135-GR")] {
            mission.aircraft = aircraft.map(str::to_owned);
            let tools = relay_capabilities(Some(&mission));
            for tool in tools.as_array().unwrap() {
                let id = tool["id"].as_str().unwrap();
                let read = tool["readOnly"].as_bool().unwrap();
                if read {
                    published_reads.insert(id.to_owned());
                }
                // Try both flags even for mutations claiming to be reads.
                for flag in [false, true] {
                    let request = json!({"capability_id":id,"read_only":flag,"arguments":{}});
                    assert_eq!(
                        retryable_read(&request),
                        read && flag,
                        "{aircraft:?}: {request}"
                    );
                }
            }
            let tool = tools
                .as_array()
                .unwrap()
                .iter()
                .find(|tool| tool["id"] == "query_f14_display_status");
            if aircraft.is_some_and(|aircraft| aircraft.starts_with("F-14")) {
                let tool = tool.expect("F-14 display tool");
                assert_eq!(tool["readOnly"], true);
                assert_eq!(tool["tool"]["parameters"]["additionalProperties"], false);
            } else {
                assert!(tool.is_none());
            }
        }
        for id in RETRYABLE_READ_IDS {
            assert!(published_reads.contains(*id), "unpublished retry ID: {id}");
        }
    }

    #[test]
    fn retryable_reads_require_a_known_id_and_object_arguments() {
        assert!(!retryable_read(&json!({"read_only":true,"arguments":{}})));
        assert!(!retryable_read(&json!({
            "capability_id":"query_unknown","read_only":true,"arguments":{}
        })));
        for arguments in [Value::Null, json!([]), json!("{}"), json!(1), json!(true)] {
            assert!(!retryable_read(&json!({
                "capability_id":"query_mission_time","read_only":true,"arguments":arguments
            })));
        }
    }

    #[test]
    fn active_mission_requires_player_epoch_for_condition_scope() {
        use tokio::sync::{broadcast, mpsc, RwLock};

        let (commands, _command_rx) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut model = kiki_api::world_model::WorldModel::default();
        model.context.active("mission", None);
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(model.context.dispatch_fence.clone());
        let instance = model.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(model));
        let runtime = Arc::new(RwLock::new(core));
        let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
        relay.publish_activity_definition = true;
        relay.world_enabled = true;
        let first = relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        assert_eq!(first["world_model"]["player"], "unavailable");
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply",
            "request_id":1,"result":"ok","provider_id":"local","publication_id":"p1"}),
            )
            .unwrap();
        world
            .try_write()
            .unwrap()
            .context
            .player_changed(Some("seat"));
        let next = relay.refresh("conversation", || Some(2)).unwrap().unwrap();
        assert_ne!(next["context_scope_id"], first["context_scope_id"]);
        assert_eq!(
            next["world_model"]["player"],
            world
                .try_read()
                .unwrap()
                .context
                .lifecycle
                .player_revision
                .to_string()
        );
    }

    #[test]
    fn f14_display_query_is_read_only_and_bound_to_current_player() {
        use tokio::sync::{broadcast, mpsc, RwLock};

        let (commands, _command_rx) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut model = kiki_api::world_model::WorldModel::default();
        model.context.active("mission-source", Some("player-one"));
        model.producer_context_enabled = true;
        model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        let mut runtime =
            crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        runtime.context_fence = Some(model.context.dispatch_fence.clone());
        let instance = model.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(model));
        let runtime = Arc::new(RwLock::new(runtime));
        let relay = VerifiedCoreRelay::from_local_runtime(instance.clone(), &world, &runtime);
        let local = (relay.local)(None).unwrap();
        {
            let _busy = world.try_write().unwrap();
            let cached = (relay.local)(None).unwrap();
            assert!(local.observation.validity["checklist"].is_string());
            assert_eq!(cached.observation.validity, local.observation.validity);
        }
        let mission = local.observation.mission.binding().unwrap();
        let request = |capability, read_only, arguments| {
            json!({
                "capability_id":capability,
                "read_only":read_only,
                "arguments":arguments
            })
        };
        let submit = |value: Value| {
            local
                .writer
                .try_submit(&instance, mission, &serde_json::to_vec(&value).unwrap())
                .unwrap()
        };

        let capabilities = [
            "query_checklist_status",
            "query_f14_display_status",
            "list_f14_navigation_points",
            "query_f14_navigation_status",
        ];
        for capability in capabilities {
            assert!(submit(request(capability, true, json!({}))).is_object());
            assert!(submit(request(capability, false, json!({}))).is_null());
            assert!(submit(request(capability, true, json!({"unexpected":true}))).is_null());
        }
        world
            .try_write()
            .unwrap()
            .context
            .player_changed(Some("player-two"));
        for capability in capabilities {
            assert!(submit(request(capability, true, json!({}))).is_null());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn waiting_reads_revalidate_mission_and_player() {
        use std::task::Poll;
        use tokio::sync::{broadcast, mpsc, RwLock};

        for scenario in ["world", "runtime", "player", "mission"] {
            let (commands, _) = mpsc::channel(4);
            let (overlay, _) = broadcast::channel(4);
            let mut model = kiki_api::world_model::WorldModel::default();
            model.context.active("mission-one", Some("player-one"));
            model.producer_context_enabled = true;
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                ..Default::default()
            });
            let mut core =
                crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
            core.context_fence = Some(model.context.dispatch_fence.clone());
            let instance = model.context.lifecycle.core_instance_id.clone();
            let world = Arc::new(RwLock::new(model));
            let runtime = Arc::new(RwLock::new(core));
            let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
            relay.refresh("conversation", || Some(1)).unwrap().unwrap();
            relay
                .receive(
                    "conversation",
                    &json!({"type":"core_relay_publish_reply",
                "request_id":1,"result":"ok","provider_id":"local","publication_id":"p1"}),
                )
                .unwrap();
            let message = json!({"type":"core_relay_invoke","conversation_id":"conversation",
                "provider_id":"local","publication_id":"p1","call_id":"1",
                "capability_id":"query_f14_display_status","read_only":true,"arguments":{}});
            let mut world_guard = if scenario != "runtime" {
                Some(world.write().await)
            } else {
                None
            };
            let runtime_guard = if scenario == "runtime" {
                Some(runtime.write().await)
            } else {
                None
            };
            let result = {
                let retry = retry_relay_read(|expired| {
                    if expired {
                        relay.reject_expired_read("conversation", &message)
                    } else {
                        relay.receive("conversation", &message)
                    }
                });
                tokio::pin!(retry);
                assert!(
                    matches!(futures_util::poll!(retry.as_mut()), Poll::Pending),
                    "{scenario}"
                );
                if scenario == "player" {
                    world_guard
                        .as_mut()
                        .unwrap()
                        .context
                        .player_changed(Some("player-two"));
                } else if scenario == "mission" {
                    world_guard
                        .as_mut()
                        .unwrap()
                        .context
                        .active("mission-two", Some("player-one"));
                }
                drop(world_guard);
                drop(runtime_guard);
                retry.await.unwrap().unwrap()
            };
            let expected = if scenario == "player" || scenario == "mission" {
                "rejected"
            } else {
                "executed"
            };
            assert_eq!(result["result"], expected, "{scenario}");
            assert_eq!(
                relay.receive("conversation", &message).unwrap().unwrap()["result"],
                "rejected",
                "{scenario} replay"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn expired_busy_read_is_rejected_and_consumes_call_id() {
        use tokio::sync::{broadcast, mpsc, RwLock};
        let (commands, _) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut model = kiki_api::world_model::WorldModel::default();
        model.context.active("mission-one", Some("player-one"));
        model.producer_context_enabled = true;
        model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            ..Default::default()
        });
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(model.context.dispatch_fence.clone());
        let instance = model.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(model));
        let runtime = Arc::new(RwLock::new(core));
        let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
        relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply",
            "request_id":1,"result":"ok","provider_id":"local","publication_id":"p1"}),
            )
            .unwrap();
        let message = json!({"type":"core_relay_invoke","conversation_id":"conversation",
            "provider_id":"local","publication_id":"p1","call_id":"1",
            "capability_id":"query_f14_display_status","read_only":true,"arguments":{}});
        let guard = world.write().await;
        let started = tokio::time::Instant::now();
        let result = retry_relay_read(|expired| {
            if expired {
                relay.reject_expired_read("conversation", &message)
            } else {
                relay.receive("conversation", &message)
            }
        })
        .await
        .unwrap()
        .unwrap();
        assert_eq!(started.elapsed(), Duration::from_millis(250));
        assert_eq!(result["result"], "rejected");
        drop(guard);
        assert_eq!(
            relay.receive("conversation", &message).unwrap().unwrap()["result"],
            "rejected"
        );
        let mut next = message;
        next["call_id"] = json!("2");
        assert_eq!(
            relay.receive("conversation", &next).unwrap().unwrap()["result"],
            "executed"
        );
    }

    #[test]
    fn flight_status_reports_current_readings_without_inventing_missing_values() {
        let mut world = kiki_api::world_model::WorldModel::default();
        assert_eq!(flight_status(&world)["status"], "unavailable");
        world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
            altitude_ft: Some(12_000.0),
            ias_kts: Some(240.0),
            ..Default::default()
        });
        let result = flight_status(&world);
        assert_eq!(result["status"], "partial");
        assert_eq!(
            result["data"]["readings"],
            json!({"altitude_ft":12000.0,"ias_kts":240.0})
        );
        assert_eq!(
            result["data"]["summary"]["power_state"],
            serde_json::Value::Null
        );
        assert_eq!(
            result["data"]["summary"]["airborne"],
            serde_json::Value::Null
        );
        assert_eq!(result["data"]["summary"]["phase"], "Enroute");
        assert!(
            result["data"]["summary"]["phase_confidence"]
                .as_f64()
                .unwrap()
                > 0.0
        );
    }

    #[test]
    fn partial_sample_replaces_readings_without_changing_catalog() {
        use kiki_core::context_v2::LuaSnapshot;
        let mut world = kiki_api::world_model::WorldModel::default();
        world.context.active("mission", Some("seat"));
        world.producer_context_enabled = true;
        let mut sample = LuaSnapshot {
            aircraft_type: Some("F-14B".into()),
            fuel_internal_kg: Some(42.0),
            ..Default::default()
        };
        world.update_from_associated_lua(&sample);
        let generation = world.relay_aircraft_scope().0;
        sample.fuel_internal_kg = None;
        sample.ias_kts = Some(240.0);
        world.update_from_associated_lua(&sample);
        assert_eq!(
            flight_status(&world)["data"]["readings"],
            json!({"ias_kts":240.0})
        );
        sample.fuel_internal_kg = Some(0.0);
        world.update_from_associated_lua(&sample);
        assert_eq!(
            flight_status(&world)["data"]["readings"]["fuel_internal_kg"],
            0.0
        );
        assert_eq!(world.relay_aircraft_scope().0, generation);
    }

    #[test]
    fn core_relay_uses_the_owned_runtime_and_fences_a_changed_player() {
        use tokio::sync::{broadcast, mpsc, RwLock};
        let (commands, _command_rx) = mpsc::channel(4);
        let (overlay, mut feedback) = broadcast::channel(16);
        let world = kiki_api::world_model::WorldModel::default();
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(world.context.dispatch_fence.clone());
        let instance = world.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(world));
        let core = Arc::new(RwLock::new(core));
        let mut relay = VerifiedCoreRelay::from_local_runtime(instance.clone(), &world, &core);
        let conversation = "conversation";
        let initial = relay.refresh(conversation, || Some(99)).unwrap().unwrap();
        assert_eq!(initial["availability"], "unavailable");
        assert_eq!(initial["capabilities"], json!([]));
        relay.receive(conversation,&json!({"type":"core_relay_publish_reply","request_id":99,"result":"ok","provider_id":"provider","publication_id":"initial"})).unwrap();
        world
            .try_write()
            .unwrap()
            .context
            .active("mission-source", Some("player-one"));
        {
            let mut model = world.try_write().unwrap();
            model.producer_context_enabled = true;
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                ..Default::default()
            });
        }
        let published = relay.refresh(conversation, || Some(1)).unwrap().unwrap();
        assert_eq!(published["source_instance_id"], instance);
        assert_eq!(published["previous_publication_id"], "initial");
        assert_ne!(published["context_scope_id"], initial["context_scope_id"]);
        assert_eq!(published["availability"], "available");
        relay
            .receive(
                conversation,
                &json!({"type":"core_relay_publish_reply","request_id":1,"result":"ok",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        let request = |call, action| {
            json!({"type":"core_relay_invoke","conversation_id":conversation,
            "provider_id":"provider","publication_id":"p1","call_id":call,"capability_id":"execute_checklist",
            "arguments":{"intent":"CHK.LANDING","action":action},"read_only":false})
        };
        let got = relay
            .receive(conversation, &request("1", "start"))
            .unwrap()
            .unwrap();
        assert_eq!(got["result"], "executed", "{got}");
        assert_eq!(got["output"]["executed"], true);
        assert!(feedback.try_recv().is_ok());
        assert_eq!(
            relay
                .receive(conversation, &request("1", "start"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );

        // Split admission from actual local submission. A -> B -> A between
        // these steps keeps the wire mission binding and identical final tools.
        let Phase::Active {
            local: admitted, ..
        } = &relay.phase
        else {
            panic!("missing publication")
        };
        for aircraft in ["Trainer", "F-14B"] {
            world.try_write().unwrap().update_from_associated_lua(
                &kiki_core::context_v2::LuaSnapshot {
                    aircraft_type: Some(aircraft.into()),
                    ..Default::default()
                },
            );
        }
        let prior = admitted.observation.mission.binding().unwrap();
        let result = admitted
            .writer
            .try_submit(
                &instance,
                prior,
                &serde_json::to_vec(&request("2", "advance")).unwrap(),
            )
            .unwrap();
        assert!(result.is_null());
        assert!(feedback.try_recv().is_err());
        world
            .try_write()
            .unwrap()
            .context
            .unknown(kiki_core::mission_context::LifecycleReason::SourceLost);
        assert_eq!(
            relay
                .receive(conversation, &request("2", "abort"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let outage = relay.refresh(conversation, || Some(2)).unwrap().unwrap();
        assert_eq!(outage["type"], "core_relay_publish_v2");
        assert_eq!(outage["source_instance_id"], instance);
        assert_eq!(outage["availability"], "unavailable");
        assert_eq!(outage["capabilities"], json!([]));
        assert_eq!(outage["previous_publication_id"], "p1");
        relay
            .receive(
                conversation,
                &json!({"type":"core_relay_publish_reply","request_id":2,"result":"ok",
            "provider_id":"provider","publication_id":"p2"}),
            )
            .unwrap();
        assert!(relay.refresh(conversation, || Some(3)).unwrap().is_none());

        world
            .try_write()
            .unwrap()
            .context
            .active("mission-source", Some("player-two"));
        assert_eq!(
            relay
                .receive(conversation, &request("2", "abort"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        {
            let mut model = world.try_write().unwrap();
            model.producer_context_enabled = true;
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                ..Default::default()
            });
        }
        let republish = relay.refresh(conversation, || Some(3)).unwrap().unwrap();
        assert_eq!(republish["previous_publication_id"], "p2");
        assert_eq!(republish["source_instance_id"], instance);
        assert_eq!(republish["availability"], "available");
        assert_eq!(republish["capabilities"], published["capabilities"]);
        relay
            .receive(
                conversation,
                &json!({"type":"core_relay_publish_reply","request_id":3,"result":"ok",
            "provider_id":"provider","publication_id":"p3"}),
            )
            .unwrap();
        assert_eq!(
            relay
                .receive(conversation, &request("2", "abort"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let mut fresh = request("3", "advance");
        fresh["publication_id"] = json!("p3");
        assert_eq!(
            relay.receive(conversation, &fresh).unwrap().unwrap()["result"],
            "executed"
        );
        if let Some(frame) = relay.refresh(conversation, || Some(4)).unwrap() {
            assert_eq!(frame["type"], "core_relay_observation_validity");
            assert_eq!(frame["publication_id"], "p3");
        }
        assert!(relay.refresh(conversation, || Some(4)).unwrap().is_none());

        let (other_commands, _other_rx) = mpsc::channel(4);
        let (other_overlay, _other_feedback) = broadcast::channel(4);
        let other_world = kiki_api::world_model::WorldModel::default();
        let mut other_core = crate::runtime::CoreRuntime::new(
            other_commands,
            false,
            other_overlay,
            None,
            None,
            None,
        );
        other_core.context_fence = Some(other_world.context.dispatch_fence.clone());
        let other_core = Arc::new(RwLock::new(other_core));
        let mut wrong = VerifiedCoreRelay::from_local_runtime(instance, &world, &other_core);
        assert!(wrong.refresh(conversation, || Some(1)).unwrap().is_none());
    }

    #[test]
    fn controlled_observations_preserve_scope_and_frame_order_after_contention() {
        let mut local = fixture_runtime("core", Arc::new(AtomicUsize::new(0)));
        local.observation.freshly_verified = false;
        let source = Arc::new(Mutex::new(local));
        let observed = source.clone();
        let mut relay =
            VerifiedCoreRelay::from_source(move || Some(observed.lock().unwrap().clone()));
        assert!(relay
            .refresh("conversation", || panic!("stale publication"))
            .unwrap()
            .is_none());
        source.lock().unwrap().observation.freshly_verified = true;
        let publish = relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        relay
            .receive(
                "conversation",
                &json!({
                    "type":"core_relay_publish_reply", "request_id":1, "result":"ok",
                    "provider_id":"provider", "publication_id":"p1"
                }),
            )
            .unwrap();

        {
            let mut local = source.lock().unwrap();
            local.observation.freshly_verified = false;
            local.observation.validity = json!({"bios":"next"});
        }
        assert!(relay.refresh("conversation", || None).unwrap().is_none());
        {
            let mut local = source.lock().unwrap();
            local.observation.freshly_verified = true;
            local
                .observation
                .timer_completions
                .push((1, "timer".into()));
        }
        let validity = relay.refresh("conversation", || None).unwrap().unwrap();
        assert_eq!(validity["type"], "core_relay_observation_validity");
        assert_eq!(validity["context_scope_id"], publish["context_scope_id"]);
        assert_eq!(validity["observation_revision"], "2");
        assert_eq!(
            relay.refresh("conversation", || None).unwrap().unwrap()["timer_id"],
            "timer"
        );
        assert!(relay.refresh("conversation", || None).unwrap().is_none());
    }
    #[test]
    fn world_model_direct_timer_resumes_once_after_final_batch() {
        use tokio::sync::{broadcast, mpsc, RwLock};

        let (commands, _command_rx) = mpsc::channel(4);
        let (overlay, _) = broadcast::channel(4);
        let mut model = kiki_api::world_model::WorldModel::default();
        model.context.active("mission", Some("player"));
        let mut core = crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
        core.context_fence = Some(model.context.dispatch_fence.clone());
        let instance = model.context.lifecycle.core_instance_id.clone();
        let world = Arc::new(RwLock::new(model));
        let runtime = Arc::new(RwLock::new(core));
        let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
        relay.publish_activity_definition = true;
        relay.world_enabled = true;
        relay.refresh("conversation", || Some(1)).unwrap().unwrap();

        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply",
            "request_id":1,"result":"ok","provider_id":"local","publication_id":"p1"}),
            )
            .unwrap();
        let snapshot = relay.refresh("conversation", || None).unwrap().unwrap();
        relay.world_submitted(&snapshot);
        relay.world.as_mut().unwrap().completion_refresh = world_model::CompletionRefresh::Draining;
        let timer = {
            let mut model = world.try_write().unwrap();
            model.observe_mission_clock(Some(0.0), Some(100.0));
            let timer = model.start_mission_timer(1).unwrap();
            model.observe_mission_clock(Some(0.0), Some(101.0));
            timer
        };
        let before = local_core_observation::FULL_READS.with(std::cell::Cell::get);
        assert!(relay
            .refresh_with_observation_capacity("conversation", false, || None)
            .unwrap()
            .is_none());
        assert_eq!(
            before,
            local_core_observation::FULL_READS.with(std::cell::Cell::get)
        );
        let mut delivered = Vec::new();
        for _ in 0..4 {
            if let Some(frame) = relay.refresh("conversation", || None).unwrap() {
                relay.world_submitted(&frame);
                if frame["type"] == "core_relay_timer_elapsed" {
                    delivered.push(frame["timer_id"].clone());
                }
            }
        }
        assert_eq!(delivered, [json!(timer)]);
    }

    #[test]
    fn timer_completion_follows_the_current_publication_once() {
        let mut local = fixture_runtime("core", Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        local
            .observation
            .timer_completions
            .push((1, "mission-timer-1".into()));
        let source = Arc::new(std::sync::Mutex::new(local));
        let observed = source.clone();
        let mut relay =
            VerifiedCoreRelay::from_source(move || Some(observed.lock().unwrap().clone()));
        relay.refresh("conversation", || Some(1)).unwrap();
        relay
            .receive(
                "conversation",
                &json!({
                    "type": "core_relay_publish_reply", "request_id": 1, "result": "ok",
                    "provider_id": "provider", "publication_id": "p1"
                }),
            )
            .unwrap();
        assert_eq!(
            relay.refresh("conversation", || Some(2)).unwrap().unwrap()["timer_id"],
            "mission-timer-1"
        );
        assert!(relay.refresh("conversation", || Some(2)).unwrap().is_none());
        source
            .lock()
            .unwrap()
            .observation
            .timer_completions
            .push((2, "mission-timer-2".into()));
        assert_eq!(
            relay.refresh("conversation", || Some(2)).unwrap(),
            Some(json!({
                "type": "core_relay_timer_elapsed", "provider_id": "provider",
                "publication_id": "p1", "timer_id": "mission-timer-2"
            }))
        );
        assert!(relay.refresh("conversation", || Some(2)).unwrap().is_none());
    }

    #[test]
    fn timer_gate_never_starts_or_cancels_a_direct_core_timer() {
        use tokio::sync::{broadcast, mpsc, RwLock};

        for supported in [false, true] {
            let (commands, _rx) = mpsc::channel(4);
            let (overlay, mut cards) = broadcast::channel(4);
            let mut world = kiki_api::world_model::WorldModel::default();
            let mut runtime =
                crate::runtime::CoreRuntime::new(commands, false, overlay, None, None, None);
            let plays = crate::live_feedback::record(&mut runtime, true);
            runtime.context_fence = Some(world.context.dispatch_fence.clone());
            let instance = world.context.lifecycle.core_instance_id.clone();
            world.context.active("mission", Some("player"));
            world.producer_context_enabled = true;
            world.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                aircraft_type: Some("F-14B".into()),
                ..Default::default()
            });
            world.observe_mission_clock(Some(0.), Some(1200.));
            let direct = world.start_mission_timer(5).unwrap();
            let world = Arc::new(RwLock::new(world));
            let runtime = Arc::new(RwLock::new(runtime));
            let mut relay = VerifiedCoreRelay::from_local_runtime(instance, &world, &runtime);
            let mut features = vec![
                FEATURE,
                ACTIVITY_FEATURE,
                NOTICE_FEATURE,
                RECORDS_FEATURE,
                WORLD_FEATURE,
                kiki_desktop_contracts::activity::MODULE_FEATURE,
            ];
            if supported {
                features.push(TIMER_FEATURE);
            }
            relay.negotiate_with_store(&json!({"optional_features":features}), || None);
            let frame = relay.refresh("conversation", || Some(1)).unwrap().unwrap();
            if supported {
                // Rio checks these same wire descriptors with its production policy.
                let tools: Value = serde_json::from_str(include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/../../test-data/core-relay-tools.json"
                )))
                .unwrap();
                for key in ["capabilities", "module_capabilities"] {
                    assert_eq!(frame[key], tools[key], "Integration {key} changed");
                }
            }
            for id in [records::START_TIMER, records::CANCEL_TIMER] {
                assert!(!frame["capabilities"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|d| d["id"] == id));
                assert_eq!(
                    frame["module_capabilities"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .any(|d| d["capability"]["id"] == id),
                    supported
                );
            }
            relay.receive("conversation",&json!({"type":"core_relay_publish_reply","request_id":1,"result":"ok","provider_id":"provider","publication_id":"p1"})).unwrap();
            relay.receive("conversation",&json!({"type":"core_relay_notice_scope","conversation_id":"conversation","provider_id":"provider","publication_id":"p1","scope_id":"scope","operation_id":"op","activity_revision":"1"})).unwrap();
            for (call, id, args) in [
                ("1", records::START_TIMER, json!({"duration_seconds":5})),
                ("2", records::CANCEL_TIMER, json!({"timer_id":direct})),
            ] {
                let request = json!({"type":"core_relay_invoke","conversation_id":"conversation","provider_id":"provider","publication_id":"p1","scope_id":"scope","call_id":call,"capability_id":id,"arguments":args,"read_only":false});
                let reply = relay.receive("conversation", &request).unwrap().unwrap();
                if supported {
                    assert_eq!(reply["output"], json!({"timer_authorized":true}));
                } else {
                    assert_eq!(reply["result"], "rejected");
                }
            }
            assert!(matches!(
                cards.try_recv(),
                Err(broadcast::error::TryRecvError::Empty)
            ));
            assert!(plays.lock().is_empty());
            let mut model = world.try_write().unwrap();
            model.observe_mission_clock(Some(0.), Some(1205.));
            assert_eq!(model.pending_mission_timer_events, vec![direct]);
        }
    }

    #[test]
    fn only_negotiated_scoped_timer_permits_can_reach_the_writer() {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut local = fixture_runtime("core", calls.clone());
        local.capabilities = relay_capabilities(local.observation.mission.binding());
        local.writer = Arc::new(PinnedWriter(Box::new({
            let calls = calls.clone();
            move |_, _, raw| {
                let request: Value = serde_json::from_slice(raw)?;
                calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                assert!(matches!(
                    request["capability_id"].as_str(),
                    Some(records::START_TIMER | records::CANCEL_TIMER)
                ));
                Ok(json!({"timer_authorized":true}))
            }
        })));
        let source = Arc::new(std::sync::Mutex::new(local));
        let observed = source.clone();
        let mut relay =
            VerifiedCoreRelay::from_source(move || Some(observed.lock().unwrap().clone()));
        relay.publish_activity_definition = true;
        relay.record_delivery = Some(RecordDelivery::default());
        relay
            .record_delivery
            .as_mut()
            .unwrap()
            .enable_records(records::Records::new(None));
        relay.rio_timers = true;
        let publication = relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        assert!(publication["module_capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| { tool["capability"]["id"] == "save_flight_note" }));
        relay
            .receive(
                "conversation",
                &json!({
                    "type":"core_relay_publish_reply","request_id":1,"result":"ok",
                    "provider_id":"provider","publication_id":"p1",
                }),
            )
            .unwrap();
        let scope = |id: &str| {
            json!({
                "type":"core_relay_notice_scope","conversation_id":"conversation",
                "provider_id":"provider","publication_id":"p1","scope_id":id,
                "operation_id":"op","activity_revision":"1",
            })
        };
        relay.receive("conversation", &scope("scope1")).unwrap();
        let invoke = |call: &str, scope: &str, name: &str, arguments: Value| {
            json!({
                "type":"core_relay_invoke","conversation_id":"conversation","provider_id":"provider",
                "publication_id":"p1","scope_id":scope,"call_id":call,
                "capability_id":name,"arguments":arguments,"read_only":false,
            })
        };
        let start = |call, scope| {
            invoke(
                call,
                scope,
                records::START_TIMER,
                json!({"duration_seconds":5,"reminder":" Synthetic reminder "}),
            )
        };
        assert_eq!(
            relay
                .receive("conversation", &start("1", "wrong"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        assert_eq!(
            relay
                .receive("conversation", &start("2", "scope1"))
                .unwrap()
                .unwrap()["result"],
            "executed"
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);

        let retire = |id: &str| {
            json!({
                "type":"core_relay_notice_scope","conversation_id":"conversation",
                "provider_id":"provider","publication_id":"p1","retired_scope_id":id,
            })
        };
        relay.receive("conversation", &retire("scope1")).unwrap();
        source
            .lock()
            .unwrap()
            .observation
            .timer_completions
            .extend([
                (1, "unowned-timer".into()),
                (2, "fixture-timer".into()),
                (3, "fixture-timer".into()),
            ]);
        assert!(relay.refresh("conversation", || Some(2)).unwrap().is_none());
        relay.receive("conversation", &scope("scope2")).unwrap();
        assert!(relay.refresh("conversation", || Some(2)).unwrap().is_none());
        let cancelled = relay
            .receive(
                "conversation",
                &invoke(
                    "3",
                    "scope2",
                    records::CANCEL_TIMER,
                    json!({"timer_id":"fixture-timer"}),
                ),
            )
            .unwrap()
            .unwrap();
        assert_eq!(cancelled["output"]["timer_authorized"], true);
        assert!(cancelled.get("notice_discard_id").is_none());
        relay.rio_timers = false;
        assert_eq!(
            relay
                .receive("conversation", &start("4", "scope2"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        relay.rio_timers = true;
        relay.receive("conversation", &retire("scope2")).unwrap();
        let mut replacement = scope("scope3");
        replacement["operation_id"] = json!("new-op");
        relay.receive("conversation", &replacement).unwrap();
        assert_eq!(
            relay
                .receive("conversation", &start("4", "scope1"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        assert!(relay.refresh("conversation", || Some(2)).unwrap().is_none());
        assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    #[test]
    fn read_response_carries_newer_snapshot_before_periodic_update() {
        let mut local = fixture_runtime("core", Arc::new(AtomicUsize::new(0)));
        local.observation.validity = json!({"bios":"old"});
        local.capabilities[0]["id"] = json!("query_flight_state");
        local.writer = Arc::new(PinnedWriter(Box::new(|_, _, _| {
            Ok(json!({
                "data":{"status":"current"},
                "observation":{"binding":{"core_instance_id":"core","mission_id":"fixture-mission",
                    "generation":1,"player_revision":0},"scopes":{"bios":"new"}},
                "observation_validity":{"bios":"new"}
            }))
        })));
        let mut relay = VerifiedCoreRelay::from_source(move || Some(local.clone()));
        assert_eq!(
            relay.refresh("conversation", || Some(1)).unwrap().unwrap()["observation_validity"]
                ["bios"],
            "old"
        );
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply","request_id":1,
            "result":"ok","provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        let result = relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_invoke",
            "provider_id":"provider","publication_id":"p1","conversation_id":"conversation",
            "call_id":"1","capability_id":"query_flight_state","read_only":true,"arguments":{}}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(result["result"], "executed");
        assert_eq!(result["observation_validity"]["bios"], "new");
        assert_eq!(
            result["output"]["observation"]["dependencies"]["bios"],
            "new"
        );
        assert!(result["output"].get("observation_validity").is_none());
    }

    #[test]
    fn validity_change_is_published_without_replacing_catalog() {
        let mut initial = fixture_runtime("core", Arc::new(AtomicUsize::new(0)));
        initial.observation.validity = json!({"bios":"v1"});
        initial.capabilities = relay_capabilities(initial.observation.mission.binding());
        initial.writer = Arc::new(PinnedWriter(Box::new(|_, _, _| {
            Ok(json!({
                "observation_validity":{"bios":"v2"},
                "observation":{"binding":{"core_instance_id":"core","mission_id":"fixture-mission","generation":1,"player_revision":0},"scopes":{"bios":"v2"}}
            }))
        })));
        let source = Arc::new(Mutex::new(initial));
        let observed = source.clone();
        let mut relay =
            VerifiedCoreRelay::from_source(move || Some(observed.lock().unwrap().clone()));
        let publish = relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        assert_eq!(publish["observation_validity"], json!({"bios":"v1"}));
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply","request_id":1,
            "result":"ok","provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        assert!(relay.refresh("conversation", || Some(2)).unwrap().is_none());
        source.lock().unwrap().observation.validity = json!({"bios":"v2"});
        // Expire the call on the receiving side: never deliver its result.
        let lost = relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_invoke",
            "provider_id":"provider","publication_id":"p1","conversation_id":"conversation",
            "call_id":"1","capability_id":"query_mission_time","read_only":true,"arguments":{}}),
            )
            .unwrap()
            .unwrap();
        assert_eq!(lost["observation_revision"], "2");
        assert_eq!(
            relay.refresh("conversation", || Some(2)).unwrap(),
            Some(json!({
                "type":"core_relay_observation_validity","provider_id":"provider",
                "publication_id":"p1","context_scope_id":publish["context_scope_id"],"observation_revision":"3","observation_validity":{"bios":"v2"}
            }))
        );
        assert!(relay.refresh("conversation", || Some(2)).unwrap().is_none());
    }

    #[test]
    fn world_model_completion_orders_validity_and_rejects_changed_bindings() {
        let source = Arc::new(Mutex::new(fixture_runtime(
            "core",
            Arc::new(AtomicUsize::new(0)),
        )));
        let reader = source.clone();
        let mut relay =
            VerifiedCoreRelay::from_source(move || Some(reader.lock().unwrap().clone()));
        let hello = json!({"optional_features":[FEATURE,ACTIVITY_FEATURE,kiki_desktop_contracts::activity::MODULE_FEATURE,WORLD_FEATURE]});
        relay.negotiate_with_store(&hello, || None);
        relay.refresh("c", || Some(1)).unwrap();
        relay
            .receive(
                "c",
                &json!({"type":"core_relay_publish_reply","request_id":1,
            "result":"ok","provider_id":"provider","publication_id":"1"}),
            )
            .unwrap();
        assert!(relay.complete_input().unwrap().is_empty());
        let snapshot = relay.refresh("c", || None).unwrap().unwrap();
        assert_eq!(snapshot["type"], "world_snapshot");
        {
            let mut local = source.lock().unwrap();
            local.observation.validity = json!({"bios":"next"});
            local.observation.dcs.power.value = Some(true);
        }
        let frames = relay.complete_input().unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0]["type"], "core_relay_observation_validity");
        assert_eq!(frames[1]["type"], "world_delta");
        relay.world_submitted(&frames[1]);
        assert!(relay.complete_input().unwrap().is_empty());
        {
            let mut local = source.lock().unwrap();
            local.observation.validity = json!({"bios":"blocked"});
            local.observation.dcs.power.value = Some(false);
        }
        assert!(relay
            .refresh_with_observation_capacity("c", false, || None)
            .unwrap()
            .is_none());
        source.lock().unwrap().observation.freshly_verified = false;
        let resumed = relay.complete_input().unwrap();
        assert_eq!(resumed.len(), 2);
        assert_eq!(resumed[0]["type"], "core_relay_observation_validity");
        assert_eq!(resumed[1]["type"], "world_delta");
        relay.world_submitted(&resumed[1]);
        assert!(relay.complete_input().unwrap().is_empty());
        {
            let mut local = source.lock().unwrap();
            local.observation.freshly_verified = true;
            local.observation.dcs.power.value = Some(true);
            let MissionObservation::Current(binding) = &mut local.observation.mission else {
                unreachable!()
            };
            binding.player_revision += 1;
        }
        assert!(relay.complete_input().unwrap().is_empty());
        assert_eq!(
            relay.refresh("c", || Some(2)).unwrap().unwrap()["type"],
            "core_relay_publish_v2"
        );
        assert!(relay.complete_input().unwrap().is_empty());
    }

    #[test]
    fn world_model_scopes_follow_publication_and_mission_identity() {
        let local = Arc::new(Mutex::new(fixture_runtime(
            "core",
            Arc::new(AtomicUsize::new(0)),
        )));
        let connect = || {
            let source = local.clone();
            VerifiedCoreRelay::from_source(move || Some(source.lock().unwrap().clone()))
        };
        let mut old = connect();
        old.negotiate_with_store(&json!({"optional_features":[FEATURE,ACTIVITY_FEATURE,kiki_desktop_contracts::activity::MODULE_FEATURE]}),||None);
        // A Rio supporting only /1 cannot select our /2 offer.
        let legacy = old.refresh("c", || Some(1)).unwrap().unwrap();
        assert_eq!(legacy["type"], "core_relay_publish_v2");
        assert!(legacy.get("world_model").is_none());
        assert!(legacy["activity_definition"].is_object());
        old.receive("c", &json!({"type":"core_relay_publish_reply","request_id":1,"result":"ok","provider_id":"provider","publication_id":"1"})).unwrap();
        assert!(old.refresh("c", || None).unwrap().is_none());
        let hello = json!({"optional_features":[FEATURE,ACTIVITY_FEATURE,kiki_desktop_contracts::activity::MODULE_FEATURE,WORLD_FEATURE]});
        let publish = |relay: &mut VerifiedCoreRelay, n: u32| {
            let frame = relay.refresh("c", || Some(n)).unwrap().unwrap();
            assert_eq!(frame["type"], "core_relay_publish_v2");
            relay.receive("c",&json!({"type":"core_relay_publish_reply","request_id":n,"result":"ok","provider_id":"provider","publication_id":n.to_string()})).unwrap();
            let snapshot = relay.refresh("c", || None).unwrap().unwrap();
            assert_eq!(snapshot["type"], "world_snapshot");
            assert_eq!(snapshot["version"], 1);
            assert_eq!(
                snapshot["definition_revision"],
                frame["activity_definition"]["definition_revision"]
            );
            assert!(relay.refresh("c", || None).unwrap().is_none());
            frame
        };
        let mut relay = connect();
        relay.negotiate_with_store(&hello, || None);
        let first = publish(&mut relay, 1);
        let change = |mission: &str, generation, player_revision| {
            let mut local = local.lock().unwrap();
            let MissionObservation::Current(binding) = &mut local.observation.mission else {
                unreachable!()
            };
            binding.mission = mission.into();
            binding.generation = generation;
            binding.player_revision = player_revision;
        };
        change("fixture-mission", 1, 1);
        let seat = publish(&mut relay, 2);
        assert_ne!(seat["context_scope_id"], first["context_scope_id"]);
        assert_eq!(
            seat["world_model"]["mission"],
            first["world_model"]["mission"]
        );
        assert_ne!(
            seat["world_model"]["player"],
            first["world_model"]["player"]
        );
        change("new-id", 2, 1);
        let next = publish(&mut relay, 3);
        assert_ne!(
            next["world_model"]["mission"],
            seat["world_model"]["mission"]
        );
        let mut reconnect = connect();
        reconnect.negotiate_with_store(&hello, || None);
        let fresh = publish(&mut reconnect, 4);
        assert_eq!(next["world_model"], fresh["world_model"]);
        assert_ne!(next["context_scope_id"], fresh["context_scope_id"]);
        local.lock().unwrap().observation.instance = "other-core".into();
        let mut restart = connect();
        restart.negotiate_with_store(&hello, || None);
        let unknown = publish(&mut restart, 5);
        assert_ne!(unknown["source_instance_id"], fresh["source_instance_id"]);
        assert_eq!(unknown["world_model"], fresh["world_model"]);
    }

    #[test]
    fn replay_integration_condition_alert() {
        use std::io::{BufRead, Write};
        use std::net::{SocketAddr, TcpStream};

        let Ok(address) = std::env::var("KIKI_TEST_REPLAY_LISTENER") else {
            return;
        };
        let address: SocketAddr = address.parse().unwrap();
        assert!(address.ip().is_loopback());
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = io::BufReader::new(stream.try_clone().unwrap());
        let mut read = || {
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };
        let mut send = |frame: Value| writeln!(stream, "{frame}").unwrap();

        let initial = read();
        let conversation = initial["conversation_id"].as_str().unwrap();
        if initial["world"] == true {
            world_model::replay(&initial, &mut send, &mut read);
            return;
        }
        let timer = initial["timer"] == true;
        let notes = initial["notes"] == true;
        let writes = Arc::new(AtomicUsize::new(0));
        let mut local = fixture_runtime("fixture-core", writes.clone());
        local.capabilities = relay_capabilities(local.observation.mission.binding());
        if timer {
            let writes = writes.clone();
            local.writer = Arc::new(PinnedWriter(Box::new(move |_, _, _| {
                writes.fetch_add(1, Ordering::Relaxed);
                Ok(json!({"timer_authorized":true}))
            })));
        }
        if timer {
            let mut samples = kiki_api::world_model::LuaSamples::default();
            samples.elapsed_s.value = Some(1200.);
            local.observation.lua = Some(samples);
        }
        let condition = !timer && !notes;
        if condition {
            local.observation.player_available = initial["missing_player"] != true;
            let inputs = &mut local.observation.conditions;
            inputs.selected = Some("route:checkpoint".into());
            inputs
                .destinations
                .push(kiki_api::world_model::DestinationSample {
                    id: "route:checkpoint".into(),
                    label: "Checkpoint".into(),
                    eta_minutes: Some(6.),
                    at_ms: 1,
                    eta_at_ms: 1,
                    generation: 1,
                    incarnation: 1,
                    eta_proof: "nav:1:1:lua:0".into(),
                });
        }
        local.observation.record_sample = json!({});
        if notes {
            local.observation.record_sample["note_observation"] = json!({
                "sortie_id":"fixture-sortie","elapsed_seconds":100.0,"altitude_ft":null,
                "fuel_lb":null,"airborne":false,"landing":null,
            });
        }
        let source = Arc::new(Mutex::new(local));
        let observed = source.clone();
        let mut relay =
            VerifiedCoreRelay::from_source(move || Some(observed.lock().unwrap().clone()));
        relay.publish_activity_definition = true;
        relay.record_delivery = Some(RecordDelivery::default());
        relay.world_enabled = condition || timer;
        relay.rio_timers = timer;
        let note_dir = tempfile::tempdir().unwrap();
        {
            relay
                .record_delivery
                .as_mut()
                .unwrap()
                .enable_records(records::Records::new(
                    notes.then(|| replay_note_store(note_dir.path())),
                ));
        }
        send(relay.refresh(conversation, || Some(2)).unwrap().unwrap());
        relay.receive(conversation, &read()).unwrap();
        let scope = read();
        relay.receive(conversation, &scope).unwrap();
        let projection = relay.refresh(conversation, || Some(3)).unwrap();
        if condition {
            let snapshot = projection.unwrap();
            assert_eq!(snapshot["type"], "world_snapshot");
            send(snapshot.clone());
            relay.world_submitted(&snapshot);
            assert_eq!(read()["step"], "cross_threshold");
            {
                let mut local = source.lock().unwrap();
                let destination = &mut local.observation.conditions.destinations[0];
                destination.eta_minutes = Some(4.);
                destination.eta_at_ms = 2;
            }
            let delta = relay.refresh(conversation, || Some(3)).unwrap().unwrap();
            assert_eq!(delta["type"], "world_delta");
            relay.world_submitted(&delta);
            send(delta);
            // A World Model flush precedes notice selection in refresh. Drain
            // through the next idle turn so a queued notice cannot escape the test.
            let mut notices = 0;
            while let Some(frame) = relay.refresh(conversation, || Some(3)).unwrap() {
                assert_eq!(frame["type"], "core_relay_notice");
                notices += 1;
            }
            send(json!({"type":"drained","condition_notices":notices}));
            assert_eq!(notices, 0);
            assert_eq!(writes.load(Ordering::Relaxed), 0);
            return;
        }
        if timer {
            let snapshot = projection.unwrap();
            relay.world_submitted(&snapshot);
            send(snapshot);
        } else {
            assert!(projection.is_none());
        }
        let invocation = read();
        let result = relay.receive(conversation, &invocation).unwrap().unwrap();
        if notes {
            assert_eq!(invocation["capability_id"], "list_flight_notes");
            let offset = result["output"]["next_offset"].clone();
            assert!(offset.is_number());
            send(result);
            let next = read();
            assert_eq!(next["arguments"]["offset"], offset);
            let second = relay.receive(conversation, &next).unwrap().unwrap();
            assert_eq!(second["output"]["result"], "ok");
            send(second);
            assert_eq!(writes.load(Ordering::Relaxed), 0);
            return;
        }
        assert_eq!(invocation["capability_id"], records::START_TIMER);
        assert_eq!(result["output"]["timer_authorized"], true);
        send(result);
        assert_eq!(read()["step"], "cross_threshold");
        {
            let mut local = source.lock().unwrap();
            let sample = &mut local.observation.lua.as_mut().unwrap().elapsed_s;
            sample.value = Some(1201.);
            sample.observed_at_ms = 1000;
            local
                .observation
                .timer_completions
                .push((1, "legacy".into()));
        }
        let delta = relay.refresh(conversation, || Some(3)).unwrap().unwrap();
        assert_eq!(delta["type"], "world_delta");
        relay.world_submitted(&delta);
        send(delta);
        assert!(relay.refresh(conversation, || Some(3)).unwrap().is_none());
        assert_eq!(writes.load(Ordering::Relaxed), 1);
        send(json!({"type":"drained","condition_notices":0}));
    }

    fn replay_note_store(dir: &std::path::Path) -> FlightNoteStore {
        use sha2::{Digest, Sha256};

        let store = FlightNoteStore::new(dir.to_path_buf());
        let id = store.provision().unwrap();
        let notes: Vec<_> = (0..21).map(|index| json!({
            "id":format!("fixture-{index:02}"),"sortie_id":"fixture-sortie","mission_id":"fixture-mission",
            "kind":"note","text":"x".repeat(1024),"mission_seconds":index,
        })).collect();
        let payload = json!({
            "source":"4a8030405060708090a0b0c0d0e0f002","target":id,"epoch":1,
            "sorties":[{"id":"fixture-sortie","notes":notes}],
        })
        .to_string();
        let file = dir.join("transfer.json");
        std::fs::write(
            &file,
            json!({
                "version":1,"sha256":format!("{:x}", Sha256::digest(payload.as_bytes())),
                "payload":payload,
            })
            .to_string(),
        )
        .unwrap();
        let receipt = store.import(&file).unwrap();
        store.activate(&receipt).unwrap();
        store
    }

    #[test]
    fn old_rio_keeps_legacy_core_publication_even_with_client_activities() {
        let mut relay = relay_fixture("original", Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        relay.negotiate_activity_definition(&json!({"optional_features": [
            FEATURE, kiki_desktop_contracts::activity::MODULE_FEATURE
        ]}));
        let publication = relay
            .refresh("0123456789abcdef0123456789abcdef", || Some(1))
            .unwrap()
            .unwrap();
        assert!(publication.get("activity_definition").is_none());
    }

    #[test]
    fn relay_bridge_requires_receipt_and_never_sends_delayed_calls_to_new_core() {
        assert_replacement_is_fenced("replacement");
    }

    #[test]
    fn replacement_cannot_reuse_the_retired_instance_id() {
        assert_replacement_is_fenced("original");
    }

    fn assert_replacement_is_fenced(replacement_id: &'static str) {
        let original = Arc::new(AtomicUsize::new(0));
        let replacement = Arc::new(AtomicUsize::new(0));
        let runtime = Arc::new(Mutex::new(Some(fixture_runtime(
            "original",
            original.clone(),
        ))));
        let source = runtime.clone();
        let mut relay = VerifiedCoreRelay::from_source(move || source.lock().unwrap().clone());
        let publish = relay.refresh("conversation", || Some(1)).unwrap().unwrap();
        assert_eq!(publish["source_instance_id"], "original");
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_publish_reply","request_id":1,"result":"ok",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();

        let invoke = |publication, call_id| {
            json!({"type":"core_relay_invoke", "conversation_id":"conversation",
            "provider_id":"provider", "publication_id":publication, "call_id":call_id, "capability_id":"flight_state",
            "read_only":true,"arguments":{}})
        };
        assert_eq!(
            relay
                .receive("conversation", &invoke("p1", "1"))
                .unwrap()
                .unwrap()["result"],
            "executed"
        );
        *runtime.lock().unwrap() = Some(fixture_runtime(replacement_id, replacement.clone()));
        assert_eq!(
            relay
                .receive("conversation", &invoke("p1", "2"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let withdraw = relay.refresh("conversation", || Some(2)).unwrap().unwrap();
        assert_eq!(withdraw["type"], "core_relay_withdraw");
        assert!(relay.refresh("conversation", || Some(3)).unwrap().is_none());
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_withdraw_reply", "request_id":1,"result":"settled",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        assert!(relay.refresh("conversation", || Some(3)).unwrap().is_none());
        relay
            .receive(
                "conversation",
                &json!({"type":"core_relay_withdraw_reply", "request_id":2,"result":"settled",
            "provider_id":"provider","publication_id":"p1"}),
            )
            .unwrap();
        assert_eq!(
            relay.refresh("conversation", || Some(3)).unwrap().unwrap()["previous_publication_id"],
            "p1"
        );
        let accepted = relay.receive(
            "conversation",
            &json!({"type":"core_relay_publish_reply", "request_id":3,"result":"ok",
                "provider_id":"provider","publication_id":"p2"}),
        );
        if replacement_id == "original" {
            // A withdrawal receipt cannot authorize a new writer under the retired ID.
            assert_eq!(accepted.unwrap_err().kind(), io::ErrorKind::NotConnected);
            assert_eq!(original.load(Ordering::SeqCst), 1);
            assert_eq!(replacement.load(Ordering::SeqCst), 0);
            return;
        }
        accepted.unwrap();
        assert_eq!(
            relay
                .receive("conversation", &invoke("p1", "2"))
                .unwrap()
                .unwrap()["result"],
            "rejected"
        );
        let fresh = invoke("p2", "3");
        assert_eq!(
            relay.receive("conversation", &fresh).unwrap().unwrap()["output"]["fixture"],
            replacement_id
        );
        assert_eq!(
            relay.receive("conversation", &fresh).unwrap().unwrap()["result"],
            "rejected"
        );
        assert_eq!(original.load(Ordering::SeqCst), 1);
        assert_eq!(replacement.load(Ordering::SeqCst), 1);
    }
}
