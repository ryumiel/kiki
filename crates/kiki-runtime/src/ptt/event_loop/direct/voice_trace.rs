//! Local, opt-in diagnostics for protected voice on Windows Integration.

use std::{
    ffi::OsStr,
    fmt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Instant,
};

use kiki_desktop_contracts::voice_handoff::{VoiceRole, VoiceState};
use serde_json::Value;

const TARGET: &str = "kiki_protected_voice";
static NEXT_CONNECTION: AtomicU64 = AtomicU64::new(1);

pub(super) struct VoiceTrace {
    run: String,
    connection: u64,
    clock: Instant,
    active_operation: Option<String>,
    operation_sequence: u64,
    start: Option<u64>,
    grant: Option<(u64, u64)>,
    commit: Option<PendingCommit>,
    input: Option<Flow>,
    output: Option<Flow>,
    #[cfg(test)]
    receipts: Vec<String>,
}

struct PendingCommit {
    request: u64,
    utterance: u64,
    operation: u64,
    declared: u64,
    frames: u64,
    samples: u64,
}

#[derive(Default)]
struct Flow {
    id: u64,
    frames: u64,
    samples: u64,
}

impl Flow {
    fn count(flow: &mut Option<Self>, id: u64, samples: u64) -> bool {
        let current = flow.get_or_insert_with(|| Self {
            id,
            ..Self::default()
        });
        if current.id != id {
            *current = Self {
                id,
                ..Self::default()
            };
        }
        current.frames = current.frames.saturating_add(1);
        current.samples = current.samples.saturating_add(samples);
        current.frames == 1
    }

    fn for_id(flow: &Option<Self>, id: u64) -> (u64, u64) {
        flow.as_ref()
            .filter(|entry| entry.id == id)
            .map_or((0, 0), |entry| (entry.frames, entry.samples))
    }
}

impl VoiceTrace {
    pub(super) fn from_env() -> Option<Self> {
        Self::new(
            std::env::var_os("KIKI_PROTECTED_VOICE_TRACE").as_deref(),
            std::env::var_os("KIKI_LOG_DIR").as_deref(),
        )
    }

    fn new(run: Option<&OsStr>, directory: Option<&OsStr>) -> Option<Self> {
        let run = run?.to_str()?;
        if run.len() != 8 || !run.bytes().all(lower_hex) || !Path::new(directory?).is_absolute() {
            return None;
        }
        Some(Self {
            run: run.to_owned(),
            connection: NEXT_CONNECTION.fetch_add(1, Ordering::Relaxed),
            clock: Instant::now(),
            active_operation: None,
            operation_sequence: 0,
            start: None,
            grant: None,
            commit: None,
            input: None,
            output: None,
            #[cfg(test)]
            receipts: Vec::new(),
        })
    }

    fn observe_operation(&mut self, operation: Option<&str>) {
        if self.active_operation.as_deref() != operation {
            self.active_operation = operation.map(str::to_owned);
            // A new operation can reuse the same numeric output ID.
            self.output = None;
            if operation.is_some() {
                self.operation_sequence += 1;
            }
        }
    }

    // 0 means no correlation. The raw operation ID never reaches the logger.
    fn operation_number(&self, operation: Option<&str>) -> u64 {
        if operation.is_some() && self.active_operation.as_deref() == operation {
            self.operation_sequence
        } else {
            0
        }
    }

    fn record(&mut self, event: &'static str, fields: fmt::Arguments<'_>) {
        // A separate target permits selecting these metadata receipts without
        // raising verbosity for the actual audio or transport modules.
        log::info!(target: TARGET, "run={} connection={} t_ms={} event={} {}",
            self.run, self.connection, self.clock.elapsed().as_millis(), event, fields);
        #[cfg(test)]
        self.receipts.push(format!("event={event} {fields}"));
    }

    pub(super) fn hello(&mut self, general: bool, shared: bool) {
        self.record("hello", format_args!("general={general} shared={shared}"));
    }

