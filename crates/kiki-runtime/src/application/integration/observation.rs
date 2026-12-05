//! Passive product projections for the Integration administration listener.
use crate::{application::DesktopApplication, audio::AudioSource, wiring::RuntimeWiring};
use crate::{
    event_bus::{RuntimeEvent, RuntimeEventBus},
    runtime::TranscriptEvent,
    ux_events::UxEventSink,
};
use kiki_api::integration_admin::{AdminError, DomainReply, ProjectionOwner, Request};
use kiki_core::transcript::radio::{RadioQuery, RadioScope};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::sync::watch;

pub(crate) const DOMAIN: &str = "dcs_observation";
const MAX_STATE_BYTES: usize = 512 * 1024;

#[derive(Default)]
pub(crate) struct Activity {
    dirty: watch::Sender<()>,
    actions: Mutex<VecDeque<Value>>,
    voice: Mutex<VecDeque<Value>>,
    transcript: Mutex<TranscriptProjection>,
}

struct Sink {
    activity: Arc<Activity>,
    downstream: Arc<dyn UxEventSink>,
}

impl UxEventSink for Sink {
    fn emit_ux_event(&self, channel: &str, payload: Value) {
        let destination = match channel {
            "action-outcome" => Some(&self.activity.actions),
            "voice-session" => Some(&self.activity.voice),
            _ => None,
        };
        if let Some(destination) = destination {
            retain(destination, &payload);
            self.activity.dirty.send_replace(());
        }
        self.downstream.emit_ux_event(channel, payload);
    }

    fn emit_overlay(&self, message: &str, duration_ms: Option<u64>) {
        self.downstream.emit_overlay(message, duration_ms);
    }
}

struct Bus {
    activity: Arc<Activity>,
    downstream: Arc<dyn RuntimeEventBus>,
}

impl RuntimeEventBus for Bus {
    fn on_event(&self, event: RuntimeEvent<'_>) {
        if let RuntimeEvent::TranscriptEvent(entry) = &event {
            self.activity.transcript.lock().record(entry);
        }
        self.activity.dirty.send_replace(());
        self.downstream.on_event(event);
    }
}

const TRANSCRIPT_ENTRIES: usize = 24;
const TRANSCRIPT_MESSAGE_BYTES: usize = 4096;
const TRANSCRIPT_SPEAKER_BYTES: usize = 256;

#[derive(Default, serde::Serialize)]
#[serde(transparent)]
struct TranscriptProjection(VecDeque<TranscriptMessage>);

#[derive(serde::Serialize)]
struct TranscriptMessage {
    #[serde(flatten)]
    entry: TranscriptEvent,
    #[serde(skip)]
    truncated: bool,
    #[serde(skip)]
    text_budget: usize,
    #[serde(skip)]
    encoded_text_bytes: usize,
}

impl TranscriptMessage {
    fn append(&mut self, text: &str) {
        if self.truncated {
            return;
        }
        for ch in text.chars() {
            let bytes = encoded_char_bytes(ch);
            if self.encoded_text_bytes + bytes > self.text_budget {
                while self.encoded_text_bytes + '…'.len_utf8() > self.text_budget {
                    let removed = self
                        .entry
                        .text
                        .pop()
                        .expect("text exceeds remaining budget");
                    self.encoded_text_bytes -= encoded_char_bytes(removed);
                }
                self.entry.text.push('…');
                self.truncated = true;
                break;
            }
            self.entry.text.push(ch);
            self.encoded_text_bytes += bytes;
        }
    }
}

