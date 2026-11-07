//! Admission and bounded assembly for captures relayed on the challenged owner
//! connection. This tracks observed producer sessions, not Core mission IDs or
//! original opaque native callback provenance.

use std::collections::HashMap;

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
    State(Box<VaicomState>),
    References(Box<kiki_core::navigation::ReferencePublication>),
}

/// Internal adapter events for the downstream lifecycle reducer. They are not
/// accepted as legacy wire events or silently converted into Core mission IDs.
#[derive(Debug, Clone)]
pub enum ProducerEvent {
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
    incomplete: bool,
}

impl Window {
    fn accept(&mut self, sequence: u64) -> bool {
        let Some(highest) = self.highest else {
            self.highest = Some(sequence);
            self.bits[0] = 1;
            self.incomplete |= sequence > 1;
            return true;
        };
        if sequence > highest {
            let distance = sequence - highest;
            self.incomplete |= distance > 1;
            let old = self.bits;
            self.bits.fill(0);
            if distance < 1024 {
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
            self.bits[0] |= 1;
            return true;
        }
        let distance = highest - sequence;
        if distance >= 1024 {
            self.incomplete = true;
            return false;
        }
        let word = &mut self.bits[distance as usize / 64];
        let bit = 1 << (distance % 64);
        if *word & bit != 0 {
            return false;
        }
        *word |= bit;
        true
    }
}

struct Frame {
    id: String,
    first_sequence: u64,
    chunks: StateBuffer,
}

#[derive(Default)]
struct Stream {
    identity: Option<super::Registration>,
    window: Window,
    latest_frame: Option<u64>,
    frame: Option<Frame>,
    latest_references: HashMap<kiki_core::navigation::ReferenceSource, u64>,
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
        self.authority.apply(update)?;
        if let super::OwnerChange::RegistrationRevoked { registration } = &update.update {
            self.incomplete |= self
                .streams
                .get(&registration.registration_id)
                .is_some_and(|stream| stream.window.incomplete || stream.frame.is_some());
            self.streams.remove(&registration.registration_id);
        }
        Ok(())
    }

    pub fn invalidate(&mut self) {
        self.authority.invalidate();
        for stream in self.streams.values_mut() {
            self.incomplete |= stream.frame.is_some();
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
        self.incomplete || self.streams.values().any(|stream| stream.window.incomplete)
    }

    pub fn stream_incomplete(&self, registration_id: &str) -> bool {
        self.streams
            .get(registration_id)
            .is_some_and(|stream| stream.window.incomplete)
    }

    pub fn accept(
        &mut self,
        envelope: ProducerEnvelope,
    ) -> Result<Option<ProducerEvent>, DcsError> {
        if envelope.kind == ProducerKind::Lifecycle {
            if self.authority.observe_lifecycle(&envelope)? {
                self.incomplete |= self
                    .streams
                    .values()
                    .any(|stream| stream.frame.is_some() || stream.window.incomplete);
                self.streams.clear();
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
        if !stream.window.accept(envelope.sequence) {
            return Ok(None);
        }
        let payload = serde_json::Value::Object(envelope.payload.clone());
        let decoded = match envelope.kind {
            ProducerKind::References => {
                let publication = kiki_core::navigation::ReferencePublication::decode(payload)
                    .ok_or(DcsError::ProducerField {
                        field: "reference publication",
                    })?;
                if stream
                    .latest_references
                    .get(&publication.source)
                    .is_some_and(|latest| envelope.sequence <= *latest)
                {
                    return Ok(None);
                }
                stream
                    .latest_references
                    .insert(publication.source, envelope.sequence);
                CapturePayload::References(Box::new(publication))
            }
            ProducerKind::Radio => {
                let radio: RadioEvent = serde_json::from_value(payload)?;
                if !radio.domsg {
                    return Ok(None);
                }
                CapturePayload::Radio(Box::new(radio))
            }
            ProducerKind::State if envelope.producer_id == "kiki_export" => {
                CapturePayload::Telemetry(Box::new(serde_json::from_value(payload)?))
            }
            ProducerKind::State => {
                let chunk: StateChunk = serde_json::from_value(payload)?;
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
                if stream.latest_frame.is_some_and(|latest| first < latest) {
                    return Ok(None);
                }
                if stream.latest_frame == Some(first) {
                    let Some(frame) = stream.frame.as_ref() else {
                        return Ok(None);
                    };
                    if frame.id != id {
                        stream.frame = None;
                        stream.window.incomplete = true;
                        return Ok(None);
                    }
                } else {
                    stream.window.incomplete |= stream.frame.is_some();
                    stream.latest_frame = Some(first);
                    stream.frame = Some(Frame {
                        id: id.to_owned(),
                        first_sequence: first,
                        chunks: StateBuffer::new(),
                    });
                }
                let frame = stream.frame.as_mut().expect("frame established above");
                debug_assert_eq!(frame.first_sequence, first);
                frame.chunks.add_chunk(chunk);
                if !frame.chunks.is_complete() {
                    return Ok(None);
                }
                let state = frame.chunks.extract_state();
                stream.frame = None;
                CapturePayload::State(Box::new(state))
            }
            _ => {
                return Err(DcsError::ProducerField {
                    field: "capture payload kind",
                })
            }
        };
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