    pub(super) fn role(&mut self, state: VoiceState) {
        let role = match state.role {
            VoiceRole::Owner => "owner",
            VoiceRole::Observer => "observer",
            VoiceRole::Paused => "paused",
        };
        self.record(
            "role",
            format_args!("role={role} revision={}", state.revision),
        );
    }

    pub(super) fn selection(&mut self, accepted: bool) {
        self.record("voice_selection", format_args!("accepted={accepted}"));
    }

    pub(super) fn media_ack(&mut self, frame: &Value, admitted: bool) {
        self.record(
            "media_ready_ack",
            format_args!("result={} admitted={admitted}", result(frame)),
        );
    }

    pub(super) fn idle_capture(&mut self, stage: &'static str, frames: usize, samples: &[i16]) {
        self.record(
            "idle_capture",
            format_args!(
                "stage={stage} frames={frames} samples={} input_present={}",
                samples.len(),
                samples.iter().any(|sample| *sample != 0)
            ),
        );
    }

    pub(super) fn local_start(
        &mut self,
        has_result: bool,
        exact: bool,
        score_passed: bool,
        decision: &'static str,
    ) {
        self.record(
            "local_start",
            format_args!("has_result={has_result} phrase_exact={exact} score_passed={score_passed} decision={decision}"),
        );
    }

    pub(super) fn submitted(&mut self, frame: &Value) {
        let op = self.operation_number(frame["operation_id"].as_str());
        let utterance = frame["utterance_id"].as_u64().unwrap_or(0);
        match frame["type"].as_str() {
            Some("start") => {
                self.start = frame["request_id"].as_u64();
                self.record("start_submitted", format_args!(""));
            }
            Some("utterance_start") => {
                self.grant = frame["request_id"].as_u64().map(|id| (id, utterance));
                self.input = None;
                self.record("input_begin", format_args!("op={op} utterance={utterance}"));
            }
            Some("input_audio") => {
                let samples = samples(frame);
                if Flow::count(&mut self.input, utterance, samples) {
                    self.record(
                        "input_first_frame_submitted",
                        format_args!("op={op} utterance={utterance} samples={samples}"),
                    );
                }
            }
            Some("utterance_end") => {
                let declared = frame["final_samples"].as_u64().unwrap_or(0);
                let (frames, samples) = Flow::for_id(&self.input, utterance);
                // A new PTT can be submitted before Rio replies to this commit.
                // Keep the committed utterance's counters with its request.
                self.commit = frame["request_id"].as_u64().map(|request| PendingCommit {
                    request,
                    utterance,
                    operation: op,
                    declared,
                    frames,
                    samples,
                });
                self.record("input_commit_submitted", format_args!(
                    "op={op} utterance={utterance} sent_frames={frames} sent_samples={samples} final_samples={declared}"
                ));
            }
            Some("playback") if frame["state"] == "complete" => {
                let id = frame["output_id"].as_u64().unwrap_or(0);
                let count = frame["played_samples"].as_u64().unwrap_or(0);
                self.record(
                    "playback_complete_submitted",
                    format_args!("op={op} output={id} samples={count}"),
                );
            }
            _ => {}
        }
    }

