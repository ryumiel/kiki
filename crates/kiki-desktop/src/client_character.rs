//! An opt-in shared owner subscription. Only sample ranges cross the worker.
//! The WebView plays both tracks on a single media timeline.
use super::*;

pub(super) const FEATURE: &str = "character-av/1";

pub(super) const PERSISTENT: &str = "character-av/2";

#[derive(Default)]
pub(super) struct Character {
    pub(super) enabled: bool,
    pub(super) persistent: bool,
    session: Option<Session>,
    last_finished: Option<String>,
}

struct Session {
    id: String,
    offer: Option<String>,
    ready: bool,
    output: Option<i32>,
    playing: bool,
    drained: Option<u64>,
    pending: Option<i32>,
    cancelled: bool,
    seen: Instant,
}

impl Character {
    pub(super) fn owns(&self, id: i32) -> bool {
        self.session.as_ref().is_some_and(|s| s.output == Some(id))
    }
    pub(super) fn expired(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.seen.elapsed() > Duration::from_secs(12))
    }
    pub(super) fn reset(&mut self) {
        self.session = None;
        self.last_finished = None;
    }
    pub(super) fn finish(&mut self, interrupted: bool) {
        if self.persistent {
            if let Some(s) = self.session.as_mut() {
                s.pending = s.output.take().filter(|_| interrupted);
                s.cancelled = false;
                s.playing = false;
                s.drained = None;
            }
            return;
        }
        self.last_finished = self.session.take().map(|s| s.id);
    }
}

