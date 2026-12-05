//! Admission and bounded assembly for captures relayed on the challenged owner
//! connection. This tracks observed producer sessions, not Core mission IDs or
//! original opaque native callback provenance.

use std::collections::HashMap;
use std::time::{Instant, SystemTime};

use kiki_core::sequence_gaps::{GapStatus, SequenceGaps, WINDOW_WIDTH};

use super::{OwnerAuthority, OwnerUpdate, PeerWelcome, ProducerEnvelope, ProducerKind};
use crate::dcs_lua::TelemetryPayload;
use crate::vaicom::chunks::*;
use crate::vaicom::protocol::{RadioEvent, StateChunk};
use crate::vaicom::state::{StateBuffer, VaicomState};
use crate::DcsError;

#[derive(Debug, Clone)]
pub enum CapturePayload {
    Telemetry(Box<TelemetryPayload>),
    Radio(Box<RadioEvent>),
    State {
        state: Box<VaicomState>,
        game_time: Option<kiki_core::world_model_types::GameTime>,
    },
    /// An admitted piece of the current frame. Only State replaces the projection.
    StateChunk,
    /// An admitted sequence whose sample or frame has already been superseded.
    SequenceOnly,
    References(Box<kiki_core::navigation::ReferencePublication>),
    F14MissionPlan(Box<kiki_core::f14_navigation::F14MissionPlan>),
}

/// Internal adapter events for the downstream lifecycle reducer. They are not
/// accepted as legacy wire events or silently converted into Core mission IDs.
#[derive(Debug, Clone)]
pub enum ProducerEvent {
    /// Core clocks at adapter observation, before downstream queueing.
    Timed {
        wall: SystemTime,
        instant: Instant,
        event: Box<ProducerEvent>,
    },
    /// Core-local dispatch barrier carried with an admitted adapter observation.
    /// This variant is not deserializable and is never accepted from the wire.
    Observed {
        revision: u64,
        event: Box<ProducerEvent>,
    },
    Connected(PeerWelcome),
    Updated(OwnerUpdate),
    Lifecycle(Box<ProducerEnvelope>),
    CoverageIncomplete {
        registration_id: String,
        producer_id: String,
        kind: ProducerKind,
    },
    Capture {
        envelope: Box<ProducerEnvelope>,
        payload: CapturePayload,
    },
    Lost,
}

#[derive(Default)]
struct Window {
    highest: Option<u64>,
    bits: [u64; 16],
}

impl Window {
    fn admits(&self, sequence: u64) -> bool {
        let Some(distance) = self
            .highest
            .and_then(|highest| highest.checked_sub(sequence))
        else {
            return true;
        };
        distance < WINDOW_WIDTH && self.bits[distance as usize / 64] & (1 << (distance % 64)) == 0
    }

    /// Commit only after successful decoding and admission.
    fn record(&mut self, sequence: u64) {
        if self.highest.is_none_or(|highest| highest < sequence) {
            let distance = self
                .highest
                .map_or(WINDOW_WIDTH, |highest| sequence - highest);
            let old = self.bits;
            self.bits.fill(0);
            if distance < WINDOW_WIDTH {
                let words = distance as usize / 64;
                let shift = distance as usize % 64;
                for index in words..16 {
                    self.bits[index] = old[index - words] << shift;
                    if shift != 0 && index > words {
                        self.bits[index] |= old[index - words - 1] >> (64 - shift);
                    }
                }
            }
            self.highest = Some(sequence);
        }
        let distance = self.highest.expect("highest established above") - sequence;
        self.bits[distance as usize / 64] |= 1 << (distance % 64);
    }
}

struct Frame {
    id: String,
    game_time: Option<kiki_core::world_model_types::GameTime>,
    chunks: StateBuffer,
}

#[derive(Default)]
struct Stream {
    identity: Option<super::Registration>,
    window: Window,
    gaps: SequenceGaps,
    confirmed_loss: bool,
    latest_telemetry: Option<u64>,
    latest_frame: Option<u64>,
    frame: Option<Frame>,
    latest_references: HashMap<kiki_core::navigation::ReferenceSource, u64>,
    latest_f14_mission_plan: Option<u64>,
}

impl Stream {
    fn incomplete(&self) -> bool {
        self.confirmed_loss || self.gaps.has_pending() || self.frame.is_some()
    }