    /// Call only after ordinary v3 frame validation and handling.
    pub(super) fn received(&mut self, frame: &Value, active_op: Option<&str>) {
        if active_op.is_some() || frame["type"] == "status" {
            self.observe_operation(active_op);
        }
        let wire_operation = frame["operation_id"].as_str();
        let op = self.operation_number(wire_operation);
        match frame["type"].as_str() {
            Some("status") => {
                let active = self.operation_number(active_op);
                self.record(
                    "status",
                    format_args!(
                        "general={} provider_ready={} op={active}",
                        frame["mode"] == "general",
                        frame["provider"] == "ready"
                    ),
                );
            }
            Some("reply") => {
                let Some(request) = frame["request_id"].as_u64() else {
                    return;
                };
                let result = result(frame);
                if self.start == Some(request) {
                    self.start = None;
                    if result == "ok" && wire_operation.is_some() {
                        self.observe_operation(wire_operation);
                    }
                    let op = self.operation_number(wire_operation);
                    self.record("start_reply", format_args!("result={result} op={op}"));
                } else if let Some((_, utterance)) = self.grant.take_if(|(id, _)| *id == request) {
                    self.record(
                        "input_grant",
                        format_args!("result={result} op={op} utterance={utterance}"),
                    );
                } else if let Some(PendingCommit {
                    utterance,
                    operation: submitted_op,
                    declared,
                    frames,
                    samples,
                    ..
                }) = self.commit.take_if(|commit| commit.request == request)
                {
                    // Rio's successful reply to utterance_end confirms the
                    // declared contiguous sample count, not one ACK per frame.
                    let accepted = result == "ok"
                        && op != 0
                        && op == submitted_op
                        && declared != 0
                        && declared == samples;
                    self.record("input_commit_reply", format_args!(
                        "result={result} op={op} utterance={utterance} sent_frames={frames} sent_samples={samples} commit_confirmed={accepted} accepted_samples={}",
                        if accepted { samples } else { 0 }
                    ));
                }
            }
            Some("output_audio") if op != 0 => {
                let id = frame["output_id"].as_u64().unwrap_or(0);
                let samples = samples(frame);
                if Flow::count(&mut self.output, id, samples) {
                    self.record(
                        "output_first_frame_received",
                        format_args!("op={op} output={id} samples={samples}"),
                    );
                }
            }
            Some("output_done") if op != 0 => {
                let id = frame["output_id"].as_u64().unwrap_or(0);
                let final_samples = frame["final_samples"].as_u64().unwrap_or(0);
                let (frames, samples) = self
                    .output
                    .take_if(|output| output.id == id)
                    .map_or((0, 0), |output| (output.frames, output.samples));
                self.record("output_done", format_args!(
                    "op={op} output={id} received_frames={frames} received_samples={samples} final_samples={final_samples}"
                ));
            }
            Some("output_abort") if op != 0 => {
                let id = frame["output_id"].as_u64().unwrap_or(0);
                let _ = self.output.take_if(|output| output.id == id);
            }
            _ => {}
        }
    }

    pub(super) fn drained(&mut self, op: &str, output: u32, samples: u64, completed: bool) {
        let op = self.operation_number(Some(op));
        self.record(
            "qualified_drain",
            format_args!("op={op} output={output} samples={samples} completed={completed}"),
        );
    }
}

fn lower_hex(byte: u8) -> bool {
    byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)
}

fn result(frame: &Value) -> &'static str {
    match frame["result"].as_str() {
        Some("ok") => "ok",
        Some("busy") => "busy",
        Some("stale") => "stale",
        Some("invalid") => "invalid",
        Some("not_ready") => "not_ready",
        Some("capacity") => "capacity",
        Some("unsupported") => "unsupported",
        _ => "other",
    }
}

