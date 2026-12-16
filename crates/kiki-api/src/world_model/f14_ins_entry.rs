//! INS indications and navigation-entry evidence for the current player.

use std::time::{Duration, Instant};

use kiki_core::context_v2::ControlValue;
use kiki_core::f14_display::{TidClassification, TidContext, TidSample};
use kiki_core::world_model_types::GameTime;
use serde::Serialize;

use super::observations::ObservationTime;
use super::{WorldModel, SOURCE_DCS_LUA};

const SOURCE_GAP: Duration = Duration::from_secs(2);
const STABLE: Duration = Duration::from_millis(500);
const OWN_GAP: Duration = Duration::from_secs(5);
const OWN_SUSTAINED_SECONDS: f64 = 25.0;

/// Eligibility of retained Lua navigation evidence at the time of a read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavigationEvidence {
    Missing,
    Current,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct NavigationQualification {
    pub mode: NavigationEvidence,
    pub entry: NavigationEvidence,
}

fn qualify_navigation_evidence(
    now: Instant,
    instant: Option<Instant>,
    eligible: bool,
) -> NavigationEvidence {
    match instant {
        Some(instant) if eligible && now.saturating_duration_since(instant) <= SOURCE_GAP => {
            NavigationEvidence::Current
        }
        Some(_) if eligible => NavigationEvidence::Expired,
        _ => NavigationEvidence::Missing,
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub(super) struct EvidenceTime {
    pub received_at_ms: u64,
    pub model_time_s: Option<f64>,
}

impl EvidenceTime {
    fn new(at: ObservationTime, game: Option<GameTime>) -> Self {
        Self {
            received_at_ms: at.unix_ms(),
            model_time_s: game.map(|g| g.elapsed_s),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct DirectNumber {
    pub value: Option<u16>,
    pub source: &'static str,
    pub observed_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct InsStatus {
    pub selector: DirectNumber,
    pub ready: DirectNumber,
    pub stby: DirectNumber,
    pub alignment: &'static str,
    pub alignment_basis: &'static str,
    pub completion_observed_at_ms: Option<u64>,
    pub tid_mode: Option<String>,
    pub tid_alignment_visible: Option<bool>,
    pub tid_mode_source: &'static str,
    pub tid_mode_observed_at: Option<EvidenceTime>,
    pub tid_mode_availability: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct EntryStatus {
    pub state: &'static str,
    pub basis: &'static str,
    pub actor: &'static str,
    pub input_basis: &'static str,
    pub source: &'static str,
    pub first_entry: Option<EvidenceTime>,
    pub last_entry: Option<EvidenceTime>,
    pub last_slot: Option<String>,
    pub last_field: Option<&'static str>,
    pub input_active: Option<bool>,
    pub latest_observation: Option<EvidenceTime>,
    pub own_aircraft_return: Option<EvidenceTime>,
    pub own_aircraft_confirmed_through: Option<EvidenceTime>,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct InsEntryStatus {
    pub ins: InsStatus,
    pub jester_entry: EntryStatus,
}

#[derive(Debug, Clone)]
struct TimedTidMode {
    mode: Option<String>,
    alignment_visible: Option<bool>,
    available: bool,
    at: ObservationTime,
    model_time_s: Option<f64>,
    registration: String,
}

#[derive(Debug, Clone)]
struct OwnInterval {
    start: EvidenceTime,
    latest: EvidenceTime,
    last_instant: Instant,
    samples: u32,
}

#[derive(Debug, Clone, Default)]
pub(super) struct F14InsEntryState {
    alignment_stage: u8,
    alignment_selector: Option<u16>,
    alignment_completion: Option<u64>,
    tid_mode: Option<TimedTidMode>,
    first_entry: Option<EvidenceTime>,
    qualified_coverage: bool,
    last_entry: Option<EvidenceTime>,
    last_slot: Option<String>,
    last_field: Option<&'static str>,
    input_active: Option<bool>,
    last_observation: Option<EvidenceTime>,
    last_instant: Option<Instant>,
    last_model_time_s: Option<f64>,
    registration: Option<String>,
    continuity: bool,
    own: Option<OwnInterval>,
    completed_own: Option<OwnInterval>,
    finished: bool,
}

fn numeric(value: ControlValue) -> Option<u16> {
    match value {
        ControlValue::Bool(value) => Some(u16::from(value)),
        ControlValue::Integer(value) => Some(value),
        _ => None,
    }
}

impl F14InsEntryState {
    fn interrupt_entry(&mut self) {
        self.continuity = false;
        self.own = None;
        self.completed_own = None;
        self.finished = false;
        self.input_active = None;
    }

    fn interrupt_bios(&mut self) {
        self.interrupt_entry();
        self.alignment_stage = 0;
        self.alignment_selector = None;
    }

    fn observe_bios(&mut self, selector: u16, ready: u16, stby: u16, at: ObservationTime) {
        let changed_to_alignment = matches!(selector, 1 | 2)
            && self
                .alignment_selector
                .is_some_and(|previous| previous != selector);
        if changed_to_alignment
            || (matches!(selector, 1 | 2)
                && self.alignment_stage != 1
                && ready == 1
                && stby == 1
                && self.alignment_completion.is_some())
        {
            self.alignment_completion = None;
            self.alignment_stage = 0;
        }
        self.alignment_selector = Some(selector);
        if !matches!(selector, 1 | 2) {
            self.alignment_stage = 0;
            return;
        }
        match (ready, stby) {
            (1, 1) => self.alignment_stage = 1,
            (0, 1) if self.alignment_stage >= 1 => self.alignment_stage = 2,
            (1, 0) if self.alignment_stage == 2 => {
                self.alignment_stage = 3;
                self.alignment_completion = Some(at.unix_ms());
            }
            _ => {}
        }
    }

    fn observe_tid(
        &mut self,
        context: &TidClassification,
        sample: &TidSample,
        at: ObservationTime,
        game: Option<GameTime>,
    ) {
        if self.last_instant.is_some_and(|last| at.instant < last)
            || matches!((self.last_model_time_s, game), (Some(last), Some(game)) if game.elapsed_s < last)
        {
            return;
        }
        if self.last_instant.is_some_and(|last| {
            at.instant
                .checked_duration_since(last)
                .is_none_or(|gap| gap > OWN_GAP)
        }) {
            self.interrupt_entry();
        }
        self.last_instant = Some(at.instant);
        if let Some(game) = game {
            self.last_model_time_s = Some(game.elapsed_s);
        }
        let time = EvidenceTime::new(at, game);
        self.last_observation = Some(time);
        if !sample.available {
            self.interrupt_entry();
            return;
        }
        let Some(input) = sample.input.as_deref() else {
            self.input_active = None;
            self.own = None;
            return;
        };
        let qualified = context.context == TidContext::NavigationSlot;
        if qualified || context.context == TidContext::OwnAircraft {
            self.qualified_coverage = true;
        }
        let field = if input.starts_with("LN") || input.starts_with("LS") {
            Some("latitude")
        } else if input.starts_with("LE") || input.starts_with("LW") {
            Some("longitude")
        } else if input.starts_with("AL") {
            Some("altitude")
        } else {
            None
        };
        let coordinate_entry = matches!(field, Some("latitude" | "longitude"));
        if qualified && coordinate_entry {
            if !self.continuity || self.finished || self.first_entry.is_none() {
                self.first_entry = Some(time);
                self.completed_own = None;
            }
            self.continuity = true;
            self.finished = false;
        }
        if qualified && field.is_some() && self.continuity && self.first_entry.is_some() {
            self.last_entry = Some(time);
            self.last_slot = context.slot.map(str::to_owned);
            self.last_field = field;
            self.input_active = Some(true);
            self.own = None;
            return;
        }
        self.input_active =
            (qualified || context.context == TidContext::OwnAircraft).then_some(!input.is_empty());
        if !self.continuity
            || self.first_entry.is_none()
            || context.context != TidContext::OwnAircraft
            || context.function != Some("coordinates")
            || !input.is_empty()
        {
            self.own = None;
            return;
        }
        let reset = self.own.as_ref().is_none_or(|own| {
            at.instant.checked_duration_since(own.last_instant).is_none_or(|gap| gap > OWN_GAP)
                || own.latest.model_time_s.is_some() != time.model_time_s.is_some()
                || matches!((own.latest.model_time_s, time.model_time_s), (Some(previous), Some(current)) if current < previous || current - previous > OWN_GAP.as_secs_f64())
        });
        if reset {
            self.own = Some(OwnInterval {
                start: time,
                latest: time,
                last_instant: at.instant,
                samples: 1,
            });
        } else if let Some(own) = &mut self.own {
            own.latest = time;
            own.last_instant = at.instant;
            own.samples += 1;
            if own.samples >= 2
                && matches!((own.start.model_time_s, time.model_time_s), (Some(first), Some(last)) if last - first >= OWN_SUSTAINED_SECONDS)
            {
                self.finished = true;
                if self
                    .completed_own
                    .as_ref()
                    .is_none_or(|previous| previous.start.model_time_s == own.start.model_time_s)
                {
                    self.completed_own = Some(own.clone());
                }
            }
        }
    }
}

impl WorldModel {
    pub(super) fn interrupt_f14_bios(&mut self) {
        self.f14_ins_entry.interrupt_bios();
    }

    pub(super) fn observe_f14_ins_bios(&mut self, at: ObservationTime) {
        let selector = self.f14_bios_control_at("RIO_TID_MODE_NAV", at);
        let ready = self.f14_bios_control_at("RIO_TID_READY_LIGHT_1", at);
        let stby = self.f14_bios_control_at("RIO_TID_STBY_LIGHT_1", at);
        let (
            Some((selector, _, selector_changed)),
            Some((ready, _, ready_changed)),
            Some((stby, _, stby_changed)),
        ) = (selector, ready, stby)
        else {
            self.f14_ins_entry.alignment_stage = 0;
            return;
        };
        if [selector_changed, ready_changed, stby_changed]
            .into_iter()
            .any(|changed| {
                at.instant
                    .checked_duration_since(changed)
                    .is_none_or(|age| age < STABLE)
            })
        {
            return;
        }
        if let (Some(selector), Some(ready), Some(stby)) =
            (numeric(selector), numeric(ready), numeric(stby))
        {
            self.f14_ins_entry.observe_bios(selector, ready, stby, at);
        }
    }

    pub(super) fn observe_f14_entry_readout(
        &mut self,
        context: &TidClassification,
        sample: &TidSample,
        at: ObservationTime,
        game: Option<GameTime>,
        registration: &str,
    ) {
        if !self.context.player_available()
            || self.observations.registration(SOURCE_DCS_LUA) != Some(registration)
        {
            return;
        }
        if self
            .f14_ins_entry
            .last_instant
            .is_some_and(|instant| instant.elapsed() > SOURCE_GAP)
        {
            self.context_snapshot();
        }
        if self.f14_ins_entry.registration.as_deref() != Some(registration) {
            self.f14_ins_entry.interrupt_entry();
            self.f14_ins_entry.registration = Some(registration.to_owned());
        }
        self.f14_ins_entry.observe_tid(context, sample, at, game);
    }

    pub fn observe_f14_ins_tid(
        &mut self,
        sample: &kiki_core::f14_nav_display::F14TidNav,
        registration: &str,
        at: ObservationTime,
    ) {
        if !self.context.player_available()
            || self.observations.registration(SOURCE_DCS_LUA) != Some(registration)
        {
            return;
        }
        if self
            .f14_ins_entry
            .tid_mode
            .as_ref()
            .is_some_and(|mode| mode.at.instant.elapsed() > SOURCE_GAP)
        {
            self.context_snapshot();
        }
        let sample_elapsed_s = sample
            .sample_elapsed_s
            .filter(|v| v.is_finite() && *v >= 0.0);
        if self.f14_ins_entry.tid_mode.as_ref().is_some_and(|prior| prior.registration == registration && (at.instant < prior.at.instant || matches!((prior.model_time_s, sample_elapsed_s), (Some(previous), Some(current)) if current <= previous))) { return; }
        let mode = sample
            .mode
            .as_deref()
            .filter(|m| matches!(*m, "IN" | "MV" | "AH" | "IM"))
            .map(str::to_owned);
        self.f14_ins_entry.tid_mode = Some(TimedTidMode {
            mode,
            available: sample.available,
            alignment_visible: sample.alignment_visible,
            at,
            model_time_s: sample_elapsed_s,
            registration: registration.to_owned(),
        });
    }

    #[cfg(test)]
    pub(super) fn f14_ins_entry_status(&self) -> InsEntryStatus {
        self.f14_ins_entry_evaluation().0
    }

    pub(super) fn f14_ins_entry_evaluation(&self) -> (InsEntryStatus, NavigationQualification) {
        let direct = |name| match self.f14_bios_control(name) {
            Some((value, at, _)) => DirectNumber {
                value: numeric(value),
                source: "dcs_bios",
                observed_at_ms: Some(at.unix_ms()),
            },
            None => DirectNumber {
                value: None,
                source: "dcs_bios",
                observed_at_ms: None,
            },
        };
        let selector = direct("RIO_TID_MODE_NAV");
        let ready = direct("RIO_TID_READY_LIGHT_1");
        let stby = direct("RIO_TID_STBY_LIGHT_1");
        let completion = if matches!(selector.value, Some(1 | 2))
            && self.f14_ins_entry.alignment_selector != selector.value
        {
            None
        } else {
            self.f14_ins_entry.alignment_completion
        };
        let alignment = if matches!(selector.value, Some(1 | 2))
            && self.f14_ins_entry.alignment_selector == selector.value
            && self.f14_ins_entry.alignment_stage == 3
            && ready.value == Some(1)
            && stby.value == Some(0)
        {
            "completion_indicated"
        } else if matches!(selector.value, Some(1 | 2))
            && self.f14_ins_entry.alignment_selector == selector.value
            && matches!(
                (self.f14_ins_entry.alignment_stage, ready.value, stby.value),
                (1, Some(1), Some(1)) | (2, Some(0), Some(1))
            )
        {
            "aligning"
        } else {
            "unknown"
        };
        let tid = self.f14_ins_entry.tid_mode.as_ref();
        let entry = &self.f14_ins_entry;
        let now = Instant::now();
        let qualify = |instant: Option<Instant>, registration: Option<&str>| {
            qualify_navigation_evidence(
                now,
                instant,
                self.context.player_available()
                    && registration.is_some_and(|registration| {
                        self.observations.registration(SOURCE_DCS_LUA) == Some(registration)
                    }),
            )
        };
        let qualification = NavigationQualification {
            mode: qualify(
                tid.map(|mode| mode.at.instant),
                tid.map(|mode| mode.registration.as_str()),
            ),
            entry: qualify(entry.last_instant, entry.registration.as_deref()),
        };
        let tid_valid = qualification.mode == NavigationEvidence::Current
            && tid.is_some_and(|mode| mode.available);
        let current = qualification.entry == NavigationEvidence::Current;
        let state = if entry.last_observation.is_none() {
            "unknown"
        } else if !current {
            "history_incomplete"
        } else if entry.finished && entry.continuity {
            "procedure_end_inferred"
        } else if entry.first_entry.is_some() && entry.continuity {
            "in_progress_inferred"
        } else if entry.first_entry.is_some() {
            "history_incomplete"
        } else if entry.qualified_coverage {
            "not_observed"
        } else {
            "unknown"
        };
        (
            InsEntryStatus {
                ins: InsStatus {
                    selector,
                    ready,
                    stby,
                    alignment,
                    alignment_basis: if alignment == "unknown" {
                        "unknown"
                    } else {
                        "observed_sequence"
                    },
                    completion_observed_at_ms: completion,
                    tid_mode: tid.filter(|_| tid_valid).and_then(|mode| mode.mode.clone()),
                    tid_alignment_visible: tid
                        .filter(|_| tid_valid)
                        .and_then(|mode| mode.alignment_visible),
                    tid_mode_source: "kiki_export_tid",
                    tid_mode_observed_at: tid.map(|mode| EvidenceTime {
                        received_at_ms: mode.at.unix_ms(),
                        model_time_s: mode.model_time_s,
                    }),
                    tid_mode_availability: if tid_valid {
                        "available"
                    } else {
                        "unavailable"
                    },
                },
                jester_entry: EntryStatus {
                    state,
                    basis: match state {
                        "procedure_end_inferred" | "in_progress_inferred" => "inferred",
                        "not_observed" => "observed",
                        _ => "unknown",
                    },
                    actor: "unknown",
                    input_basis: if entry.first_entry.is_some() {
                        "observed"
                    } else {
                        "unknown"
                    },
                    source: "tid_and_dcs_bios",
                    first_entry: entry.first_entry,
                    last_entry: entry.last_entry,
                    last_slot: entry.last_slot.clone(),
                    last_field: entry.last_field,
                    input_active: if current { entry.input_active } else { None },
                    latest_observation: entry.last_observation,
                    own_aircraft_return: entry
                        .completed_own
                        .as_ref()
                        .or(entry.own.as_ref())
                        .map(|own| own.start),
                    own_aircraft_confirmed_through: entry
                        .completed_own
                        .as_ref()
                        .or(entry.own.as_ref())
                        .map(|own| own.latest),
                },
            },
            qualification,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::f14_display::classify_tid;

    #[test]
    fn qualification_uses_inclusive_gap_and_eligibility() {
        let now = Instant::now();
        let edge = now - SOURCE_GAP;
        assert_eq!(
            qualify_navigation_evidence(now, Some(edge), true),
            NavigationEvidence::Current
        );
        assert_eq!(
            qualify_navigation_evidence(now, Some(edge - Duration::from_nanos(1)), true),
            NavigationEvidence::Expired
        );
        assert_eq!(
            qualify_navigation_evidence(now, Some(edge - Duration::from_nanos(1)), false),
            NavigationEvidence::Missing
        );
        assert_eq!(
            qualify_navigation_evidence(now, None, true),
            NavigationEvidence::Missing
        );
    }

    #[test]
    fn qualification_changes_token_without_changing_serialization() {
        use kiki_core::f14_nav_display::F14TidNav;
        let now = ObservationTime::now();
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        world.observe_f14_ins_tid(
            &F14TidNav {
                available: false,
                sample_elapsed_s: Some(100.0),
                mode: Some("IN".into()),
                alignment_visible: Some(false),
            },
            "export",
            ObservationTime {
                wall: now.wall,
                instant: now.instant - Duration::from_secs(3),
            },
        );
        let original = world.f14_navigation_status();
        let expired = world.context_snapshot().observation_validity["f14_navigation"].clone();
        assert_eq!(
            world.f14_navigation_qualified().1.mode,
            NavigationEvidence::Expired
        );
        assert_eq!(
            expired,
            world.context_snapshot().observation_validity["f14_navigation"]
        );
        world.f14_ins_entry.tid_mode.as_mut().unwrap().at.instant = now.instant;
        assert_eq!(original, world.f14_navigation_status());
        let current = world.context_snapshot().observation_validity["f14_navigation"].clone();
        assert_ne!(expired, current);
        assert_eq!(
            world.f14_navigation_qualified().1.mode,
            NavigationEvidence::Current
        );
        world.observations.close(SOURCE_DCS_LUA, now);
        assert_eq!(original, world.f14_navigation_status());
        let revoked = world.context_snapshot().observation_validity["f14_navigation"].clone();
        assert_ne!(current, revoked);
        assert_eq!(
            world.f14_navigation_qualified().1.mode,
            NavigationEvidence::Missing
        );
        world.observations.ready(
            SOURCE_DCS_LUA,
            "replacement",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        assert_eq!(
            world.f14_navigation_qualified().1.mode,
            NavigationEvidence::Missing
        );
        world.observe_f14_ins_tid(
            &F14TidNav {
                available: true,
                sample_elapsed_s: Some(101.0),
                mode: Some("MV".into()),
                alignment_visible: Some(false),
            },
            "replacement",
            now,
        );
        assert_eq!(
            world.f14_navigation_qualified().1.mode,
            NavigationEvidence::Current
        );
        assert_eq!(world.f14_navigation_status()["ins"]["tid_mode"], "MV");
    }

    #[test]
    fn current_incomplete_entry_is_distinct_from_expired_history() {
        let now = ObservationTime::now();
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        let sample = TidSample {
            available: false,
            input: None,
            left: None,
            right: None,
            extra_left: None,
            extra_right: None,
            track_br: false,
            track_aspect: false,
        };
        world.observe_f14_tid(&sample, 1, "export", Some("export"), None, now);
        world.f14_ins_entry.first_entry = Some(EvidenceTime::new(now, None));
        world.f14_ins_entry.continuity = false;
        let (current, q) = world.f14_navigation_qualified();
        assert_eq!(current["jester_entry"]["state"], "history_incomplete");
        assert_eq!(q.entry, NavigationEvidence::Current);
        world.f14_ins_entry.last_instant = Some(now.instant - Duration::from_secs(3));
        let (expired, q) = world.f14_navigation_qualified();
        assert_eq!(expired["jester_entry"]["state"], "history_incomplete");
        assert_eq!(q.entry, NavigationEvidence::Expired);
    }

    fn observation(start: ObservationTime, elapsed: f64) -> ObservationTime {
        let delay = Duration::from_secs_f64(elapsed);
        ObservationTime {
            wall: start.wall + delay,
            instant: start.instant + delay,
        }
    }

    fn game(elapsed_s: f64) -> Option<GameTime> {
        Some(GameTime {
            elapsed_s,
            mission_start_s: None,
        })
    }

    fn observe_mode(
        world: &mut WorldModel,
        available: bool,
        mode: Option<&str>,
        sample_elapsed_s: Option<f64>,
        registration: &str,
        at: ObservationTime,
    ) {
        let sample = kiki_core::f14_nav_display::F14TidNav {
            available,
            sample_elapsed_s,
            mode: mode.map(str::to_owned),
            alignment_visible: available.then_some(false),
        };
        world.observe_f14_ins_tid(&sample, registration, at);
    }

    #[test]
    fn cold_alignment_requires_the_observed_light_sequence() {
        let mut state = F14InsEntryState::default();
        let now = ObservationTime::now();
        state.observe_bios(2, 1, 0, now);
        assert!(state.alignment_completion.is_none());
        state.observe_bios(2, 1, 1, observation(now, 245.947));
        state.observe_bios(2, 0, 1, observation(now, 288.581));
        assert!(state.alignment_completion.is_none());
        state.observe_bios(2, 1, 0, observation(now, 354.460));
        let completion = state.alignment_completion;
        assert_eq!(completion, Some(observation(now, 354.460).unix_ms()));
        state.observe_bios(4, 0, 0, observation(now, 365.623));
        assert_eq!(state.alignment_completion, completion);
        assert_eq!(state.alignment_stage, 0);
        state.observe_bios(2, 1, 1, observation(now, 400.0));
        assert_eq!(state.alignment_stage, 1);
        assert!(state.alignment_completion.is_none());
    }

    #[test]
    fn gnd_and_cva_alignment_sequences_never_share_light_history() {
        let mut state = F14InsEntryState::default();
        let now = ObservationTime::now();
        state.observe_bios(1, 1, 1, now);
        state.observe_bios(1, 0, 1, observation(now, 1.0));
        assert_eq!(state.alignment_stage, 2);
        state.observe_bios(2, 1, 0, observation(now, 2.0));
        assert_eq!(state.alignment_stage, 0);
        assert!(state.alignment_completion.is_none());
        state.observe_bios(2, 1, 1, observation(now, 3.0));
        state.observe_bios(2, 0, 1, observation(now, 4.0));
        state.observe_bios(2, 1, 0, observation(now, 5.0));
        assert_eq!(state.alignment_stage, 3);
        assert_eq!(
            state.alignment_completion,
            Some(observation(now, 5.0).unix_ms())
        );
        state.observe_bios(1, 1, 0, observation(now, 6.0));
        assert_eq!(state.alignment_stage, 0);
        assert!(state.alignment_completion.is_none());
        state.observe_bios(1, 1, 1, observation(now, 7.0));
        state.observe_bios(1, 0, 1, observation(now, 8.0));
        state.observe_bios(1, 1, 0, observation(now, 9.0));
        assert_eq!(state.alignment_stage, 3);
        assert_eq!(
            state.alignment_completion,
            Some(observation(now, 9.0).unix_ms())
        );
    }

    #[test]
    fn own_aircraft_interval_restarts_when_model_clock_recovers() {
        let mut state = F14InsEntryState::default();
        let now = ObservationTime::now();
        let input = TidSample {
            available: true,
            input: Some("LN 31@36'0".into()),
            left: Some(String::new()),
            right: Some(String::new()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let mut buttons = [false; 10];
        buttons[0] = true;
        let input_context = classify_tid(&input, Some(3), Some(16383), &buttons, true, 0);
        state.observe_tid(&input_context, &input, now, None);
        let own = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 31@36.0'".into()),
            right: Some("LE 34@30.4'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let own_context = classify_tid(&own, Some(2), Some(57343), &buttons, true, 0);
        for index in 1..=4 {
            state.observe_tid(
                &own_context,
                &own,
                observation(now, f64::from(index) * 2.0),
                None,
            );
        }
        assert_eq!(state.own.as_ref().unwrap().start.model_time_s, None);
        for index in 5..=18 {
            state.observe_tid(
                &own_context,
                &own,
                observation(now, f64::from(index) * 2.0),
                game(f64::from(index) * 2.0),
            );
        }
        assert_eq!(state.own.as_ref().unwrap().start.model_time_s, Some(10.0));
        assert!(state.finished);
        assert_eq!(
            state.completed_own.as_ref().unwrap().latest.model_time_s,
            Some(36.0)
        );
    }

    #[test]
    fn gnd_alignment_is_reported_and_selector_switch_withdraws_it() {
        use super::super::SOURCE_DCS_BIOS;
        use std::collections::HashMap;

        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        let start = ObservationTime {
            wall: now.wall - Duration::from_secs(3),
            instant: now.instant - Duration::from_secs(3),
        };
        world.bios_receiver_ready("bios", start);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at = Some(now.instant);
        let mut values = HashMap::from([
            ("RIO_TID_MODE_NAV".to_string(), ControlValue::Integer(1)),
            (
                "RIO_TID_READY_LIGHT_1".to_string(),
                ControlValue::Integer(1),
            ),
            ("RIO_TID_STBY_LIGHT_1".to_string(), ControlValue::Integer(1)),
        ]);
        let names = values.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&values, &names, start);
        world.observe_f14_bios(&values, &[], observation(start, 0.6));
        assert_eq!(world.f14_ins_entry_status().ins.alignment, "aligning");
        values.insert("RIO_TID_READY_LIGHT_1".into(), ControlValue::Integer(0));
        world.observe_f14_bios(
            &values,
            &["RIO_TID_READY_LIGHT_1".into()],
            observation(start, 0.7),
        );
        world.observe_f14_bios(&values, &[], observation(start, 1.3));
        values.insert("RIO_TID_READY_LIGHT_1".into(), ControlValue::Integer(1));
        values.insert("RIO_TID_STBY_LIGHT_1".into(), ControlValue::Integer(0));
        world.observe_f14_bios(
            &values,
            &[
                "RIO_TID_READY_LIGHT_1".into(),
                "RIO_TID_STBY_LIGHT_1".into(),
            ],
            observation(start, 1.4),
        );
        world.observe_f14_bios(&values, &[], observation(start, 2.0));
        let gnd = world.f14_ins_entry_status().ins;
        assert_eq!(gnd.selector.value, Some(1));
        assert_eq!(gnd.alignment, "completion_indicated");
        values.insert("RIO_TID_MODE_NAV".into(), ControlValue::Integer(2));
        world.observe_f14_bios(
            &values,
            &["RIO_TID_MODE_NAV".into()],
            observation(start, 2.1),
        );
        let transitioning = world.f14_ins_entry_status().ins;
        assert_eq!(transitioning.alignment, "unknown");
        assert!(transitioning.completion_observed_at_ms.is_none());
        world.observe_f14_bios(&values, &[], observation(start, 2.7));
        let cva = world.f14_ins_entry_status().ins;
        assert_eq!(cva.selector.value, Some(2));
        assert_eq!(cva.alignment, "unknown");
        assert!(cva.completion_observed_at_ms.is_none());
    }

    #[test]
    fn elvis54_input_then_own_position_replay_infers_end_without_plan() {
        let mut state = F14InsEntryState::default();
        let start = ObservationTime {
            wall: std::time::SystemTime::now() - Duration::from_secs(50),
            instant: Instant::now() - Duration::from_secs(50),
        };
        let make = |input: Option<&str>, left: Option<&str>, right: Option<&str>| TidSample {
            available: true,
            input: input.map(str::to_owned),
            left: left.map(str::to_owned),
            right: right.map(str::to_owned),
            extra_left: input.map(|_| String::new()),
            extra_right: input.map(|_| String::new()),
            track_br: false,
            track_aspect: false,
        };
        // Recorded HA entry, intermediate value, altitude and non-coordinate page.
        let rows = [
            (513.451, Some("LN 04@20'4"), Some(""), Some("")),
            (515.757, Some(""), Some("LN 42@04.7'"), Some("LE 0@00.0'")),
            (
                518.067,
                Some("LE 000@00'0"),
                Some("LN 42@04.7'"),
                Some("LE 0@00.0'"),
            ),
            (
                520.372,
                Some("LE 000@34'5"),
                Some("LN 42@04.7'"),
                Some("LE 0@00.0'"),
            ),
            (522.677, Some(""), Some("LN 42@04.7'"), Some("LE 34@56.0'")),
            (524.983, None, None, None),
            (527.298, Some("AL+0"), Some("AL -0"), Some("")),
            (529.614, None, None, None),
        ];
        let mut buttons = [false; 10];
        buttons[7] = true;
        for (time, input, left, right) in rows {
            let sample = make(input, left, right);
            let context = classify_tid(&sample, Some(3), Some(0), &buttons, true, 0);
            state.observe_tid(
                &context,
                &sample,
                observation(start, time - 513.451),
                game(time),
            );
        }
        assert_eq!(state.last_field, Some("altitude"));
        assert!(!state.finished);
        // Remaining rows are the actual 531.922 transition and the 13
        // consecutive qualified OWN A/C samples through 562.029.
        let rows = include_str!("../../../kiki-core/tests/fixtures/elvis54-tid.jsonl");
        for line in rows.lines() {
            let row: serde_json::Value = serde_json::from_str(line).unwrap();
            let time = row["t"].as_f64().unwrap();
            if time < 531.922 {
                continue;
            }
            let sample = make(
                row["buffer"].as_str(),
                row["left"].as_str(),
                row["right"].as_str(),
            );
            let mut buttons = [false; 10];
            for button in row["buttons"].as_array().unwrap() {
                buttons[button.as_u64().unwrap() as usize - 1] = true;
            }
            let context = classify_tid(
                &sample,
                row["category"].as_u64().map(|v| v as u16),
                row["source"].as_u64().map(|v| v as u16),
                &buttons,
                true,
                0,
            );
            state.observe_tid(
                &context,
                &sample,
                observation(start, time - 513.451),
                game(time),
            );
        }
        let own = state.own.as_ref().unwrap();
        assert_eq!(own.start.model_time_s, Some(534.227));
        assert_eq!(own.latest.model_time_s, Some(562.029));
        assert_eq!(own.samples, 13);
        assert!(state.finished);
        let sample = make(Some(""), Some("LN 43@23.4'"), Some("LE 40@00.5'"));
        let mut buttons = [false; 10];
        buttons[0] = true;
        let context = classify_tid(&sample, Some(3), Some(16383), &buttons, true, 0);
        state.observe_tid(
            &context,
            &sample,
            observation(start, 564.334 - 513.451),
            game(564.334),
        );
        assert!(state.finished);
        assert!(state.own.is_none());
        let own_sample = make(Some(""), Some("LN 41@29.2'"), Some("LE 40@27.8'"));
        let own_context = classify_tid(&own_sample, Some(2), Some(57343), &buttons, true, 0);
        for time in [566.0, 568.0] {
            state.observe_tid(
                &own_context,
                &own_sample,
                observation(start, time - 513.451),
                game(time),
            );
        }
        assert_eq!(state.own.as_ref().unwrap().samples, 2);
        let confirmed = state.completed_own.as_ref().unwrap();
        assert_eq!(confirmed.start.model_time_s, Some(534.227));
        assert_eq!(confirmed.latest.model_time_s, Some(562.029));
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            start,
        );
        state.registration = Some("export".into());
        world.f14_ins_entry = state.clone();
        let result = world.f14_ins_entry_status().jester_entry;
        assert_eq!(result.state, "procedure_end_inferred");
        assert_eq!(
            result.own_aircraft_return.unwrap().model_time_s,
            Some(534.227)
        );
        assert_eq!(
            result.own_aircraft_confirmed_through.unwrap().model_time_s,
            Some(562.029)
        );
        state.interrupt_entry();
        assert!(!state.finished);
        assert!(!state.continuity);
    }

    #[test]
    fn air_start_and_late_or_interrupted_samples_never_invent_a_completed_entry() {
        let mut state = F14InsEntryState::default();
        let now = ObservationTime::now();
        let sample = TidSample {
            available: true,
            input: Some(String::new()),
            left: Some("LN 13@06.9'".into()),
            right: Some("LE 144@37.5'".into()),
            extra_left: Some(String::new()),
            extra_right: Some(String::new()),
            track_br: false,
            track_aspect: false,
        };
        let mut buttons = [false; 10];
        buttons[0] = true;
        let context = classify_tid(&sample, Some(2), Some(57343), &buttons, true, 0);
        state.observe_tid(&context, &sample, now, game(0.075));
        state.observe_tid(&context, &sample, observation(now, 1.0), game(1.075));
        state.observe_tid(&context, &sample, observation(now, 2.0), game(0.5));
        assert_eq!(state.last_model_time_s, Some(1.075));
        assert!(state.first_entry.is_none());
        assert!(!state.finished);
        assert!(state.own.is_none());
    }

    #[test]
    fn tid_mode_rejects_duplicate_and_older_times_and_registration_loss() {
        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            now,
        );
        let old = ObservationTime {
            wall: now.wall - Duration::from_secs(3),
            instant: now.instant - Duration::from_secs(3),
        };
        observe_mode(&mut world, true, Some("IN"), Some(100.0), "export", old);
        observe_mode(&mut world, true, Some("MV"), Some(100.0), "export", now);
        assert_eq!(
            world.f14_ins_entry_status().ins.tid_mode_availability,
            "unavailable"
        );
        observe_mode(&mut world, true, Some("MV"), Some(99.0), "export", now);
        assert_eq!(
            world.f14_ins_entry_status().ins.tid_mode_availability,
            "unavailable"
        );
        observe_mode(&mut world, true, Some("MV"), Some(101.0), "export", now);
        assert_eq!(
            world.f14_ins_entry_status().ins.tid_mode.as_deref(),
            Some("MV")
        );
        assert_eq!(
            world.f14_ins_entry_status().ins.tid_alignment_visible,
            Some(false)
        );
        observe_mode(&mut world, false, None, Some(102.0), "export", now);
        let missing = world.f14_ins_entry_status().ins;
        assert_eq!(missing.tid_mode_availability, "unavailable");
        assert_eq!(missing.tid_alignment_visible, None);
        assert_eq!(
            missing.tid_mode_observed_at.unwrap().model_time_s,
            Some(102.0)
        );
        world.observations.close(SOURCE_DCS_LUA, now);
        assert_eq!(
            world.f14_ins_entry_status().ins.tid_mode_availability,
            "unavailable"
        );
    }

    #[test]
    fn bios_alignment_survives_tid_failure_and_bios_loss_preserves_tid_mode() {
        use super::super::SOURCE_DCS_BIOS;
        use std::collections::HashMap;

        let mut world = WorldModel::default();
        world.context.active("mission", Some("pilot"));
        let now = ObservationTime::now();
        let start = ObservationTime {
            wall: now.wall - Duration::from_secs(2),
            instant: now.instant - Duration::from_secs(2),
        };
        world.bios_receiver_ready("bios", start);
        world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at = Some(now.instant);
        world.observations.ready(
            SOURCE_DCS_LUA,
            "export",
            world.context.lifecycle.mission_id.as_deref(),
            start,
        );
        let mut values = HashMap::from([
            ("RIO_TID_MODE_NAV".to_string(), ControlValue::Integer(2)),
            (
                "RIO_TID_READY_LIGHT_1".to_string(),
                ControlValue::Integer(1),
            ),
            ("RIO_TID_STBY_LIGHT_1".to_string(), ControlValue::Integer(1)),
        ]);
        let names = values.keys().cloned().collect::<Vec<_>>();
        world.observe_f14_bios(&values, &names, start);
        world.observe_f14_bios(&values, &[], observation(start, 0.6));
        assert_eq!(world.f14_ins_entry.alignment_stage, 1);

        observe_mode(
            &mut world,
            true,
            Some("IN"),
            Some(1.0),
            "export",
            observation(start, 0.7),
        );
        let failed = TidSample {
            available: false,
            input: None,
            left: None,
            right: None,
            extra_left: None,
            extra_right: None,
            track_br: false,
            track_aspect: false,
        };
        let unknown = classify_tid(&failed, None, None, &[false; 10], false, 0);
        world.observe_f14_entry_readout(
            &unknown,
            &failed,
            observation(start, 0.75),
            game(1.05),
            "export",
        );
        assert_eq!(world.f14_ins_entry.alignment_stage, 1);
        world.observations.ready(
            SOURCE_DCS_LUA,
            "replacement",
            world.context.lifecycle.mission_id.as_deref(),
            observation(start, 0.8),
        );
        world.observe_f14_entry_readout(
            &unknown,
            &failed,
            observation(start, 0.8),
            game(1.1),
            "replacement",
        );
        assert_eq!(world.f14_ins_entry.alignment_stage, 1);

        values.insert("RIO_TID_READY_LIGHT_1".into(), ControlValue::Integer(0));
        world.observe_f14_bios(
            &values,
            &["RIO_TID_READY_LIGHT_1".into()],
            observation(start, 0.85),
        );
        world.observe_f14_bios(&values, &[], observation(start, 1.4));
        assert_eq!(world.f14_ins_entry.alignment_stage, 2);
        values.insert("RIO_TID_READY_LIGHT_1".into(), ControlValue::Integer(1));
        values.insert("RIO_TID_STBY_LIGHT_1".into(), ControlValue::Integer(0));
        world.observe_f14_bios(
            &values,
            &[
                "RIO_TID_READY_LIGHT_1".into(),
                "RIO_TID_STBY_LIGHT_1".into(),
            ],
            observation(start, 1.5),
        );
        world.observe_f14_bios(&values, &[], observation(start, 2.1));
        assert_eq!(
            world.f14_ins_entry_status().ins.alignment,
            "completion_indicated"
        );
        observe_mode(
            &mut world,
            true,
            Some("IN"),
            Some(2.0),
            "replacement",
            observation(start, 2.1),
        );
        world.bios_receiver_stopped("bios", observation(start, 2.2));
        let status = world.f14_ins_entry_status().ins;
        assert_eq!(status.selector.value, None);
        assert_eq!(status.alignment, "unknown");
        assert_eq!(status.tid_mode.as_deref(), Some("IN"));
        assert_eq!(status.tid_mode_availability, "available");
    }
}