    fn accept_chunk(
        &mut self,
        envelope: &ProducerEnvelope,
        chunk: StateChunk,
    ) -> Result<Option<CapturePayload>, DcsError> {
        validate_chunk(&chunk)?;
        let first = envelope
            .sequence
            .checked_sub(u64::from(chunk.cid - 1))
            .ok_or(DcsError::ProducerField {
                field: "chunk sequence",
            })?;
        let id = envelope
            .frame_id
            .as_deref()
            .ok_or(DcsError::ProducerField { field: "frame_id" })?;
        if self.latest_frame.is_some_and(|latest| first < latest) {
            return Ok(Some(CapturePayload::SequenceOnly));
        }
        if self.latest_frame != Some(first) {
            self.confirmed_loss |= self.frame.is_some();
            self.latest_frame = Some(first);
            self.frame = Some(Frame {
                id: id.to_owned(),
                game_time: envelope.game_time,
                chunks: StateBuffer::new(),
            });
        }
        let Some(frame) = &mut self.frame else {
            return Ok(None);
        };
        if frame.id != id {
            self.frame = None;
            self.confirmed_loss = true;
            return Ok(None);
        }
        if frame.game_time != envelope.game_time {
            // Preserve the body when chunks disagree on their capture time.
            // If only the optional mission start differs, elapsed time survives.
            frame.game_time = frame
                .game_time
                .filter(|time| {
                    envelope
                        .game_time
                        .is_some_and(|other| time.elapsed_s == other.elapsed_s)
                })
                .map(|time| kiki_core::world_model_types::GameTime {
                    mission_start_s: None,
                    ..time
                });
        }
        frame.chunks.add_chunk(chunk);
        if frame.chunks.is_complete() {
            let game_time = frame.game_time;
            let state = frame.chunks.extract_state();
            self.frame = None;
            Ok(Some(CapturePayload::State {
                state: Box::new(state),
                game_time,
            }))
        } else {
            Ok(Some(CapturePayload::StateChunk))
        }
    }
}

pub struct ProducerSession {
    authority: OwnerAuthority,
    streams: HashMap<String, Stream>,
    incomplete: bool,
    epoch: Option<String>,
}

impl ProducerSession {
    pub fn player_epoch(&self) -> Option<&str> {
        self.authority.player_epoch.as_deref()
    }
    pub fn new(authority: OwnerAuthority) -> Self {
        let epoch = authority.epoch.clone();
        Self {
            authority,
            streams: HashMap::new(),
            incomplete: false,
            epoch,
        }
    }

    pub fn apply(&mut self, update: &OwnerUpdate) -> Result<(), DcsError> {
        let seat_changed = matches!(&update.update, super::OwnerChange::PlayerBindingChanged { player_epoch, .. }
            if self.authority.player_epoch != *player_epoch);
        self.authority.apply(update)?;
        if let super::OwnerChange::RegistrationRevoked { registration } = &update.update {
            if let Some(stream) = self.streams.remove(&registration.registration_id) {
                self.incomplete |= stream.incomplete();
            }
        } else if seat_changed {
            for stream in self.streams.values_mut() {
                stream.confirmed_loss |= stream.frame.take().is_some();
            }
        }
        Ok(())
    }

    pub fn invalidate(&mut self) {
        self.authority.invalidate();
        for stream in self.streams.values_mut() {
            let lost_sequences = !stream.gaps.close().is_empty();
            self.incomplete |= stream.frame.is_some() || lost_sequences;
            stream.frame = None;
        }
    }

    /// Retain private deduplication only for unchanged tuples in a new challenged
    /// snapshot. This never restores authority from cached or arriving data.
    pub fn rebind(mut self, authority: OwnerAuthority) -> Self {
        if self.epoch != authority.epoch {
            self.streams.clear();
            self.incomplete = false;
            self.epoch = authority.epoch.clone();
        }
        self.streams
            .retain(|id, stream| authority.registrations.get(id) == stream.identity.as_ref());
        self.authority = authority;
        self
    }

    pub fn capture_incomplete(&self) -> bool {
        self.incomplete
            || self
                .streams
                .values()
                .any(|stream| stream.confirmed_loss || stream.gaps.has_pending())
    }

    pub fn stream_incomplete(&self, registration_id: &str) -> bool {
        self.streams
            .get(registration_id)
            .is_some_and(|stream| stream.confirmed_loss)
    }