fn samples(frame: &Value) -> u64 {
    // Outbound frames are encoded by Attachment. Inbound frames are already
    // validated/decoded by the existing receiver. Count without another decode.
    frame["pcm_base64"].as_str().map_or(0, |data| {
        let padding = data
            .bytes()
            .rev()
            .take(2)
            .take_while(|b| *b == b'=')
            .count();
        ((data.len() / 4 * 3).saturating_sub(padding) / 2) as u64
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trace_requires_explicit_test_tag_and_absolute_log_directory() {
        let absolute = OsStr::new(r"D:\isolated\827-logs");
        let valid = OsStr::new("001122aa");
        assert!(VoiceTrace::new(None, Some(absolute)).is_none());
        assert!(VoiceTrace::new(Some(valid), None).is_none());
        for tag in ["", "1", "127.0.0.1", "SECRET__", "123456789"] {
            assert!(VoiceTrace::new(Some(OsStr::new(tag)), Some(absolute)).is_none());
        }
        assert!(VoiceTrace::new(Some(valid), Some(OsStr::new("relative"))).is_none());
        assert!(VoiceTrace::new(Some(valid), Some(absolute)).is_some());
    }

    #[test]
    fn only_matched_receipts_expose_bounded_metadata() {
        let op = "001122aabbcc001122aabbcc001122aa";
        let mut trace = VoiceTrace::new(
            Some(OsStr::new("001122aa")),
            Some(OsStr::new(r"D:\isolated\logs")),
        )
        .unwrap();
        trace.hello(true, true);
        trace.role(VoiceState {
            role: VoiceRole::Owner,
            revision: 2,
        });
        trace.media_ack(&json!({"result":"ok"}), true);
        trace.submitted(&json!({"type":"start","request_id":3,"prompts":{"text":"SECRET_PROMPT"}}));
        trace.received(
            &json!({"type":"reply","request_id":9,"result":"ok","operation_id":op}),
            None,
        );
        trace.received(
            &json!({"type":"reply","request_id":3,"result":"ok","operation_id":op}),
            None,
        );
        trace.received(
            &json!({"type":"status","mode":"general","provider":"ready"}),
            Some(op),
        );
        trace.submitted(
            &json!({"type":"utterance_start","request_id":4,"operation_id":op,"utterance_id":1}),
        );
        trace.received(
            &json!({"type":"reply","request_id":4,"result":"ok","operation_id":op}),
            Some(op),
        );
        trace.submitted(&json!({"type":"input_audio","utterance_id":1,"pcm_base64":"NBI="}));
        trace.submitted(&json!({"type":"input_audio","utterance_id":1,"pcm_base64":"NBI="}));
        trace.submitted(&json!({"type":"utterance_end","request_id":5,"operation_id":op,"utterance_id":1,"final_samples":2}));
        trace.received(
            &json!({"type":"reply","request_id":5,"operation_id":op,"result":"ok"}),
            Some(op),
        );
        trace.received(
            &json!({"type":"output_audio","operation_id":op,"output_id":2,"pcm_base64":"NBI="}),
            Some(op),
        );
        trace.received(
            &json!({"type":"output_done","output_id":2,"operation_id":op,"final_samples":1}),
            Some(op),
        );
        trace.drained(op, 2, 1, true);
        trace.idle_capture("release", 0, &[0]);
        trace.idle_capture("drained", 1, &[0, 2]);
        trace.local_start(true, true, false, "recognition_rejected");
        trace.submitted(
            &json!({"type":"utterance_start","request_id":6,"operation_id":op,"utterance_id":2}),
        );
        trace.submitted(
            &json!({"type":"input_audio","operation_id":op,"utterance_id":2,"pcm_base64":"NBI="}),
        );
        trace.submitted(&json!({"type":"utterance_end","request_id":7,"operation_id":op,"utterance_id":2,"final_samples":1}));
        trace.received(
            &json!({"type":"reply","request_id":7,"operation_id":"fedcba9876543210fedcba9876543210","result":"ok"}),
            Some(op),
        );
        trace.received(&json!({"type":"status","mode":"SECRET_TRANSCRIPT","provider":"127.0.0.1","reason":"SECRET_TOKEN"}), Some("SECRET_OPERATION"));
        let output = trace.receipts.join("\n");
        assert_eq!(output.matches("event=start_reply").count(), 1);
        assert!(output.contains("event=media_ready_ack result=ok admitted=true"));
        assert!(output.contains("event=role role=owner revision=2"));
        assert!(output.contains("event=start_reply result=ok op=1"));
        assert!(output.contains("event=status general=true provider_ready=true op=1"));
        assert!(output
            .contains("sent_frames=2 sent_samples=2 commit_confirmed=true accepted_samples=2"));
        assert_eq!(
            output.matches("event=input_first_frame_submitted").count(),
            2
        );
        assert_eq!(
            output.matches("event=output_first_frame_received").count(),
            1
        );
        assert!(output.contains("received_frames=1 received_samples=1 final_samples=1"));
        assert!(output.contains("event=qualified_drain op=1 output=2 samples=1 completed=true"));
        assert!(output
            .contains("sent_frames=1 sent_samples=1 commit_confirmed=false accepted_samples=0"));
        assert!(output
            .contains("event=idle_capture stage=release frames=0 samples=1 input_present=false"));
        assert!(output
            .contains("event=idle_capture stage=drained frames=1 samples=2 input_present=true"));
        assert!(output.contains(
            "event=local_start has_result=true phrase_exact=true score_passed=false decision=recognition_rejected"
        ));
        for sensitive in ["SECRET_", "127.0.0.1", "NBI=", op, "fedcba9876543210"] {
            assert!(!output.contains(sensitive));
        }
    }

    #[test]
    fn late_commit_reply_reports_the_committed_utterance_after_a_fresh_press() {
        let op = "001122aabbcc001122aabbcc001122aa";
        let mut trace = VoiceTrace::new(
            Some(OsStr::new("001122aa")),
            Some(OsStr::new(r"D:\isolated\logs")),
        )
        .unwrap();
        trace.received(&json!({"type":"status", "operation_id":op}), Some(op));

        for message in [
            json!({"type":"utterance_start", "request_id":4, "operation_id":op, "utterance_id":1}),
            json!({"type":"input_audio", "operation_id":op, "utterance_id":1, "pcm_base64":"NBI="}),
            json!({"type":"utterance_end", "request_id":5, "operation_id":op, "utterance_id":1, "final_samples":1}),
            json!({"type":"utterance_start", "request_id":6, "operation_id":op, "utterance_id":2}),
        ] {
            trace.submitted(&message);
        }
        trace.received(
            &json!({"type":"reply", "request_id":6, "operation_id":op, "result":"busy"}),
            Some(op),
        );
        trace.received(
            &json!({"type":"reply", "request_id":5, "operation_id":op, "result":"ok"}),
            Some(op),
        );

        let output = trace.receipts.join("\n");
        assert!(output.contains("event=input_grant result=busy op=1 utterance=2"));
        assert!(output.contains(
            "event=input_commit_reply result=ok op=1 utterance=1 sent_frames=1 sent_samples=1 commit_confirmed=true accepted_samples=1"
        ));
    }

    #[test]
    fn restarted_operation_counts_its_own_output_after_id_reuse() {
        let first = "001122aabbcc001122aabbcc001122aa";
        let next = "fedcba9876543210fedcba9876543210";
        let mut trace = VoiceTrace::new(
            Some(OsStr::new("001122aa")),
            Some(OsStr::new(r"D:\isolated\logs")),
        )
        .unwrap();
        trace.received(&json!({"type":"status", "operation_id":first}), Some(first));
        trace.received(
            &json!({"type":"output_audio", "operation_id":first, "output_id":1, "pcm_base64":"NBI="}),
            Some(first),
        );
        trace.received(&json!({"type":"status", "operation_id":null}), None);
        trace.received(&json!({"type":"status", "operation_id":next}), Some(next));
        trace.received(
            &json!({"type":"output_audio", "operation_id":first, "output_id":1, "pcm_base64":"NBI="}),
            Some(next),
        );
        trace.received(
            &json!({"type":"output_audio", "operation_id":next, "output_id":1, "pcm_base64":"AQACAA=="}),
            Some(next),
        );
        trace.received(
            &json!({"type":"output_abort", "operation_id":first, "output_id":1}),
            Some(next),
        );
        trace.received(
            &json!({"type":"output_done", "operation_id":next, "output_id":1, "final_samples":2}),
            Some(next),
        );

        let output = trace.receipts.join("\n");
        assert!(output.contains("event=output_first_frame_received op=1 output=1 samples=1"));
        assert!(output.contains("event=output_first_frame_received op=2 output=1 samples=2"));
        assert!(!output.contains("event=output_first_frame_received op=0"));
        assert!(output.contains(
            "event=output_done op=2 output=1 received_frames=1 received_samples=2 final_samples=2"
        ));

        trace.received(
            &json!({"type":"output_audio", "operation_id":next, "output_id":2, "pcm_base64":"NBI="}),
            Some(next),
        );
        trace.received(
            &json!({"type":"output_abort", "operation_id":next, "output_id":2}),
            Some(next),
        );
        assert!(trace.output.is_none());
    }
}
