//! Private policy shared by the two native clients. No transport or history input.
use super::SfxId;
use kiki_core::contracts::ToolOutcome;

pub(crate) enum Fact {
    Started,
    Ended,
    Action(ToolOutcome),
    ChecklistChanged,
}

pub(crate) fn select(fact: Fact, enabled: bool) -> Option<SfxId> {
    if !enabled {
        return None;
    }
    match fact {
        Fact::Started => Some(SfxId::PttPushed),
        Fact::Ended => Some(SfxId::PttReleased),
        Fact::Action(ToolOutcome::Queued) => None,
        Fact::Action(ToolOutcome::Executed) | Fact::ChecklistChanged => {
            Some(SfxId::EarconConfirmed)
        }
        Fact::Action(ToolOutcome::Blocked) => Some(SfxId::EarconBlocked),
    }
}
