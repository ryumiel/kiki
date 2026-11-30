use std::sync::{Arc, RwLock, TryLockError};

use kiki_core::mission_context::{Binding, DispatchContext, DispatchFence};

use super::{ActiveTx, RadioContext, WorldModel};

#[derive(Clone, Copy, Debug)]
pub enum RadioTxSlot {
    Tx1,
    Tx2,
    Tx3,
}

impl RadioTxSlot {
    const ALL: [Self; 3] = [Self::Tx1, Self::Tx2, Self::Tx3];

    fn name(self) -> &'static str {
        match self {
            Self::Tx1 => "tx1",
            Self::Tx2 => "tx2",
            Self::Tx3 => "tx3",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Authority {
    binding: Binding,
    observation_revision: u64,
    authenticated: bool,
}

impl Authority {
    fn matches(&self, current: &DispatchContext) -> bool {
        current.binding == self.binding
            && current.observation_revision == self.observation_revision
            && current.player_available == self.authenticated
    }
}

#[derive(Debug)]
struct RadioRoute {
    authority: Authority,
    context: RadioContext,
    recipients: Vec<(String, String, u64)>,
}

type PublishedSlot = Arc<RwLock<Option<Arc<RadioRoute>>>>;

#[derive(Debug, Default)]
pub(super) struct CommittedRadio([PublishedSlot; 3]);

impl Clone for CommittedRadio {
    fn clone(&self) -> Self {
        // A model copy is not another publisher for the live model.
        Self::default()
    }
}

#[derive(Clone, Debug)]
pub struct CommittedRadioReader {
    slots: [PublishedSlot; 3],
    fence: DispatchFence,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RadioAccess<T = ()> {
    Current(T),
    Busy,
    Withdrawn,
}

/// The context captured at a press, with its original authority.
#[derive(Clone, Debug)]
pub struct CommittedRadioContext {
    slot: PublishedSlot,
    fence: DispatchFence,
    radio: Arc<RadioRoute>,
}

impl CommittedRadioContext {
    pub fn radio(&self) -> &RadioContext {
        &self.radio.context
    }

    pub fn binding(&self) -> Option<&Binding> {
        self.radio
            .authority
            .authenticated
            .then_some(&self.radio.authority.binding)
    }

    pub fn flight_units(&self) -> Vec<(String, u64)> {
        self.radio
            .recipients
            .iter()
            .filter(|(class, _, _)| class.eq_ignore_ascii_case("Flight"))
            .map(|(_, callsign, id)| (callsign.clone(), *id))
            .collect()
    }

    pub fn access(&self) -> RadioAccess {
        self.with_current(|| ())
    }

    /// Run a short, nonblocking operation under the current radio authority.
    pub fn with_current<T>(&self, operation: impl FnOnce() -> T) -> RadioAccess<T> {
        let fence = match self.fence.try_lock() {
            Ok(fence) => fence,
            Err(TryLockError::WouldBlock) => return RadioAccess::Busy,
            Err(TryLockError::Poisoned(_)) => return RadioAccess::Withdrawn,
        };
        self.with_dispatch_context(&fence, operation)
    }

    /// Use the fence already held by the Core's synchronous command admission.
    pub fn with_dispatch_context<T>(
        &self,
        fence: &DispatchContext,
        operation: impl FnOnce() -> T,
    ) -> RadioAccess<T> {
        if !self.radio.authority.matches(fence) {
            return RadioAccess::Withdrawn;
        }
        match self.slot.try_read() {
            Ok(current)
                if current
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &self.radio)) =>
            {
                RadioAccess::Current(operation())
            }
            Err(TryLockError::WouldBlock) => RadioAccess::Busy,
            _ => RadioAccess::Withdrawn,
        }
    }
}

impl CommittedRadioReader {
    pub fn get(&self, slot: RadioTxSlot) -> Option<CommittedRadioContext> {
        let slot = &self.slots[slot as usize];
        let radio = slot.try_read().ok()?.as_ref()?.clone();
        let context = CommittedRadioContext {
            slot: slot.clone(),
            fence: self.fence.clone(),
            radio,
        };
        // A busy authority fence does not change which route was captured.
        // Integration holds this exact press until the existing owner can check it.
        (context.access() != RadioAccess::Withdrawn).then_some(context)
    }
}

impl WorldModel {
    pub fn committed_radio_reader(&self) -> CommittedRadioReader {
        CommittedRadioReader {
            slots: self.committed_radio.0.clone(),
            fence: self.context.dispatch_fence.clone(),
        }
    }