    pub fn accept(
        &mut self,
        envelope: ProducerEnvelope,
    ) -> Result<Option<ProducerEvent>, DcsError> {
        if envelope.kind == ProducerKind::Lifecycle {
            if self.authority.observe_lifecycle(&envelope)? {
                if self.authority.phase == super::OwnerPhase::Ended {
                    self.incomplete |= self.streams.values().any(Stream::incomplete);
                    self.streams.clear();
                }
                return Ok(Some(ProducerEvent::Lifecycle(Box::new(envelope))));
            }
            return Ok(None);
        }
        let Some(registration) = self.authority.registration_for(&envelope)? else {
            return Ok(None);
        };
        let stream = self
            .streams
            .entry(registration.registration_id.clone())
            .or_default();
        stream.identity = Some(registration.clone());
        if !stream.window.admits(envelope.sequence) {
            return Ok(None);
        }
        let payload = serde_json::Value::Object(envelope.payload.clone());
        let decoded = match envelope.kind {
            ProducerKind::References => {
                if payload["source"] == "f14_mission_plan" {
                    let publication = kiki_core::f14_navigation::F14MissionPlan::decode(payload)
                        .ok_or(DcsError::ProducerField {
                            field: "F-14 mission plan",
                        })?;
                    if stream
                        .latest_f14_mission_plan
                        .is_some_and(|latest| envelope.sequence <= latest)
                    {
                        CapturePayload::SequenceOnly
                    } else {
                        stream.latest_f14_mission_plan = Some(envelope.sequence);
                        CapturePayload::F14MissionPlan(Box::new(publication))
                    }
                } else {
                    let publication = kiki_core::navigation::ReferencePublication::decode(payload)
                        .ok_or(DcsError::ProducerField {
                            field: "reference publication",
                        })?;
                    if stream
                        .latest_references
                        .get(&publication.source)
                        .is_some_and(|latest| envelope.sequence <= *latest)
                    {
                        CapturePayload::SequenceOnly
                    } else {
                        stream
                            .latest_references
                            .insert(publication.source, envelope.sequence);
                        CapturePayload::References(Box::new(publication))
                    }
                }
            }
            ProducerKind::Radio => {
                let radio: RadioEvent = serde_json::from_value(payload)?;
                if !radio.domsg {
                    return Ok(None);
                }
                CapturePayload::Radio(Box::new(radio))
            }
            ProducerKind::State if envelope.producer_id == "kiki_export" => {
                let sample = serde_json::from_value(payload)?;
                if stream
                    .latest_telemetry
                    .is_some_and(|latest| latest >= envelope.sequence)
                {
                    CapturePayload::SequenceOnly
                } else {
                    stream.latest_telemetry = Some(envelope.sequence);
                    CapturePayload::Telemetry(Box::new(sample))
                }
            }
            ProducerKind::State => {
                let chunk = serde_json::from_value(payload)?;
                let Some(capture) = stream.accept_chunk(&envelope, chunk)? else {
                    return Ok(None);
                };
                capture
            }
            _ => {
                return Err(DcsError::ProducerField {
                    field: "capture payload kind",
                })
            }
        };
        stream.window.record(envelope.sequence);
        stream.confirmed_loss |= stream
            .gaps
            .observe(envelope.sequence)
            .iter()
            .any(|gap| gap.status == GapStatus::Confirmed);
        Ok(Some(ProducerEvent::Capture {
            envelope: Box::new(envelope),
            payload: decoded,
        }))
    }
}

fn validate_chunk(chunk: &StateChunk) -> Result<(), DcsError> {
    let data = chunk.get_payload_data();
    macro_rules! check {
        ($kind:ty) => {
            serde_json::from_value::<$kind>(data)
                .map(|_| ())
                .map_err(DcsError::from)
        };
    }
    match chunk.cid {
        1 => check!(Chunk1Payload),
        2 => check!(Chunk2Payload),
        3 => check!(Chunk3Payload),
        4 => check!(Chunk4Payload),
        5 => check!(Chunk5Payload),
        6 => check!(Chunk6Payload),
        7 => check!(Chunk7Payload),
        8 => check!(Chunk8Payload),
        9 => check!(Chunk9Payload),
        10 => check!(Chunk10Payload),
        11 => check!(Chunk11Payload),
        _ => Err(DcsError::ProducerField { field: "chunk id" }),
    }
}