// Match serde_json's escaping so even control-heavy text stays within the
// original per-entry wire budget.
fn encoded_char_bytes(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\u{8}' | '\u{c}' | '\n' | '\r' | '\t' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}

impl TranscriptProjection {
    fn record(&mut self, event: &TranscriptEvent) {
        if event
            .speaker
            .as_ref()
            .is_some_and(|speaker| speaker.len() > TRANSCRIPT_SPEAKER_BYTES)
        {
            return;
        }
        let finalized = event.is_final == Some(true);
        if !finalized && event.text.is_empty() {
            return;
        }
        if let Some(message) = self.0.iter_mut().rev().find(|message| {
            message.entry.speaker == event.speaker && message.entry.is_final != Some(true)
        }) {
            if finalized && !event.text.is_empty() {
                message.entry.text.clear();
                message.truncated = false;
                message.encoded_text_bytes = 0;
            }
            message.append(&event.text);
            message.entry.timestamp = event.timestamp;
            message.entry.is_final = event.is_final;
        } else if !event.text.is_empty() {
            if self.0.len() == TRANSCRIPT_ENTRIES {
                let oldest_final = self
                    .0
                    .iter()
                    .position(|message| message.entry.is_final == Some(true));
                self.0.remove(oldest_final.unwrap_or(0));
            }
            let speaker_bytes = serde_json::to_vec(&event.speaker)
                .expect("speaker is serializable")
                .len();
            // Reserve the field names, quotes and maximum-width timestamp.
            let text_budget = TRANSCRIPT_MESSAGE_BYTES - speaker_bytes - 96;
            let mut message = TranscriptMessage {
                entry: TranscriptEvent {
                    text: String::new(),
                    speaker: event.speaker.clone(),
                    timestamp: event.timestamp,
                    is_final: event.is_final,
                },
                truncated: false,
                text_budget,
                encoded_text_bytes: 0,
            };
            message.append(&event.text);
            self.0.push_back(message);
        }
    }
}

fn retain(buffer: &Mutex<VecDeque<Value>>, payload: &Value) {
    if serde_json::to_vec(payload).is_ok_and(|bytes| bytes.len() <= 4096) {
        let mut buffer = buffer.lock();
        if buffer.len() == 24 {
            buffer.pop_front();
        }
        buffer.push_back(payload.clone());
    }
}

impl Activity {
    pub(crate) fn adapters(
        self: &Arc<Self>,
        sink: Arc<dyn UxEventSink>,
        bus: Arc<dyn RuntimeEventBus>,
    ) -> (Arc<dyn UxEventSink>, Arc<dyn RuntimeEventBus>) {
        (
            Arc::new(Sink {
                activity: self.clone(),
                downstream: sink,
            }),
            Arc::new(Bus {
                activity: self.clone(),
                downstream: bus,
            }),
        )
    }
}

fn object(value: Value) -> serde_json::Map<String, Value> {
    match value {
        Value::Object(fields) => fields,
        _ => unreachable!("observation payloads are objects"),
    }
}

pub(crate) fn publish_unavailable(owner: &ProjectionOwner) -> Result<(), AdminError> {
    owner.publish(DOMAIN, None, object(json!({"runtime_ready": false})))?;
    Ok(())
}

pub(crate) async fn forward(
    application: Arc<DesktopApplication>,
    owner: ProjectionOwner,
    mut shutdown: watch::Receiver<bool>,
) -> Result<(), AdminError> {
    let mut runtime = None;
    let mut updates: Option<watch::Receiver<()>> = None;
    let mut lifecycle = tokio::time::interval(Duration::from_millis(250));
    lifecycle.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut previous = Value::Null;
    let mut receipt_revision = None;
    loop {
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|stop| *stop) => return Ok(()),
            _ = lifecycle.tick() => {}
        }
        let wiring = application.wiring();
        let current = wiring.as_ref().map(|wiring| &wiring.runtime_instance_id);
        let current_receipts = match wiring.as_ref() {
            Some(wiring) => Some(wiring.world_model.read().await.observations.revision()),
            None => None,
        };
        if runtime.as_ref() != current {
            runtime = current.cloned();
            updates = wiring
                .as_ref()
                .map(|wiring| wiring.observation.dirty.subscribe());
            previous = Value::Null;
            if wiring.is_none() {
                publish_unavailable(&owner)?;
            }
        } else if receipt_revision == current_receipts
            && !updates
                .as_ref()
                .is_some_and(|watch| watch.has_changed().unwrap_or(false))
        {
            continue;
        }
        receipt_revision = current_receipts;
        if let Some(wiring) = wiring {
            if let Some(updates) = &mut updates {
                updates.borrow_and_update();
            }
            let value = snapshot(&wiring).await?;
            if application
                .wiring()
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, &wiring))
                && value != previous
            {
                owner.publish(DOMAIN, runtime.clone(), object(value.clone()))?;
                previous = value;
            }
        }
    }
}