    /// Resolve the same device-ID-first mapping used for a live radio context.
    pub fn radio_for_tx_slot(&self, slot: RadioTxSlot) -> RadioContext {
        self.resolve_tx_radio(slot, self.aircraft_definition.as_ref())
    }

    fn resolve_tx_radio(
        &self,
        slot: RadioTxSlot,
        definition: Option<&kiki_core::aircraft::AircraftDefinition>,
    ) -> RadioContext {
        definition
            .and_then(|definition| definition.resolve_tx_device_id(slot.name()))
            .and_then(|device| self.resolve_radio_context_by_device_id(device))
            .unwrap_or_else(|| self.resolve_radio_context(slot as usize))
    }

    pub(super) fn publish_committed_radio(&self) {
        let authenticated = self.context.player_available();
        if self.producer_context_enabled && !authenticated {
            self.withdraw_committed_radio();
            return;
        }
        let authority = Authority {
            binding: self.context.lifecycle.binding(),
            observation_revision: self.context.observation_revision,
            authenticated,
        };
        let definition = self.aircraft_definition.as_ref().filter(|definition| {
            self.current_aircraft_id
                .as_deref()
                .is_some_and(|id| definition.matches_variant(id))
        });
        let radios = RadioTxSlot::ALL.map(|slot| {
            let context = self.resolve_tx_radio(slot, definition);
            context.radio_name.as_ref()?;
            let mut recipients: Vec<_> = self
                .recipients_for_tx(ActiveTx::Radio(context.radio_index))
                .into_iter()
                .map(|(category, recipient)| {
                    (
                        category.to_owned(),
                        recipient.callsign.clone(),
                        recipient.id,
                    )
                })
                .collect();
            recipients.sort_unstable();
            Some(RadioRoute {
                authority: authority.clone(),
                context,
                recipients,
            })
        });
        for (slot, radio) in self.committed_radio.0.iter().zip(radios) {
            publish_slot(slot, radio);
        }
    }

