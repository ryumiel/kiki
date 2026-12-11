//! Training progression owned by the native client. Media and model replies
//! are evidence supplied by Rio's activity transport.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Initial,
    Readback,
    Complete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Brief,
    Clearance,
    Clarify,
    Complete,
    Instructor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
    pub stage: Stage,
    pub pending: Option<Action>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Turn {
    pub media_epoch: u64,
    pub number: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advisory {
    Pending,
    Unavailable,
    Unclear,
    Assessed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub turn: Turn,
    pub stage: Stage,
    pub text: String,
    pub advisory: Advisory,
    pub summary: String,
}

#[derive(Clone, Debug)]
struct Reservation {
    turn: Turn,
    action: Action,
    position: Position,
    transcript: String,
    admitted: bool,
    request: i32,
    output: Option<i32>,
    words: Option<String>,
}

pub struct Scene {
    media_epoch: u64,
    position: Position,
    turn: Option<Turn>,
    last_turn: Option<u64>,
    reservation: Option<Reservation>,
    clearance_issued: bool,
    pub attempt: Option<Attempt>,
    pub recent: Vec<String>,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            media_epoch: 0,
            position: Position {
                stage: Stage::Initial,
                pending: Some(Action::Brief),
            },
            turn: None,
            last_turn: None,
            reservation: None,
            clearance_issued: false,
            attempt: None,
            recent: Vec::new(),
        }
    }
}

impl Scene {
    pub fn position(&self) -> Position {
        self.position
    }

    pub fn media(&mut self, epoch: u64) -> bool {
        if epoch <= self.media_epoch {
            return false;
        }
        if let Some(attempt) = self.attempt.as_mut() {
            if attempt.advisory == Advisory::Pending {
                attempt.advisory = Advisory::Unavailable;
            }
        }
        self.media_epoch = epoch;
        self.turn = None;
        self.last_turn = None;
        self.reservation = None;
        true
    }

    pub fn begin(&mut self, turn: Turn) -> bool {
        if turn.media_epoch != self.media_epoch
            || self.media_epoch == 0
            || self.last_turn.is_some_and(|last| turn.number <= last)
        {
            return false;
        }
        self.last_turn = Some(turn.number);
        self.turn = Some(turn);
        self.reservation = None;
        true
    }

    pub fn current(&self, turn: Turn, position: Position) -> bool {
        self.turn == Some(turn) && self.position == position
    }

    pub fn reserved(&self, turn: Turn, request: i32) -> bool {
        self.turn == Some(turn)
            && self.reservation.as_ref().is_some_and(|reservation| {
                reservation.turn == turn && reservation.request == request
            })
    }

    pub fn finalize_preview(&mut self, turn: Turn, request: i32, words: String) -> bool {
        if !self.reserved(turn, request) {
            return false;
        }
        self.reservation
            .as_mut()
            .expect("matched reservation")
            .words = Some(words);
        true
    }

    pub fn allows(&self, turn: Turn, position: Position, action: Action, text: &str) -> bool {
        if !self.current(turn, position) || self.reservation.is_some() {
            return false;
        }
        let Position { stage, pending } = position;
        match action {
            Action::Brief => stage != Stage::Complete && pending != Some(Action::Clearance),
            Action::Clearance => {
                !text.trim().is_empty()
                    && stage != Stage::Complete
                    && pending != Some(Action::Brief)
                    && (pending == Some(Action::Clearance)
                        || (stage == Stage::Readback && self.clearance_issued)
                        || (stage == Stage::Initial && pending.is_none()))
            }
            Action::Complete => {
                stage == Stage::Readback && pending.is_none() && !text.trim().is_empty()
            }
            Action::Clarify => !text.trim().is_empty(),
            Action::Instructor => true,
        }
    }

    pub fn reserve(
        &mut self,
        turn: Turn,
        expected: Position,
        action: Action,
        transcript: &str,
        words: String,
        request: i32,
    ) -> bool {
        if words.trim().is_empty() {
            return false;
        }
        self.reserve_output(turn, expected, action, transcript, Some(words), request)
    }

    pub fn reserve_model_audio(
        &mut self,
        turn: Turn,
        expected: Position,
        action: Action,
        transcript: &str,
        request: i32,
    ) -> bool {
        matches!(action, Action::Brief | Action::Instructor)
            && self.reserve_output(turn, expected, action, transcript, None, request)
    }

    fn reserve_output(
        &mut self,
        turn: Turn,
        expected: Position,
        action: Action,
        transcript: &str,
        words: Option<String>,
        request: i32,
    ) -> bool {
        if request <= 0 || !self.allows(turn, expected, action, transcript) {
            return false;
        }
        self.reservation = Some(Reservation {
            turn,
            action,
            position: expected,
            transcript: transcript.to_owned(),
            admitted: false,
            request,
            output: None,
            words,
        });
        true
    }