async fn snapshot(wiring: &RuntimeWiring) -> Result<Value, AdminError> {
    let mut audio = AudioSource::health_snapshot(wiring.audio_capture.as_ref());
    {
        let mixer = wiring.audio_mixer.lock();
        audio.mixer_error_flag = mixer.has_mixer_error();
        audio.mixer_last_error = mixer.mixer_last_error();
    }
    let world = wiring.world_model.read().await;
    let unified = kiki_api::build_unified_state_typed(
        &world,
        wiring.rio_connected.load(Ordering::Acquire),
        Some(audio),
    );
    let radio = world
        .context
        .lifecycle
        .mission_id
        .as_deref()
        .map(|mission| world.radio_history.recent_for_mission(mission, 24))
        .unwrap_or_default();
    let recent_radio = serde_json::to_value(radio).map_err(|_| AdminError::InvalidFrame)?;
    let observations = world.observations.current();
    let validation = world.validation_context();
    drop(world);
    let capabilities = wiring
        .core_runtime
        .read()
        .await
        .resolve_capabilities(&validation, None);
    let mut value = json!({
        "runtime_ready": true,
        "mission_id": unified.context.binding.mission_id,
        "core_instance_id": unified.context.binding.core_instance_id,
        "status": unified.status,
        "observations": observations,
        "flight": unified.snapshot,
        "comms": unified.comms,
        "audio": unified.audio,
        "processes": wiring.process_manager.get_status(),
        "ptt": {"active_channel": wiring.ptt_handler.get_state().active_channel},
        "recent_radio": recent_radio,
        "capabilities": capabilities,
        "actions": wiring.observation.actions.lock().clone(),
        "voice": wiring.observation.voice.lock().clone(),
        "transcript": &*wiring.observation.transcript.lock(),
        "telemetry": unified,
    });
    let size = |value: &Value| serde_json::to_vec(value).map(|data| data.len());
    if size(&value).map_err(|_| AdminError::InvalidFrame)? > MAX_STATE_BYTES {
        value["telemetry"] = Value::Null;
    }
    if size(&value).map_err(|_| AdminError::InvalidFrame)? > MAX_STATE_BYTES {
        return Ok(json!({"runtime_ready": true, "state_unavailable": true}));
    }
    Ok(value)
}

pub(crate) async fn history(
    application: Option<Arc<DesktopApplication>>,
    request: &Request,
) -> Result<DomainReply, AdminError> {
    let payload = request.value();
    let source = payload["source"].as_str().ok_or(AdminError::InvalidFrame)?;
    if !matches!(source, "radio" | "transcript" | "actions") {
        return Err(AdminError::Rejected("unsupported".into()));
    }
    let Some((application, wiring)) = application
        .and_then(|application| application.wiring().map(|wiring| (application, wiring)))
    else {
        return Ok(history_reply("unavailable", vec![], None, None));
    };
    if source == "transcript" {
        return Ok(history_reply("unavailable", vec![], None, None));
    }
    if payload["cursor"].is_string() {
        return Err(AdminError::Rejected("invalid_request".into()));
    }
    let limit = payload["limit"].as_u64().ok_or(AdminError::InvalidFrame)? as usize;
    if source == "actions" {
        let reader = wiring.core_runtime.read().await.current_session_reader();
        let core = wiring.runtime_instance_id.clone();
        let reply = tokio::task::spawn_blocking(move || action_history(reader, &core, limit))
            .await
            .map_err(|_| AdminError::Unavailable)?;
        return Ok(if is_current(&application, &wiring) {
            reply
        } else {
            history_reply("unavailable", vec![], None, None)
        });
    }

    let mut world = wiring.world_model.write().await;
    let context = world.context_snapshot();
    if context.binding.mission_id.is_none() || !world.context.observation_is_current() {
        return Ok(history_reply("unavailable", vec![], None, None));
    }
    let query = RadioQuery {
        kind: "radio".into(),
        scope: RadioScope::Current { current: true },
        sender_id: None,
        receiver_id: None,
        after_sequence: None,
        before_sequence: None,
        cursor: None,
    };
    let now = world.radio_history.now_ms();
    let read = world
        .radio_history
        .history(&context.binding, query, true, now)
        .map_err(|_| AdminError::Unavailable)?;
    let availability = if read.remaining > read.page.records.len().min(limit) {
        "truncated"
    } else {
        "unknown"
    };
    let entries: Vec<_> = read.page.records.into_iter().take(limit).map(|record| {
        json!({"source":context.binding.core_instance_id, "id":record.record_id, "data":record})
    }).collect();
    let from = entries.last().and_then(|entry| entry["id"].as_str());
    let to = entries.first().and_then(|entry| entry["id"].as_str());
    let reply = history_reply(availability, entries.clone(), from, to);
    if !is_current(&application, &wiring) {
        return Ok(history_reply("unavailable", vec![], None, None));
    }
    Ok(reply)
}

