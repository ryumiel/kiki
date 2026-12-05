//! Wire boundary for the Export producer bridge.
//!
//! `contracts/dcs-producer.schema.json` owns the shapes. Parsing validates wire
//! structure and Kiki's observed capture/session association, not original opaque
//! native work-item provenance. Only the challenged owner channel issues
//! registrations; a UDP envelope never creates authority. The Lua client applies
//! ordered controls, deduplication and typed payload/frame admission.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, Write};

use bigdecimal::{BigDecimal, ToPrimitive, Zero};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::DcsError;

mod session;
pub use session::{CapturePayload, ProducerEvent, ProducerSession};

pub const MAX_FRAME_BYTES: usize = 65_536;
pub const MAX_QUEUE_BYTES: usize = 256 * 1024;
pub const MAX_REGISTRATIONS: usize = 64;
pub const MAX_SEQUENCE: u64 = 9_007_199_254_740_991;

// JSON Schema integers include integral decimal/exponent spellings. Decide
// integrality and bounds before any rounding can erase a fraction or sign.
fn safe_integer<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let number = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
    decimal_integer(number.get())
        .ok_or_else(|| serde::de::Error::custom("expected a nonnegative safe integer"))
}

// RawValue owns JSON syntax; BigDecimal owns exact decimal parsing. Kiki only
// applies integer/range policy and bounds potentially expensive rescaling.
fn decimal_integer(token: &str) -> Option<u64> {
    let decimal = match token.parse::<BigDecimal>() {
        Ok(decimal) => decimal,
        Err(_) => {
            // Zero stays zero beyond the library's signed scale range. Let the
            // library parse/test the coefficient rather than parsing digits here.
            let (coefficient, _) = token.split_once(['e', 'E'])?;
            return coefficient
                .parse::<BigDecimal>()
                .ok()?
                .is_zero()
                .then_some(0);
        }
    };
    if decimal.is_zero() {
        return Some(0);
    }
    if decimal.sign() == bigdecimal::num_bigint::Sign::Minus {
        return None;
    }
    // is_integer/to_u64 can construct powers of ten. First bound their scale by
    // the wire-sized coefficient, or at most 15 appended zeroes for small inputs.
    let integer_digits =
        i128::from(decimal.digits()) - i128::from(decimal.fractional_digit_count());
    let max_digits = i128::from(MAX_SEQUENCE.ilog10()) + 1;
    if !(1..=max_digits).contains(&integer_digits) || !decimal.is_integer() {
        return None;
    }
    decimal.to_u64().filter(|value| *value <= MAX_SEQUENCE)
}

fn protocol_integer<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    u8::try_from(safe_integer(deserializer)?).map_err(serde::de::Error::custom)
}

// deserialize_with makes nullable fields required rather than defaulting a
// missing field to None. Missing and explicit null have different wire meaning.
fn nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::deserialize(deserializer)
}

