//! Ordering for a single authenticated shared-conversation connection.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameKind {
    Snapshot,
    History,
    Ready,
    Live,
    Restart,
}

impl FrameKind {
    /// Classify metadata from an already validated server envelope.
    pub fn from_wire(frame: &str, event: Option<&str>) -> Option<Self> {
        match (frame, event) {
            ("conversation_snapshot", _) => Some(Self::Snapshot),
            ("conversation_history", Some("state" | "transcript" | "outcome")) => {
                Some(Self::History)
            }
            ("conversation_ready", _) => Some(Self::Ready),
            ("conversation_event", Some("state" | "transcript" | "outcome")) => Some(Self::Live),
            ("conversation_event", Some("restarted")) => Some(Self::Restart),
            _ => None,
        }
    }
}

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
#[error("invalid shared Rio sequence")]
pub struct SequenceError;

#[derive(Default)]
enum Position {
    #[default]
    AwaitingSnapshot,
    Recovering {
        conversation: String,
        cutoff: u64,
        last_history: Option<u64>,
    },
    Ready {
        conversation: String,
        last: u64,
    },
}

#[derive(Default)]
pub struct Cursor {
    position: Position,
}

impl Cursor {
    /// Return the current conversation and sequence once recovery has finished.
    pub fn ready(&self) -> Option<(&str, u64)> {
        match &self.position {
            Position::Ready { conversation, last } => Some((conversation, *last)),
            _ => None,
        }
    }

    /// Reject an out-of-order frame without advancing the connection.
    pub fn accept(
        &mut self,
        kind: FrameKind,
        id: &str,
        sequence: u64,
    ) -> Result<FrameKind, SequenceError> {
        match (&mut self.position, kind) {
            (Position::AwaitingSnapshot, FrameKind::Snapshot) => {
                self.position = Position::Recovering {
                    conversation: id.to_owned(),
                    cutoff: sequence,
                    last_history: None,
                };
            }
            (
                Position::Recovering {
                    conversation,
                    cutoff,
                    last_history,
                },
                FrameKind::History,
            ) if conversation == id
                && sequence <= *cutoff
                && last_history.is_none_or(|last| sequence > last) =>
            {
                *last_history = Some(sequence);
            }
            (
                Position::Recovering {
                    conversation,
                    cutoff,
                    ..
                },
                FrameKind::Ready,
            ) if conversation == id && sequence == *cutoff => {
                self.position = Position::Ready {
                    conversation: std::mem::take(conversation),
                    last: sequence,
                };
            }
            (Position::Ready { conversation, last }, FrameKind::Live)
                if conversation == id && last.checked_add(1) == Some(sequence) =>
            {
                *last = sequence;
            }
            (Position::Ready { conversation, last }, FrameKind::Restart)
                if conversation != id && last.checked_add(1) == Some(sequence) =>
            {
                id.clone_into(conversation);
                *last = sequence;
            }
            _ => return Err(SequenceError),
        }
        Ok(kind)
    }
}

#[cfg(test)]
mod tests {
    use super::{Cursor, FrameKind::*, SequenceError};

    #[test]
    fn recovery_gaps_and_invalid_frames_do_not_advance_the_cursor() {
        let mut cursor = Cursor::default();
        assert_eq!(cursor.accept(History, "old", 1), Err(SequenceError));
        assert_eq!(cursor.accept(Snapshot, "old", 9), Ok(Snapshot));
        assert_eq!(cursor.accept(Snapshot, "old", 10), Err(SequenceError));
        assert_eq!(cursor.accept(History, "old", 2), Ok(History));
        assert_eq!(cursor.accept(History, "new", 5), Err(SequenceError));
        assert_eq!(cursor.accept(History, "old", 10), Err(SequenceError));
        assert_eq!(cursor.accept(History, "old", 7), Ok(History));
        assert_eq!(cursor.accept(History, "old", 7), Err(SequenceError));
        assert_eq!(cursor.accept(Ready, "old", 7), Err(SequenceError));
        assert_eq!(cursor.accept(Live, "old", 10), Err(SequenceError));
        assert_eq!(cursor.ready(), None);

        assert_eq!(cursor.accept(Ready, "old", 9), Ok(Ready));
        assert_eq!(cursor.accept(Live, "old", 9), Err(SequenceError));
        assert_eq!(cursor.accept(Live, "old", 11), Err(SequenceError));
        assert_eq!(cursor.ready(), Some(("old", 9)));
        assert_eq!(cursor.accept(Live, "old", 10), Ok(Live));
        assert_eq!(cursor.accept(Live, "old", 10), Err(SequenceError));
        assert_eq!(cursor.accept(History, "old", 8), Err(SequenceError));
    }

    #[test]
    fn only_a_consecutive_restart_switches_the_live_conversation() {
        let mut cursor = Cursor::default();
        assert_eq!(cursor.accept(Snapshot, "old", u64::MAX - 1), Ok(Snapshot));
        assert_eq!(cursor.accept(Ready, "old", u64::MAX - 1), Ok(Ready));
        assert_eq!(cursor.accept(Restart, "old", u64::MAX), Err(SequenceError));
        assert_eq!(cursor.accept(Live, "new", u64::MAX), Err(SequenceError));
        assert_eq!(cursor.accept(Restart, "new", u64::MAX), Ok(Restart));
        assert_eq!(cursor.accept(Live, "new", 0), Err(SequenceError));
        assert_eq!(cursor.ready(), Some(("new", u64::MAX)));

        let mut replacement = Cursor::default();
        assert_eq!(replacement.accept(Live, "new", 1), Err(SequenceError));
        assert_eq!(replacement.accept(Snapshot, "new", 0), Ok(Snapshot));
        assert_eq!(replacement.accept(Ready, "new", 0), Ok(Ready));
        assert_eq!(replacement.accept(Live, "new", 1), Ok(Live));
    }
}
