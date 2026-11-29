use std::sync::{Arc, RwLock};

use kiki_core::mission_context::{Binding, DispatchFence};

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

#[derive(Debug)]
struct Snapshot {
    authority: Authority,
    radios: [Option<Arc<RadioRoute>>; 3],
}

#[derive(Debug)]
struct RadioRoute {
    context: RadioContext,
    recipients: Vec<(String, u64)>,
}

#[derive(Debug, Default)]
pub(super) struct CommittedRadio(Arc<RwLock<Option<Snapshot>>>);

impl Clone for CommittedRadio {
    fn clone(&self) -> Self {
        // A model copy is not another publisher for the live model.
        Self::default()
    }
}

#[derive(Clone, Debug)]
pub struct CommittedRadioReader {
    snapshot: Arc<RwLock<Option<Snapshot>>>,
    fence: DispatchFence,
}

/// The context captured at a press, with its original authority.
#[derive(Clone, Debug)]
pub struct CommittedRadioContext {
    reader: CommittedRadioReader,
    slot: RadioTxSlot,
    authority: Authority,
    radio: Arc<RadioRoute>,
}

impl CommittedRadioContext {
    pub fn radio(&self) -> &RadioContext {
        &self.radio.context
    }

    pub fn binding(&self) -> Option<&Binding> {
        self.authority
            .authenticated
            .then_some(&self.authority.binding)
    }

    pub fn is_current(&self) -> bool {
        self.with_current(|| ()).is_some()
    }

    /// Run a short, nonblocking operation under the current radio authority.
    pub fn with_current<T>(&self, operation: impl FnOnce() -> T) -> Option<T> {
        let snapshot = self.reader.snapshot.try_read().ok()?;
        let current = snapshot.as_ref()?;
        let radio = current.radios[self.slot as usize].as_ref()?;
        if current.authority != self.authority || !Arc::ptr_eq(radio, &self.radio) {
            return None;
        }
        self.reader.with_authority(&self.authority, operation)
    }
}

impl CommittedRadioReader {
    pub fn get(&self, slot: RadioTxSlot) -> Option<CommittedRadioContext> {
        let snapshot = self.snapshot.try_read().ok()?;
        let snapshot = snapshot.as_ref()?;
        let radio = snapshot.radios[slot as usize].as_ref()?.clone();
        self.with_authority(&snapshot.authority, || CommittedRadioContext {
            reader: self.clone(),
            slot,
            authority: snapshot.authority.clone(),
            radio,
        })
    }

    fn with_authority<T>(&self, expected: &Authority, operation: impl FnOnce() -> T) -> Option<T> {
        let current = self.fence.try_lock().ok()?;
        (current.binding == expected.binding
            && current.observation_revision == expected.observation_revision
            && current.player_available == expected.authenticated)
            .then(operation)
    }
}

impl WorldModel {
    pub fn committed_radio_reader(&self) -> CommittedRadioReader {
        CommittedRadioReader {
            snapshot: self.committed_radio.0.clone(),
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
                .map(|(category, recipient)| (category.to_owned(), recipient.id))
                .collect();
            recipients.sort_unstable();
            Some(RadioRoute {
                context,
                recipients,
            })
        });
        let mut committed = self.committed_radio.0.write().expect("committed radio");
        let previous = committed.as_ref().filter(|old| old.authority == authority);
        let mut radios = radios.into_iter();
        let radios = std::array::from_fn(|index| {
            let radio = radios.next().flatten()?;
            match previous.and_then(|old| old.radios[index].as_ref()) {
                Some(old)
                    if old.recipients == radio.recipients
                        && same_radio(&old.context, &radio.context) =>
                {
                    Some(old.clone())
                }
                _ => Some(Arc::new(radio)),
            }
        });
        *committed = Some(Snapshot { authority, radios });
    }

    pub(super) fn withdraw_committed_radio(&self) {
        *self.committed_radio.0.write().expect("committed radio") = None;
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
    use crate::world_model::{CommsRadio, VaicomSnapshot};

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
        assert!(original.is_current());
        model.update_from_vaicom(&radio_snapshot(253.0));
        assert!(!original.is_current());
        let retuned = reader.get(RadioTxSlot::Tx1).unwrap();
        assert_eq!(retuned.radio().frequency_mhz, Some(253.0));
        model.reset_roster_observation();
        assert!(reader.get(RadioTxSlot::Tx1).is_none());
        assert!(!retuned.is_current());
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
        assert!(!original.is_current());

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
