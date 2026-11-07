//! Reference continuity is independent of cockpit/seat validity. A changed
//! player token withdraws the public projection until an associated collection
//! confirms its slot/coalition and content; it does not itself expire cursors.

use super::{MissionContext, VaicomSnapshot, WorldModel, SOURCE_VAICOM_STATE};
use kiki_core::mission_context::LifecycleStatus;

#[derive(Debug, Clone, Default)]
pub(super) struct MissionReferenceState {
    previous: Option<(ReferenceAuthorization, MissionContext)>,
    player_revision: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReferenceAuthorization {
    unit_id: u64,
    coalition: String,
    aircraft_id: Option<String>,
}

fn same_content(a: &MissionContext, b: &MissionContext) -> bool {
    a.title == b.title
        && a.theatre == b.theatre
        && a.briefing == b.briefing
        && a.details == b.details
        && a.multiplayer == b.multiplayer
}

impl WorldModel {
    pub(super) fn refresh_mission_reference(&mut self, snapshot: &VaicomSnapshot) {
        let authorization = snapshot
            .player
            .unit_id
            .filter(|id| *id != 0)
            .and_then(|unit_id| {
                Some(ReferenceAuthorization {
                    unit_id,
                    coalition: snapshot
                        .player
                        .coalition
                        .clone()
                        .filter(|s| !s.is_empty())?,
                    aircraft_id: snapshot.aircraft_id.clone(),
                })
            });
        let Some(authorization) = authorization else {
            // Unknown authorization cannot keep a previous slot's text current.
            if self.mission_reference.previous.take().is_some() {
                self.context.lifecycle.reference_revision += 1;
            }
            self.mission_reference.player_revision = None;
            return;
        };
        // Revocations also precede normal seat changes. Suspend reads at loss,
        // then distinguish same-player source recovery from a verified new-seat
        // collection using the reference's existing associated player revision.
        let same_player_source_loss =
            self.mission_reference.player_revision == Some(self.context.lifecycle.player_revision)
                && self.sources.get(SOURCE_VAICOM_STATE).is_none_or(|source| {
                    !source.connected || source.stale || source.realtime_stale()
                });
        let changed = same_player_source_loss
            || self
                .mission_reference
                .previous
                .as_ref()
                .is_none_or(|(old, text)| {
                    old != &authorization || !same_content(text, &snapshot.mission)
                });
        if changed {
            self.context.lifecycle.reference_revision += 1;
        }
        self.mission_reference.previous = Some((authorization, snapshot.mission.clone()));
        self.mission_reference.player_revision = Some(self.context.lifecycle.player_revision);
    }

    /// Current authorized observed reference, never the legacy briefing cache.
    pub(crate) fn current_mission_reference(&self) -> Option<&MissionContext> {
        let source = self.sources.get(SOURCE_VAICOM_STATE)?;
        if !self.producer_context_enabled
            || self.context.lifecycle.status != LifecycleStatus::Active
            || !self.context.player_available()
            || self.mission_reference.player_revision
                != Some(self.context.lifecycle.player_revision)
            || !source.connected
            || source.stale
            || source.realtime_stale()
        {
            return None;
        }
        self.mission_reference
            .previous
            .as_ref()
            .map(|(_, text)| text)
    }
}