fn is_current(application: &DesktopApplication, wiring: &Arc<RuntimeWiring>) -> bool {
    application
        .wiring()
        .as_ref()
        .is_some_and(|current| Arc::ptr_eq(current, wiring))
}

fn action_history(reader: Option<std::fs::File>, core: &str, limit: usize) -> DomainReply {
    let Some((bytes, truncated)) = reader.and_then(|file| read_tail(&file).ok()) else {
        return history_reply("unavailable", vec![], None, None);
    };
    let mut entries = Vec::new();
    let mut ids = std::collections::HashSet::new();
    let mut omitted = truncated;
    for line in bytes
        .rsplit(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
    {
        if line.len() > 4096 {
            omitted = true;
            continue;
        }
        let Ok(entry) = serde_json::from_slice::<Value>(line) else {
            omitted = true;
            continue;
        };
        let Some((id, data)) = correlate_action(&entry) else {
            omitted = true;
            continue;
        };
        if ids.insert(id.clone()) {
            if entries.len() == limit {
                omitted = true;
                break;
            }
            entries.push(json!({"id":id,"source":core,"data":data}));
        }
    }
    history_reply(
        if omitted { "truncated" } else { "unknown" },
        entries,
        None,
        None,
    )
}

fn read_tail(file: &std::fs::File) -> std::io::Result<(Vec<u8>, bool)> {
    // Read through the held session descriptor. Positional IO neither changes
    // the writer offset nor follows a replacement path.
    #[cfg(windows)]
    use std::io::{Read, Seek, SeekFrom};
    #[cfg(unix)]
    use std::os::unix::fs::FileExt;
    let end = file.metadata()?.len();
    let start = end.saturating_sub(128 * 1024);
    let mut bytes = vec![0; (end - start) as usize];
    #[cfg(unix)]
    file.read_exact_at(&mut bytes, start)?;
    #[cfg(windows)]
    {
        let mut reader = file;
        reader.seek(SeekFrom::Start(start))?;
        reader.read_exact(&mut bytes)?;
    }
    let from = if start > 0 {
        bytes
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(bytes.len(), |i| i + 1)
    } else {
        0
    };
    let to = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(from, |i| (i + 1).max(from));
    let truncated = start > 0 || to < bytes.len();
    bytes.truncate(to);
    bytes.drain(..from);
    Ok((bytes, truncated))
}

fn correlate_action(entry: &Value) -> Option<(String, Value)> {
    if entry["kind"] != "ToolExecuted" {
        return None;
    }
    let trace = entry["trace_id"]
        .as_str()
        .filter(|trace| !trace.is_empty())?;
    let intent = entry["intent"]
        .as_str()
        .filter(|intent| !intent.is_empty())?;
    let kind = if entry["outcome"] == "queued" {
        "tool_queued"
    } else if entry["executed"].as_bool()? {
        "tool_completed"
    } else {
        "tool_blocked"
    };
    let id = serde_json::to_string(&(trace, intent, kind)).ok()?;
    if id.len() > 128 {
        return None;
    }
    Some((
        id,
        json!({
            "kind":kind, "trace_id":trace, "intent_id":intent,
            "timestamp_ms":entry["timestamp_ms"], "blocked_reason":entry["blocked_reason"]
        }),
    ))
}

fn history_reply(
    availability: &str,
    entries: Vec<Value>,
    from: Option<&str>,
    to: Option<&str>,
) -> DomainReply {
    DomainReply::new(
        "history_reply",
        object(json!({
            "history": {"availability": availability, "entries": entries, "retained_from": from, "retained_to": to},
            "next_cursor": null
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcript_retains_opening_deltas_and_empty_final_as_one_message() {
        use crate::{event_bus::LoggingEventBus, runtime::TranscriptEvent};
        let activity = Arc::new(Activity::default());
        let bus = Bus {
            activity: activity.clone(),
            downstream: Arc::new(LoggingEventBus),
        };
        let emit = |text: String, is_final, timestamp| {
            bus.on_event(RuntimeEvent::TranscriptEvent(&TranscriptEvent {
                text,
                speaker: Some("Kiki".into()),
                is_final: Some(is_final),
                timestamp,
            }));
        };
        for n in 0..40 {
            emit(format!("{n} "), false, n);
        }
        let expected = (0..40).map(|n| format!("{n} ")).collect::<String>();
        let snapshot = || serde_json::to_value(&*activity.transcript.lock()).unwrap();
        assert_eq!(snapshot()[0]["text"], expected);
        emit(String::new(), true, 40);
        let final_entries = snapshot();
        assert_eq!(final_entries.as_array().unwrap().len(), 1);
        assert_eq!(final_entries[0]["text"], expected);
        assert_eq!(final_entries[0]["is_final"], true);
        assert_eq!(final_entries[0]["timestamp"], 40);
    }

    #[test]
    fn transcript_eviction_keeps_pending_messages_and_caps_text_at_a_character_boundary() {
        let mut transcript = TranscriptProjection::default();
        let event = |speaker: &str, text: &str, finalized| TranscriptEvent {
            text: text.into(),
            speaker: Some(speaker.into()),
            is_final: Some(finalized),
            timestamp: 1,
        };
        transcript.record(&event("Kiki", "Opening ", false));
        for n in 0..TRANSCRIPT_ENTRIES + 1 {
            transcript.record(&event("Pilot", &format!("whole {n}"), true));
        }
        transcript.record(&event("Kiki", "delta", false));
        assert_eq!(transcript.0.len(), TRANSCRIPT_ENTRIES);
        assert_eq!(transcript.0[0].entry.text, "Opening delta");

        let text = "飛".repeat(TRANSCRIPT_MESSAGE_BYTES);
        transcript.record(&event("Kiki", &text, false));
        transcript.record(&event("Kiki", "ignored suffix", false));
        let capped = &transcript.0[0].entry.text;
        assert!(capped.starts_with("Opening delta"));
        assert!(capped.ends_with('…'));
        assert!(capped.len() <= TRANSCRIPT_MESSAGE_BYTES);
        transcript.record(&event("Kiki", "Canonical final", true));
        assert_eq!(transcript.0[0].entry.text, "Canonical final");
        transcript.record(&event(
            "Pilot",
            &"\0".repeat(TRANSCRIPT_MESSAGE_BYTES),
            true,
        ));
        assert!(
            serde_json::to_vec(transcript.0.back().unwrap())
                .unwrap()
                .len()
                <= TRANSCRIPT_MESSAGE_BYTES
        );
    }

    #[test]
    fn correlates_only_persisted_actions_with_a_proven_terminal_identity() {
        let record = json!({
            "kind":"ToolExecuted", "intent":"test.intent", "trace_id":"trace",
            "executed":true, "outcome":"queued", "timestamp_ms":1
        });
        let (id, data) = correlate_action(&record).unwrap();
        assert_eq!(id, r#"["trace","test.intent","tool_queued"]"#);
        assert_eq!(data["kind"], "tool_queued");
        let mut completed = record.clone();
        completed["outcome"] = json!("executed");
        assert_ne!(correlate_action(&completed).unwrap().0, id);
        completed["trace_id"] = Value::Null;
        assert!(correlate_action(&completed).is_none());
    }
}