    pub fn accept(&mut self, turn: Turn, request: i32) -> bool {
        let Some(reservation) = self.reservation.as_mut().filter(|reservation| {
            self.turn == Some(turn)
                && reservation.turn == turn
                && reservation.request == request
                && !reservation.admitted
        }) else {
            return false;
        };
        reservation.admitted = true;
        let expected = reservation.position;
        let action = reservation.action;
        let transcript = &reservation.transcript;
        if expected.pending.is_none()
            && expected.stage != Stage::Complete
            && (matches!(action, Action::Clarify | Action::Complete)
                || (action == Action::Clearance && expected.stage == Stage::Initial))
        {
            let omit = transcript.chars().count() > 1600;
            self.attempt = Some(Attempt {
                turn,
                stage: expected.stage,
                text: if omit {
                    String::new()
                } else {
                    transcript.to_owned()
                },
                advisory: if omit {
                    Advisory::Unavailable
                } else {
                    Advisory::Pending
                },
                summary: String::new(),
            });
        }
        match action {
            Action::Brief => self.position.pending = Some(Action::Brief),
            Action::Clearance => {
                self.position.pending = Some(Action::Clearance);
                self.clearance_issued = true;
            }
            _ => {}
        }
        true
    }

    pub fn bind(&mut self, request: i32, output: i32) -> bool {
        self.bind_output(request, output, None)
    }

    pub fn bind_model_audio(&mut self, request: i32, output: i32, transcript: &str) -> bool {
        if transcript.trim().is_empty() || transcript.len() > 6400 {
            return false;
        }
        self.bind_output(request, output, Some(transcript))
    }

    fn bind_output(&mut self, request: i32, output: i32, transcript: Option<&str>) -> bool {
        let Some(reservation) = self.reservation.as_mut().filter(|r| {
            self.turn == Some(r.turn)
                && r.request == request
                && r.admitted
                && r.output.is_none()
                && r.words.is_none() == transcript.is_some()
                && output > 0
        }) else {
            return false;
        };
        reservation.output = Some(output);
        if let Some(transcript) = transcript {
            reservation.words = Some(transcript.to_owned());
        }
        true
    }

    pub fn retire_output(&mut self, request: i32) {
        if self
            .reservation
            .as_ref()
            .is_some_and(|r| r.request == request)
        {
            self.reservation = None;
        }
    }

    pub fn interrupted(&mut self, turn: Turn, request: i32, samples: u32) {
        if !self.reserved(turn, request) {
            return;
        }
        self.retire_output(request);
        self.remember(if samples == 0 {
            "Playback interrupted without a verified position.".to_owned()
        } else {
            format!("Playback interrupted after {samples} samples. No complete receipt.")
        });
    }

    pub fn played(&mut self, turn: Turn, request: i32, output: i32, samples: u32) -> bool {
        if !self.reservation.as_ref().is_some_and(|r| {
            self.turn == Some(turn)
                && r.turn == turn
                && r.request == request
                && r.output == Some(output)
                && samples > 0
        }) {
            return false;
        }
        let reservation = self.reservation.take().expect("matched reservation");
        self.turn = None;
        match reservation.action {
            Action::Brief => self.position.pending = None,
            Action::Clearance => {
                self.position.pending = None;
                self.position.stage = Stage::Readback;
            }
            Action::Complete => self.position.stage = Stage::Complete,
            _ => {}
        }
        if let Some(words) = reservation.words {
            self.remember(words.chars().take(400).collect());
        }
        true
    }

    fn remember(&mut self, text: String) {
        self.recent.push(text);
        if self.recent.len() > 2 {
            self.recent.remove(0);
        }
    }