    pub(super) fn withdraw_committed_radio(&self) {
        for slot in &self.committed_radio.0 {
            publish_slot(slot, None);
        }
    }
}

fn publish_slot(slot: &PublishedSlot, radio: Option<RadioRoute>) {
    // The WorldModel is the only publisher, including during withdrawal.
    let unchanged = match (slot.read().expect("committed radio").as_deref(), &radio) {
        (None, None) => true,
        (Some(old), Some(new)) => {
            old.authority == new.authority
                && old.recipients == new.recipients
                && same_radio(&old.context, &new.context)
        }
        _ => false,
    };
    if !unchanged {
        *slot.write().expect("committed radio") = radio.map(Arc::new);
    }
}

fn same_radio(a: &RadioContext, b: &RadioContext) -> bool {
    a.radio_index == b.radio_index
        && a.radio_name == b.radio_name
        && a.frequency_mhz == b.frequency_mhz
        && a.player_callsign == b.player_callsign
        && a.is_intercom == b.is_intercom
        && same_recipients(&a.recipients_on_frequency, &b.recipients_on_frequency)
}

fn same_recipients(a: &[(String, String)], b: &[(String, String)]) -> bool {
    if a == b {
        return true;
    }
    let mut a: Vec<_> = a.iter().collect();
    let mut b: Vec<_> = b.iter().collect();
    a.sort_unstable();
    b.sort_unstable();
    a == b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_model::{CommsRadio, CommsRecipient, VaicomSnapshot};

    fn radio_snapshot(frequency_mhz: f64) -> VaicomSnapshot {
        VaicomSnapshot {
            radios: vec![CommsRadio {
                name: "UHF".into(),
                frequency_mhz,
                modulation: None,
                volume: None,
                guard: None,
                intercom: None,
                device_id: None,
            }],
            ..VaicomSnapshot::default()
        }
    }

    #[test]
    fn radio_publication_retires_changed_routes_without_giving_model_copies_publish_access() {
        let mut model = WorldModel::default();
        let reader = model.committed_radio_reader();
        assert!(reader.get(RadioTxSlot::Tx1).is_none());
        model.update_from_vaicom(&radio_snapshot(251.0));
        let original = reader.get(RadioTxSlot::Tx1).unwrap();
        assert!(!original.radio().has_listener());
        assert!(original.binding().is_none());
        assert!(reader.get(RadioTxSlot::Tx2).is_none());

        let mut copy = model.clone();
        copy.update_from_vaicom(&radio_snapshot(259.0));
        assert_eq!(
            reader.get(RadioTxSlot::Tx1).unwrap().radio().frequency_mhz,
            Some(251.0)
        );
        model.update_from_vaicom(&radio_snapshot(251.0));
        assert_eq!(original.access(), RadioAccess::Current(()));
        model.update_from_vaicom(&radio_snapshot(253.0));
        assert_eq!(original.access(), RadioAccess::Withdrawn);
        let retuned = reader.get(RadioTxSlot::Tx1).unwrap();
        assert_eq!(retuned.radio().frequency_mhz, Some(253.0));
        model.reset_roster_observation();
        assert!(reader.get(RadioTxSlot::Tx1).is_none());
        assert_eq!(retuned.access(), RadioAccess::Withdrawn);
    }

    #[test]
    fn reader_pins_the_same_slot_under_unrelated_publication_and_busy_authority() {
        let mut model = WorldModel::default();
        let reader = model.committed_radio_reader();
        model.update_from_vaicom(&radio_snapshot(251.0));
        let before = reader.get(RadioTxSlot::Tx1).unwrap();
        let other_slot = reader.slots[RadioTxSlot::Tx2 as usize].write().unwrap();
        let authority = reader.fence.lock().unwrap();
        let held = reader.get(RadioTxSlot::Tx1).unwrap();
        assert!(Arc::ptr_eq(&held.radio, &before.radio));
        assert_eq!(
            held.with_current(|| panic!("busy fence cannot authorize an effect")),
            RadioAccess::<()>::Busy
        );
        drop(authority);
        assert_eq!(held.access(), RadioAccess::Current(()));
        drop(other_slot);

        model.update_from_vaicom(&radio_snapshot(257.0));
        model.update_from_vaicom(&radio_snapshot(251.0));
        assert_eq!(held.access(), RadioAccess::Withdrawn);
    }

    #[test]
    fn swapped_callsigns_revoke_the_exact_captured_unit_pairs() {
        let mut model = WorldModel::default();
        let reader = model.committed_radio_reader();
        let mut snapshot = radio_snapshot(251.0);
        let recipient = |id, callsign: &str| CommsRecipient {
            id,
            callsign: callsign.into(),
            freq: Some(251.0),
            ..Default::default()
        };
        snapshot.recipients.insert(
            "Flight".into(),
            [(1, recipient(1, "First")), (2, recipient(2, "Second"))].into(),
        );
        model.update_from_vaicom(&snapshot);
        let old = reader.get(RadioTxSlot::Tx1).unwrap();
        assert_eq!(
            old.flight_units(),
            [("First".into(), 1), ("Second".into(), 2)]
        );

        snapshot.recipients.insert(
            "Flight".into(),
            [(2, recipient(2, "Second")), (1, recipient(1, "First"))].into(),
        );
        model.update_from_vaicom(&snapshot);
        assert_eq!(old.access(), RadioAccess::Current(()));

        snapshot.recipients.insert(
            "Flight".into(),
            [(1, recipient(1, "Second")), (2, recipient(2, "First"))].into(),
        );
        model.update_from_vaicom(&snapshot);
        assert_eq!(old.access(), RadioAccess::Withdrawn);
        assert_eq!(
            old.flight_units(),
            [("First".into(), 1), ("Second".into(), 2)]
        );
        assert_eq!(
            reader.get(RadioTxSlot::Tx1).unwrap().flight_units(),
            [("First".into(), 2), ("Second".into(), 1)]
        );
    }

    #[test]
    fn player_fence_withdraws_radio_before_the_world_projection_is_replaced() {
        let mut model = WorldModel {
            producer_context_enabled: true,
            ..Default::default()
        };
        assert!(model.context.active("mission", Some("pilot")));
        model.update_from_associated_vaicom(&radio_snapshot(251.0));
        let reader = model.committed_radio_reader();
        let original = reader.get(RadioTxSlot::Tx1).unwrap();
        assert!(original.binding().is_some());
        let revision = model
            .context
            .dispatch_fence
            .lock()
            .unwrap()
            .withdraw_for_observation();
        assert!(reader.get(RadioTxSlot::Tx1).is_none());
        assert_eq!(original.access(), RadioAccess::Withdrawn);

        model.context.observation_revision = revision;
        assert!(model.context.player_changed(Some("rio")));
        model.withdraw_context(false);
        assert!(reader.get(RadioTxSlot::Tx1).is_none());
        model.update_from_associated_vaicom(&radio_snapshot(253.0));
        let replacement = reader.get(RadioTxSlot::Tx1).unwrap();
        assert_ne!(original.binding(), replacement.binding());
        assert_eq!(replacement.radio().frequency_mhz, Some(253.0));
    }
}