impl Worker {
    pub(super) fn character_request(
        &mut self,
        epoch: &str,
        conversation: &str,
        request: Value,
    ) -> Result<Value, DesktopCommandError> {
        let stale = || unavailable("Character subscription unavailable");
        let owner = self
            .voice_state
            .filter(|v| v.role == VoiceRole::Owner)
            .ok_or_else(stale)?;
        if self.operation.is_none()
            || self.end_fenced
            || !self.snapshot.owns_authorized_attachment(epoch)
            || !self
                .shared_cursor
                .ready()
                .is_some_and(|(id, _)| id == conversation)
        {
            return Err(stale());
        }
        let op = request["op"].as_str().ok_or_else(stale)?;
        if op == "probe" {
            return Ok(json!({"enabled":self.character.enabled}));
        }
        if !self.character.enabled {
            return Err(stale());
        }
        let id = request["session"]
            .as_str()
            .filter(|s| {
                s.len() == 32
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .ok_or_else(stale)?;
        if op == "open" {
            if self.character.session.is_some() || self.playback.active().is_some() {
                return Err(stale());
            }
            self.queue(json!({"type":"character_subscribe","conversation_id":conversation,"voice_revision":owner.revision.to_string(),"session_id":id}),false).map_err(|_|stale())?;
            self.character.last_finished = None;
            self.character.session = Some(Session {
                id: id.into(),
                offer: None,
                ready: false,
                output: None,
                playing: false,
                drained: None,
                pending: None,
                cancelled: false,
                seen: Instant::now(),
            });
            return Ok(json!({}));
        }
        let Some(s) = self.character.session.as_mut().filter(|s| s.id == id) else {
            return Ok(
                json!({"closed":true,"renew":self.character.last_finished.as_deref()==Some(id)}),
            );
        };
        s.seen = Instant::now();
        match op {
            "leave" => {
                self.leave_character();
                return Ok(json!({"closed":true}));
            }
            "answer" if s.offer.take().is_some() => {
                let answer = request["sdp"]
                    .as_str()
                    .filter(|v| v.len() <= 48000)
                    .ok_or_else(stale)?;
                self.queue(
                    json!({"type":"character_answer","session_id":id,"sdp":answer}),
                    false,
                )
                .map_err(|_| stale())?;
                return Ok(json!({}));
            }
            "resume"
                if s.cancelled && s.pending.is_some() && request["output"] == json!(s.pending) =>
            {
                let output = s.pending.take();
                s.cancelled = false;
                self.queue(
                    json!({"type":"character_resumed","session_id":id,"output_id":output}),
                    false,
                )
                .map_err(|_| stale())?;
                return Ok(json!({}));
            }
            "poll" => {}
            _ => return Err(stale()),
        }
        let output = s.output;
        let playing = s.playing;
        let drained = s.drained;
        let mut result = json!({"persistent":self.character.persistent,"pending":s.pending,"cancelled":s.cancelled,"offer":s.offer,"ready":s.ready,"output":output,"playing":playing});
        if let Some(out) = self.playback.active().filter(|o| Some(o.id) == output) {
            let oid = out.id;
            result["count"] = json!(out.count);
            result["drained"] = json!(out.done && drained == Some(out.count));
            if playing && request["output"] == oid {
                if let Some(cursor) = request["cursor"].as_u64() {
                    let progress = crate::media_policy::Progress {
                        cursor: cursor.min(out.count),
                        complete: drained == Some(out.count) && out.done && cursor >= out.count,
                    };
                    let receipt = self
                        .playback
                        .observe(oid, progress, Instant::now())
                        .map_err(|_| stale())?
                        .ok_or_else(stale)?;
                    if receipt.report {
                        let state = if receipt.complete {
                            "complete"
                        } else {
                            "playing"
                        };
                        self.queue(json!({"type":"playback","operation_id":self.operation,"output_id":oid,"played_samples":progress.cursor,"state":state}),false).map_err(|_|stale())?;
                    }
                    if receipt.complete {
                        self.playback.retire();
                        self.character.finish(false);
                        if self.character.persistent {
                            return Ok(json!({"ready":true}));
                        }
                        return Ok(json!({"closed":true,"renew":true}));
                    }
                }
            }
        }
        Ok(result)
    }

    pub(super) fn leave_character(&mut self) {
        if let Some(s) = self.character.session.take() {
            if s.output.is_some() {
                self.playback.retire();
            }
            if self
                .queue(json!({"type":"character_leave","session_id":s.id}), false)
                .is_err()
            {
                self.disconnect("Cannot close character session");
            }
        }
    }

    pub(super) fn character_frame(&mut self, v: &Value) {
        let Some(s) = self
            .character
            .session
            .as_mut()
            .filter(|s| v["session_id"] == s.id)
        else {
            return;
        };
        let output = v["output_id"].as_i64().and_then(|i| i32::try_from(i).ok());
        match v["type"].as_str() {
            Some("character_offer") => s.offer = v["sdp"].as_str().map(String::from),
            Some("character_ready") => s.ready = true,
            Some("character_closed") => {
                if s.output.is_some() {
                    self.playback.retire();
                }
                self.character.session = None;
            }
            Some("character_cancelled") if output.is_some() && output == s.pending => {
                s.cancelled = true
            }
            Some("character_playing" | "character_drained")
                if output.is_some_and(|id| self.playback.is_retired(id)) => {}
            Some("character_playing") if output == s.output => s.playing = true,
            Some("character_drained") if output == s.output => {
                s.drained = v["final_samples"].as_u64()
            }
            Some("character_audio")
                if s.ready && v["operation_id"].as_str() == self.operation.as_deref() =>
            {
                let Some(id) = output else { return };
                if self.playback.is_retired(id) {
                    return;
                }
                if s.pending.is_some() {
                    self.leave_character();
                    return;
                }
                if self.playback.active().is_none() && s.output.is_none() {
                    self.playback.begin(id, Instant::now());
                    s.output = Some(id);
                }
                if s.output != Some(id)
                    || self
                        .playback
                        .active()
                        .is_none_or(|o| o.done || v["start_sample"] != o.count)
                {
                    self.leave_character();
                    return;
                }
                self.playback
                    .queued(v["samples"].as_u64().unwrap_or_default() as usize);
            }
            _ => self.leave_character(),
        }
    }
}