    pub fn assess(&mut self, turn: Turn, advisory: Advisory, summary: String) -> bool {
        let Some(attempt) = self.attempt.as_mut().filter(|attempt| {
            attempt.turn == turn
                && attempt.advisory == Advisory::Pending
                && turn.media_epoch == self.media_epoch
        }) else {
            return false;
        };
        if advisory == Advisory::Pending || summary.chars().count() > 600 {
            return false;
        }
        attempt.advisory = advisory;
        attempt.summary = summary;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(epoch: u64, number: u64) -> Turn {
        Turn {
            media_epoch: epoch,
            number,
        }
    }

    #[test]
    fn interrupted_preview_retains_pending_repeat_without_advancing() {
        let mut scene = Scene::default();
        scene.media(1);
        let briefing = turn(1, 1);
        reserve(&mut scene, briefing, Action::Brief, 11);
        assert!(scene.bind(11, 21));
        assert!(scene.played(briefing, 11, 21, 12));

        let preview = turn(1, 2);
        reserve(&mut scene, preview, Action::Clearance, 12);
        scene.interrupted(preview, 12, 3);
        assert!(scene.media(2));
        assert!(scene.begin(turn(2, 1)));
        assert_eq!(scene.position().pending, Some(Action::Clearance));
        assert_eq!(scene.position().stage, Stage::Initial);
        assert!(scene
            .recent
            .last()
            .unwrap()
            .contains("interrupted after 3 samples"));
        assert!(!scene.played(preview, 12, 22, 3));
    }

    fn reserve(scene: &mut Scene, turn: Turn, action: Action, request: i32) {
        assert!(scene.begin(turn));
        assert!(scene.reserve(
            turn,
            scene.position(),
            action,
            "sample",
            "reply".into(),
            request
        ));
        assert!(scene.accept(turn, request));
    }

    #[test]
    fn only_a_current_bound_receipt_grants_progress_once() {
        let mut scene = Scene::default();
        assert!(scene.media(1));
        let briefing = turn(1, 0);
        reserve(&mut scene, briefing, Action::Brief, 1);
        assert!(!scene.played(briefing, 1, 10, 12));
        assert!(scene.bind(1, 10));
        assert!(!scene.played(briefing, 1, 11, 12));
        assert!(!scene.played(briefing, 1, 10, 0));
        assert!(scene.played(briefing, 1, 10, 12));
        assert!(!scene.played(briefing, 1, 10, 12));

        let departure = turn(1, 1);
        reserve(&mut scene, departure, Action::Clearance, 2);
        assert!(scene.bind(2, 20));
        assert!(scene.media(2));
        assert!(!scene.played(departure, 2, 20, 12));
        assert_eq!(scene.position().stage, Stage::Initial);
        let repeated = turn(2, 1);
        reserve(&mut scene, repeated, Action::Clearance, 3);
        assert!(scene.bind(3, 30));
        assert!(scene.played(repeated, 3, 30, 12));
        assert_eq!(scene.position().stage, Stage::Readback);
    }

    #[test]
    fn advisory_updates_cannot_retire_a_director_position() {
        let mut scene = Scene::default();
        assert!(scene.media(1));
        let briefing = turn(1, 0);
        reserve(&mut scene, briefing, Action::Brief, 1);
        assert!(scene.bind(1, 10));
        assert!(scene.played(briefing, 1, 10, 12));
        let attempt = turn(1, 1);
        reserve(&mut scene, attempt, Action::Clarify, 2);
        let next = turn(1, 2);
        assert!(scene.begin(next));
        let expected = scene.position();
        assert!(scene.assess(attempt, Advisory::Unavailable, String::new()));
        assert!(scene.reserve(next, expected, Action::Clearance, "test", "reply".into(), 3));
        assert_eq!(scene.position(), expected);
        assert_eq!(scene.attempt.as_ref().unwrap().turn, attempt);
        scene.retire_output(3);
        assert!(!scene.accept(next, 3));
        assert_eq!(scene.position(), expected);
        assert!(scene.reserve(next, expected, Action::Clearance, "test", "reply".into(), 4));
        assert!(scene.accept(next, 4));
        assert!(!scene.assess(attempt, Advisory::Assessed, "old".into()));
    }

    #[test]
    fn help_preserves_pending_clearance_and_interrupted_model_text_stays_unheard() {
        let mut scene = Scene::default();
        assert!(scene.media(1));
        let briefing = turn(1, 1);
        reserve(&mut scene, briefing, Action::Brief, 1);
        assert!(scene.bind(1, 10));
        assert!(scene.played(briefing, 1, 10, 12));

        let clearance = turn(1, 2);
        reserve(&mut scene, clearance, Action::Clearance, 2);
        scene.interrupted(clearance, 2, 4);
        let expected = scene.position();
        assert_eq!(expected.pending, Some(Action::Clearance));

        let help = turn(1, 3);
        assert!(scene.begin(help));
        assert!(scene.reserve_model_audio(help, expected, Action::Instructor, "Repeat?", 3));
        assert!(scene.accept(help, 3));
        assert!(!scene.bind(3, 30));
        assert!(!scene.played(help, 3, 30, 12));
        assert!(scene.bind_model_audio(3, 30, "Generated coaching that was stopped."));
        scene.interrupted(help, 3, 6);
        assert!(!scene.played(help, 3, 30, 12));
        assert!(scene.recent.iter().all(|entry| !entry.contains("coaching")));
        assert_eq!(scene.position(), expected);
    }
}