fn present_string<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    String::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerRole {
    Core,
    RadioPanel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnerPhase {
    Active,
    Ended,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProducerKind {
    Lifecycle,
    State,
    Radio,
    References,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerHello {
    #[serde(deserialize_with = "protocol_integer")]
    pub protocol: u8,
    pub role: PeerRole,
    pub challenge: String,
    #[serde(deserialize_with = "nullable")]
    pub producer_id: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub stream_id: Option<String>,
}

impl PeerHello {
    /// A fresh challenge for one new Core connection; never reuse on reconnect.
    pub fn core() -> Self {
        Self {
            protocol: 1,
            role: PeerRole::Core,
            challenge: uuid::Uuid::new_v4().simple().to_string(),
            producer_id: None,
            stream_id: None,
        }
    }

    pub fn validate(&self) -> Result<(), DcsError> {
        protocol(self.protocol)?;
        identifier(&self.challenge, "challenge")?;
        match self.role {
            PeerRole::Core if self.producer_id.is_some() || self.stream_id.is_some() => {
                return field_error("core identity");
            }
            PeerRole::RadioPanel => {
                identifier(
                    self.producer_id.as_deref().unwrap_or_default(),
                    "producer_id",
                )?;
                identifier(self.stream_id.as_deref().unwrap_or_default(), "stream_id")?;
            }
            _ => {}
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registration {
    pub registration_id: String,
    pub producer_id: String,
    pub stream_id: String,
    pub epoch: String,
    #[serde(deserialize_with = "nullable")]
    pub player_epoch: Option<String>,
}

impl Registration {
    fn validate(&self) -> Result<(), DcsError> {
        identifier(&self.registration_id, "registration_id")?;
        identifier(&self.producer_id, "producer_id")?;
        identifier(&self.stream_id, "stream_id")?;
        identifier(&self.epoch, "epoch")?;
        optional_identifier(&self.player_epoch, "player_epoch")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerSnapshot {
    #[serde(deserialize_with = "safe_integer")]
    pub owner_control_sequence: u64,
    #[serde(deserialize_with = "nullable")]
    pub epoch: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub player_epoch: Option<String>,
    pub registrations: Vec<Registration>,
}

impl OwnerSnapshot {
    fn validate(&self) -> Result<(), DcsError> {
        sequence(self.owner_control_sequence, "owner_control_sequence")?;
        optional_identifier(&self.epoch, "epoch")?;
        optional_identifier(&self.player_epoch, "player_epoch")?;
        if self.registrations.len() > MAX_REGISTRATIONS {
            return field_error("registrations");
        }
        if self.epoch.is_none() && (self.player_epoch.is_some() || !self.registrations.is_empty()) {
            return field_error("snapshot association");
        }
        let mut ids = HashSet::new();
        let mut streams = HashSet::new();
        for registration in &self.registrations {
            registration.validate()?;
            if Some(&registration.epoch) != self.epoch.as_ref()
                || (registration.player_epoch.is_some()
                    && registration.player_epoch != self.player_epoch)
                || !ids.insert(&registration.registration_id)
                || !streams.insert((&registration.producer_id, &registration.stream_id))
            {
                return field_error("snapshot registration");
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PeerWelcome {
    #[serde(deserialize_with = "protocol_integer")]
    pub protocol: u8,
    pub challenge: String,
    pub registration_id: String,
    pub phase: OwnerPhase,
    #[serde(deserialize_with = "nullable")]
    pub epoch: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub player_epoch: Option<String>,
    #[serde(deserialize_with = "safe_integer")]
    pub lifecycle_sequence: u64,
    #[serde(deserialize_with = "nullable")]
    pub owner_snapshot: Option<OwnerSnapshot>,
}

impl PeerWelcome {
    pub fn validate(&self) -> Result<(), DcsError> {
        protocol(self.protocol)?;
        identifier(&self.challenge, "challenge")?;
        identifier(&self.registration_id, "registration_id")?;
        optional_identifier(&self.epoch, "epoch")?;
        optional_identifier(&self.player_epoch, "player_epoch")?;
        sequence(self.lifecycle_sequence, "lifecycle_sequence")?;
        if (self.phase == OwnerPhase::Active && self.epoch.is_none())
            || (self.phase == OwnerPhase::Unknown && self.epoch.is_some())
            || (self.phase != OwnerPhase::Active && self.player_epoch.is_some())
        {
            return field_error("welcome phase association");
        }
        if self.epoch.is_none() && self.player_epoch.is_some() {
            return field_error("welcome association");
        }
        if let Some(snapshot) = &self.owner_snapshot {
            snapshot.validate()?;
            if snapshot.epoch != self.epoch || snapshot.player_epoch != self.player_epoch {
                return field_error("welcome snapshot association");
            }
        }
        Ok(())
    }

    pub fn validate_for(&self, hello: &PeerHello) -> Result<(), DcsError> {
        hello.validate()?;
        self.validate()?;
        if self.challenge != hello.challenge {
            return field_error("challenge");
        }
        if self.owner_snapshot.is_some() != (hello.role == PeerRole::Core) {
            return Err(DcsError::HandshakeRoleMismatch);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "WireEnvelope")]
pub struct ProducerEnvelope {
    #[serde(deserialize_with = "protocol_integer")]
    pub protocol: u8,
    pub producer_id: String,
    #[serde(deserialize_with = "nullable")]
    pub epoch: Option<String>,
    pub stream_id: String,
    #[serde(deserialize_with = "safe_integer")]
    pub sequence: u64,
    #[serde(deserialize_with = "nullable")]
    pub player_epoch: Option<String>,
    #[serde(deserialize_with = "nullable")]
    pub frame_id: Option<String>,
    pub kind: ProducerKind,
    pub payload: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_time: Option<kiki_core::world_model_types::GameTime>,
    #[serde(
        default,
        deserialize_with = "present_string",
        skip_serializing_if = "Option::is_none"
    )]
    pub registration_id: Option<String>,
}

// Preserve lifecycle counters before converting payloads into generic Values.
// Other payload numbers keep the existing serde_json decoding behavior.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireEnvelope {
    #[serde(deserialize_with = "protocol_integer")]
    protocol: u8,
    producer_id: String,
    #[serde(deserialize_with = "nullable")]
    epoch: Option<String>,
    stream_id: String,
    #[serde(deserialize_with = "safe_integer")]
    sequence: u64,
    #[serde(deserialize_with = "nullable")]
    player_epoch: Option<String>,
    #[serde(deserialize_with = "nullable")]
    frame_id: Option<String>,
    kind: ProducerKind,
    payload: Box<serde_json::value::RawValue>,
    #[serde(default, deserialize_with = "present_game_time")]
    game_time: Option<kiki_core::world_model_types::GameTime>,
    #[serde(default, deserialize_with = "present_string")]
    registration_id: Option<String>,
}

fn present_game_time<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<kiki_core::world_model_types::GameTime>, D::Error> {
    Deserialize::deserialize(d).map(Some)
}

// Validate this newly introduced payload counter before generic JSON decoding
// can round away an invalid fractional spell. Other fields retain their owning
// source codec's validation; this is not another publication shape.
#[derive(Deserialize)]
struct ReferenceCounter {
    #[serde(deserialize_with = "safe_integer")]
    omitted_count: u64,
}

#[derive(Deserialize)]
struct ReferenceHeader {
    source: String,
}

#[derive(Deserialize)]
struct PlanIndex(#[serde(deserialize_with = "safe_integer")] u64);

#[derive(Deserialize)]
struct PlanRawProvenance {
    index: Option<PlanIndex>,
}

#[derive(Deserialize)]
struct PlanRawSlot {
    provenance: PlanRawProvenance,
}

#[derive(Deserialize)]
struct PlanRawIndices {
    slots: Vec<PlanRawSlot>,
}

impl TryFrom<WireEnvelope> for ProducerEnvelope {
    type Error = serde_json::Error;

    fn try_from(wire: WireEnvelope) -> Result<Self, Self::Error> {
        let payload = if wire.kind == ProducerKind::Lifecycle {
            let lifecycle: LifecyclePayload = serde_json::from_str(wire.payload.get())?;
            serde_json::from_value(serde_json::to_value(lifecycle)?)?
        } else if wire.kind == ProducerKind::References {
            let mut payload: Map<String, Value> = serde_json::from_str(wire.payload.get())?;
            let header: ReferenceHeader = serde_json::from_str(wire.payload.get())?;
            if header.source == "f14_mission_plan" {
                let indices: PlanRawIndices = serde_json::from_str(wire.payload.get())?;
                if let Some(slots) = payload.get_mut("slots").and_then(Value::as_array_mut) {
                    for (slot, raw) in slots.iter_mut().zip(indices.slots) {
                        if let Some(index) = raw.provenance.index {
                            slot["provenance"]["index"] = index.0.into();
                        }
                    }
                }
            } else {
                let counter: ReferenceCounter = serde_json::from_str(wire.payload.get())?;
                payload.insert("omitted_count".into(), counter.omitted_count.into());
            }
            payload
        } else {
            serde_json::from_str(wire.payload.get())?
        };
        Ok(Self {
            protocol: wire.protocol,
            producer_id: wire.producer_id,
            epoch: wire.epoch,
            stream_id: wire.stream_id,
            sequence: wire.sequence,
            player_epoch: wire.player_epoch,
            frame_id: wire.frame_id,
            game_time: wire.game_time,
            kind: wire.kind,
            payload,
            registration_id: wire.registration_id,
        })
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LifecyclePayload {
    phase: LifecyclePhase,
    #[serde(deserialize_with = "safe_integer")]
    lifecycle_sequence: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum LifecyclePhase {
    Active,
    Ended,
}

impl ProducerEnvelope {
    pub fn validate(&self) -> Result<(), DcsError> {
        protocol(self.protocol)?;
        identifier(&self.producer_id, "producer_id")?;
        identifier(&self.stream_id, "stream_id")?;
        sequence(self.sequence, "sequence")?;
        optional_identifier(&self.epoch, "epoch")?;
        optional_identifier(&self.player_epoch, "player_epoch")?;
        optional_identifier(&self.frame_id, "frame_id")?;
        optional_identifier(&self.registration_id, "registration_id")?;
        if self.epoch.is_none() && self.player_epoch.is_some() {
            return field_error("envelope association");
        }
        match self.kind {
            ProducerKind::State if self.frame_id.is_none() => return field_error("frame_id"),
            ProducerKind::Radio | ProducerKind::Lifecycle if self.frame_id.is_some() => {
                return field_error("frame_id");
            }
            _ => {}
        }
        if self.kind == ProducerKind::Lifecycle {
            let lifecycle: LifecyclePayload =
                serde_json::from_value(Value::Object(self.payload.clone()))?;
            let _phase = lifecycle.phase;
            sequence(lifecycle.lifecycle_sequence, "lifecycle_sequence")?;
        }
        if self.kind == ProducerKind::References {
            use kiki_core::navigation::{ReferencePublication, ReferenceSource};
            if self.payload.get("source").and_then(Value::as_str) == Some("f14_mission_plan") {
                if self.frame_id.is_some()
                    || self.player_epoch.is_none()
                    || self.producer_id != "kiki_panel_state"
                    || kiki_core::f14_navigation::F14MissionPlan::decode(Value::Object(
                        self.payload.clone(),
                    ))
                    .is_none()
                {
                    return field_error("F-14 mission plan association");
                }
                return Ok(());
            }
            let publication = ReferencePublication::decode(Value::Object(self.payload.clone()))
                .ok_or(DcsError::ProducerField {
                    field: "reference publication",
                })?;
            let source_matches = match publication.source {
                ReferenceSource::OwnshipRoute => self.producer_id == "kiki_export",
                _ => self.producer_id == "kiki_panel_state",
            };
            if self.frame_id.is_some() || self.player_epoch.is_none() || !source_matches {
                return field_error("reference source association");
            }
        }
        // Kind-specific telemetry/radio/reference parsers must validate payload
        // contents before publication. An object is not a validated observation.
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OwnerChange {
    RegistrationIssued {
        registration: Registration,
    },
    RegistrationRevoked {
        registration: Registration,
    },
    PlayerBindingChanged {
        epoch: String,
        #[serde(deserialize_with = "nullable")]
        player_epoch: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OwnerUpdate {
    #[serde(deserialize_with = "protocol_integer")]
    pub protocol: u8,
    #[serde(deserialize_with = "safe_integer")]
    pub owner_control_sequence: u64,
    pub update: OwnerChange,
}

impl OwnerUpdate {
    fn validate(&self) -> Result<(), DcsError> {
        protocol(self.protocol)?;
        sequence(self.owner_control_sequence, "owner_control_sequence")?;
        match &self.update {
            OwnerChange::RegistrationIssued { registration }
            | OwnerChange::RegistrationRevoked { registration } => registration.validate(),
            OwnerChange::PlayerBindingChanged {
                epoch,
                player_epoch,
            } => {
                identifier(epoch, "epoch")?;
                optional_identifier(player_epoch, "player_epoch")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub enum BridgeMessage {
    Hello(PeerHello),
    Welcome(PeerWelcome),
    Envelope(ProducerEnvelope),
    Update(OwnerUpdate),
}

impl<'de> Deserialize<'de> for BridgeMessage {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // An untagged derive buffers numbers through serde's generic Content,
        // losing their wire spelling before the safe-integer codec sees them.
        let raw = Box::<serde_json::value::RawValue>::deserialize(deserializer)?;
        let body = raw.get();
        if let Ok(message) = serde_json::from_str::<PeerHello>(body) {
            return Ok(Self::Hello(message));
        }
        if let Ok(message) = serde_json::from_str::<PeerWelcome>(body) {
            return Ok(Self::Welcome(message));
        }
        if let Ok(message) = serde_json::from_str::<ProducerEnvelope>(body) {
            return Ok(Self::Envelope(message));
        }
        serde_json::from_str::<OwnerUpdate>(body)
            .map(Self::Update)
            .map_err(serde::de::Error::custom)
    }
}

impl BridgeMessage {
    pub fn validate(&self) -> Result<(), DcsError> {
        match self {
            Self::Hello(message) => message.validate(),
            Self::Welcome(message) => message.validate(),
            Self::Envelope(message) => message.validate(),
            Self::Update(message) => message.validate(),
        }
    }
}

fn field_error<T>(field: &'static str) -> Result<T, DcsError> {
    Err(DcsError::ProducerField { field })
}

fn protocol(value: u8) -> Result<(), DcsError> {
    if value != 1 {
        return field_error("protocol");
    }
    Ok(())
}

fn sequence(value: u64, field: &'static str) -> Result<(), DcsError> {
    if value > MAX_SEQUENCE {
        return field_error(field);
    }
    Ok(())
}

fn identifier(value: &str, field: &'static str) -> Result<(), DcsError> {
    if value.is_empty() || value.len() > 128 {
        return field_error(field);
    }
    Ok(())
}

fn optional_identifier(value: &Option<String>, field: &'static str) -> Result<(), DcsError> {
    if let Some(value) = value {
        identifier(value, field)?;
    }
    Ok(())
}

/// Decode one JSON body, excluding its newline delimiter. This performs no
/// authority admission, native-provenance inference or legacy fallback.
pub fn parse_message(body: &[u8]) -> Result<BridgeMessage, DcsError> {
    if body.len() >= MAX_FRAME_BYTES {
        return Err(DcsError::ProducerFrameTooLarge {
            limit: MAX_FRAME_BYTES,
        });
    }
    let message: BridgeMessage = serde_json::from_slice(body)?;
    message.validate()?;
    Ok(message)
}

#[derive(Default)]
struct FrameWriter {
    bytes: Vec<u8>,
    overflow: bool,
}

impl Write for FrameWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.bytes.len() + bytes.len() >= MAX_FRAME_BYTES {
            self.overflow = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "producer frame too large",
            ));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub fn encode_frame(message: &BridgeMessage) -> Result<Vec<u8>, DcsError> {
    message.validate()?;
    encode_json_frame(message)
}

/// Bounded serialization for compatibility messages on the same TCP transport.
/// This checks wire size only; it does not confer producer protocol semantics.
pub fn encode_json_frame(message: &impl Serialize) -> Result<Vec<u8>, DcsError> {
    let mut writer = FrameWriter::default();
    let result = serde_json::to_writer(&mut writer, message);
    if writer.overflow {
        return Err(DcsError::ProducerFrameTooLarge {
            limit: MAX_FRAME_BYTES,
        });
    }
    result?;
    writer.bytes.push(b'\n');
    Ok(writer.bytes)
}

/// Incremental bounded framing. Consume one frame at a time, leaving the rest
/// in the caller's slice. No unbounded list of received frames is accumulated.
#[derive(Default)]
pub struct FrameDecoder {
    partial: Vec<u8>,
    invalid: bool,
}

impl FrameDecoder {
    pub fn next_frame(&mut self, input: &mut &[u8]) -> Result<Option<BridgeMessage>, DcsError> {
        let Some(body) = self.next_body(input)? else {
            return Ok(None);
        };
        match parse_message(&body) {
            Ok(message) => Ok(Some(message)),
            Err(error) => {
                self.invalidate();
                Err(error)
            }
        }
    }

    /// Extract bounded wire bytes for a legacy-compatible transport. The caller
    /// must close the peer on invalid UTF-8/JSON or semantic parsing errors.
    /// This method supplies framing only, never a validated bridge message.
    pub fn next_body(&mut self, input: &mut &[u8]) -> Result<Option<Vec<u8>>, DcsError> {
        if self.invalid {
            return Err(DcsError::ProducerPeerInvalid);
        }
        let newline = input.iter().position(|byte| *byte == b'\n');
        let count = newline.unwrap_or(input.len());
        if self.partial.len() + count >= MAX_FRAME_BYTES {
            self.invalidate();
            return Err(DcsError::ProducerFrameTooLarge {
                limit: MAX_FRAME_BYTES,
            });
        }
        self.partial.extend_from_slice(&input[..count]);
        if newline.is_none() {
            *input = &[];
            return Ok(None);
        }
        *input = &input[count + 1..];
        Ok(Some(std::mem::take(&mut self.partial)))
    }

    pub fn finish(&mut self) -> Result<(), DcsError> {
        if self.invalid {
            return Err(DcsError::ProducerPeerInvalid);
        }
        if !self.partial.is_empty() {
            self.invalidate();
            return Err(DcsError::ProducerIncompleteFrame);
        }
        Ok(())
    }

    fn invalidate(&mut self) {
        self.invalid = true;
        self.partial.clear();
    }
}

/// Per-peer unsent wire bytes, including delimiters and partially sent frames.
/// Overflow permanently invalidates this queue; reconnect needs a new peer.
#[derive(Default)]
pub struct PeerQueue {
    frames: VecDeque<Vec<u8>>,
    offset: usize,
    pending_bytes: usize,
    invalid: bool,
}

impl PeerQueue {
    pub fn push(&mut self, message: &BridgeMessage) -> Result<(), DcsError> {
        if self.invalid {
            return Err(DcsError::ProducerPeerInvalid);
        }
        if let Err(error) = message.validate() {
            self.invalidate();
            return Err(error);
        }
        self.push_value(message)
    }

    pub(crate) fn push_value(&mut self, message: &impl Serialize) -> Result<(), DcsError> {
        if self.invalid {
            return Err(DcsError::ProducerPeerInvalid);
        }
        let frame = match encode_json_frame(message) {
            Ok(frame) => frame,
            Err(error) => {
                self.invalidate();
                return Err(error);
            }
        };
        if self.pending_bytes + frame.len() > MAX_QUEUE_BYTES {
            self.invalidate();
            return Err(DcsError::ProducerQueueFull {
                limit: MAX_QUEUE_BYTES,
            });
        }
        self.pending_bytes += frame.len();
        self.frames.push_back(frame);
        Ok(())
    }

    pub fn front(&self) -> Option<&[u8]> {
        self.frames.front().map(|frame| &frame[self.offset..])
    }

    /// Advance only bytes actually written; a timeout may advance zero bytes.
    pub fn advance(&mut self, written: usize) -> Result<(), DcsError> {
        if self.invalid {
            return Err(DcsError::ProducerPeerInvalid);
        }
        let remaining = self.front().map_or(0, <[u8]>::len);
        if written > remaining {
            return field_error("written bytes");
        }
        self.pending_bytes -= written;
        self.offset += written;
        if !self.frames.is_empty() && written == remaining {
            self.frames.pop_front();
            self.offset = 0;
        }
        Ok(())
    }

    pub fn pending_bytes(&self) -> usize {
        self.pending_bytes
    }

    pub(crate) fn invalidate(&mut self) {
        self.invalid = true;
        self.frames.clear();
        self.pending_bytes = 0;
        self.offset = 0;
    }

    pub(crate) fn is_invalid(&self) -> bool {
        self.invalid
    }
}

/// Registration authority copied only from a challenged Core-peer owner channel.
/// This is protocol admission, not the Core context reducer or native proof.
pub struct OwnerAuthority {
    epoch: Option<String>,
    player_epoch: Option<String>,
    phase: OwnerPhase,
    control_sequence: u64,
    lifecycle_sequence: u64,
    registrations: HashMap<String, Registration>,
    invalid: bool,
}

/// One handshake attempt per Core connection. Success or failure consumes the
/// challenge; a reconnect must construct a new handshake rather than replay it.
pub struct OwnerHandshake {
    hello: PeerHello,
    consumed: bool,
}

impl Default for OwnerHandshake {
    fn default() -> Self {
        Self::new()
    }
}

impl OwnerHandshake {
    pub fn new() -> Self {
        Self {
            hello: PeerHello::core(),
            consumed: false,
        }
    }

    pub fn hello(&self) -> &PeerHello {
        &self.hello
    }

    pub fn accept(&mut self, welcome: &PeerWelcome) -> Result<OwnerAuthority, DcsError> {
        if self.consumed {
            return Err(DcsError::ProducerPeerInvalid);
        }
        self.consumed = true;
        OwnerAuthority::from_welcome(&self.hello, welcome)
    }
}

impl OwnerAuthority {
    fn from_welcome(hello: &PeerHello, welcome: &PeerWelcome) -> Result<Self, DcsError> {
        welcome.validate_for(hello)?;
        if hello.role != PeerRole::Core {
            return Err(DcsError::HandshakeRoleMismatch);
        }
        let snapshot = welcome
            .owner_snapshot
            .as_ref()
            .ok_or(DcsError::HandshakeRoleMismatch)?;
        if welcome.phase != OwnerPhase::Active && !snapshot.registrations.is_empty() {
            return field_error("inactive registrations");
        }
        Ok(Self {
            epoch: snapshot.epoch.clone(),
            player_epoch: snapshot.player_epoch.clone(),
            phase: welcome.phase,
            control_sequence: snapshot.owner_control_sequence,
            lifecycle_sequence: welcome.lifecycle_sequence,
            registrations: snapshot
                .registrations
                .iter()
                .cloned()
                .map(|registration| (registration.registration_id.clone(), registration))
                .collect(),
            invalid: false,
        })
    }

    pub fn observe_lifecycle(&mut self, envelope: &ProducerEnvelope) -> Result<bool, DcsError> {
        envelope.validate()?;
        if envelope.kind != ProducerKind::Lifecycle
            || envelope.producer_id != "kiki_export"
            || self.registration_for(envelope)?.is_none()
        {
            return Ok(false);
        }
        let payload: LifecyclePayload =
            serde_json::from_value(Value::Object(envelope.payload.clone()))?;
        if payload.lifecycle_sequence <= self.lifecycle_sequence {
            return Ok(false);
        }
        self.lifecycle_sequence = payload.lifecycle_sequence;
        if matches!(payload.phase, LifecyclePhase::Ended) {
            self.phase = OwnerPhase::Ended;
            self.player_epoch = None;
            self.registrations.clear();
        }
        Ok(true)
    }

    pub fn apply(&mut self, update: &OwnerUpdate) -> Result<(), DcsError> {
        if self.invalid {
            return Err(DcsError::ProducerPeerInvalid);
        }
        if let Err(error) = self.apply_inner(update) {
            self.invalidate();
            return Err(error);
        }
        Ok(())
    }

    fn apply_inner(&mut self, update: &OwnerUpdate) -> Result<(), DcsError> {
        update.validate()?;
        let expected = self
            .control_sequence
            .checked_add(1)
            .filter(|sequence| *sequence <= MAX_SEQUENCE)
            .ok_or(DcsError::ProducerField {
                field: "owner_control_sequence",
            })?;
        if update.owner_control_sequence != expected {
            return Err(DcsError::ProducerControlGap {
                expected,
                received: update.owner_control_sequence,
            });
        }
        match &update.update {
            OwnerChange::RegistrationIssued { registration } => {
                if self.phase != OwnerPhase::Active
                    || Some(&registration.epoch) != self.epoch.as_ref()
                    || (registration.player_epoch.is_some()
                        && registration.player_epoch != self.player_epoch)
                    || self.registrations.len() >= MAX_REGISTRATIONS
                    || self
                        .registrations
                        .contains_key(&registration.registration_id)
                    || self.registrations.values().any(|old| {
                        old.producer_id == registration.producer_id
                            && old.stream_id == registration.stream_id
                    })
                {
                    return field_error("registration issuance");
                }
                self.registrations
                    .insert(registration.registration_id.clone(), registration.clone());
            }
            OwnerChange::RegistrationRevoked { registration } => {
                if self.registrations.get(&registration.registration_id) != Some(registration) {
                    return field_error("registration revocation");
                }
                self.registrations.remove(&registration.registration_id);
            }
            OwnerChange::PlayerBindingChanged {
                epoch,
                player_epoch,
            } => {
                if Some(epoch) != self.epoch.as_ref()
                    || self
                        .registrations
                        .values()
                        .any(|registration| registration.player_epoch.is_some())
                {
                    return field_error("player binding order");
                }
                self.player_epoch = player_epoch.clone();
            }
        }
        self.control_sequence = update.owner_control_sequence;
        Ok(())
    }

    /// A matching issued tuple is necessary, never proof of native provenance.
    /// Missing/revoked tuples remain unknown and cannot recreate registration.
    pub fn registration_for(
        &self,
        envelope: &ProducerEnvelope,
    ) -> Result<Option<&Registration>, DcsError> {
        if self.invalid {
            return Err(DcsError::ProducerPeerInvalid);
        }
        envelope.validate()?;
        if self.phase != OwnerPhase::Active {
            return Ok(None);
        }
        let Some(id) = &envelope.registration_id else {
            return Ok(None);
        };
        Ok(self.registrations.get(id).filter(|registration| {
            Some(&registration.epoch) == self.epoch.as_ref()
                && envelope.epoch.as_ref() == Some(&registration.epoch)
                && envelope.player_epoch == registration.player_epoch
                && (registration.player_epoch.is_none()
                    || registration.player_epoch == self.player_epoch)
                && envelope.producer_id == registration.producer_id
                && envelope.stream_id == registration.stream_id
        }))
    }

    /// Call on owner-channel loss, malformed control or stale source health.
    pub fn invalidate(&mut self) {
        self.invalid = true;
        self.registrations.clear();
        self.epoch = None;
        self.player_epoch = None;
        self.phase = OwnerPhase::Unknown;
    }
}
