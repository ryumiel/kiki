use kiki_api::world_model::{ActiveTx, RadioContext, RadioTxSlot, WorldModel};
#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
use kiki_api::world_model::{CommittedRadioContext, CommittedRadioReader};

use super::super::channel::{PttChannelContext, RecipientType};
use super::super::PttTxSlot;

#[derive(Clone, Debug)]
pub(crate) struct PttPressContext {
    pub(crate) binding: Option<kiki_core::mission_context::Binding>,
    pub(crate) channel_context: PttChannelContext,
    pub(crate) radio_ctx: Option<RadioContext>,
    pub(crate) has_listener: bool,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) committed: Option<CommittedRadioContext>,
}

fn radio_slot(channel: PttTxSlot) -> Option<RadioTxSlot> {
    match channel {
        PttTxSlot::TX1 => Some(RadioTxSlot::Tx1),
        PttTxSlot::TX2 => Some(RadioTxSlot::Tx2),
        PttTxSlot::TX3 => Some(RadioTxSlot::Tx3),
        PttTxSlot::TX4 => None,
    }
}

#[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
pub(crate) fn resolve_committed_press(
    channel: PttTxSlot,
    reader: &CommittedRadioReader,
) -> Option<PttPressContext> {
    let committed = reader.get(radio_slot(channel)?)?;
    let mut press = radio_press(
        channel,
        committed.radio().clone(),
        committed.binding().cloned(),
    );
    press.committed = Some(committed);
    Some(press)
}

fn radio_press(
    channel: PttTxSlot,
    radio: RadioContext,
    binding: Option<kiki_core::mission_context::Binding>,
) -> PttPressContext {
    PttPressContext {
        channel_context: PttChannelContext {
            channel,
            radio_name: radio.radio_name.clone(),
            frequency_mhz: radio.frequency_mhz,
            recipient: radio.recipient.clone(),
            recipient_category: radio.recipient_category.clone(),
            recipient_type: if radio.is_intercom {
                RecipientType::Ics
            } else {
                RecipientType::Radio
            },
        },
        binding,
        has_listener: radio.has_listener(),
        radio_ctx: Some(radio),
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        committed: None,
    }
}

pub(crate) async fn resolve_press_context(
    channel: PttTxSlot,
    world_model: &tokio::sync::RwLock<WorldModel>,
) -> PttPressContext {
    if channel == PttTxSlot::TX4 {
        return resolve_press_context_from_model(channel, None);
    }
    let model = world_model.read().await;
    resolve_press_context_from_model(channel, Some(&model))
}

pub(crate) fn resolve_press_context_from_model(
    channel: PttTxSlot,
    model: Option<&WorldModel>,
) -> PttPressContext {
    if let Some(slot) = radio_slot(channel) {
        let model = model.expect("radio context requires a world snapshot");
        return radio_press(
            channel,
            model.radio_for_tx_slot(slot),
            model
                .context
                .player_available()
                .then(|| model.context.lifecycle.binding()),
        );
    }
    let channel_context = create_stub_channel_context(channel);
    PttPressContext {
        has_listener: has_listener_stub(&channel_context),
        channel_context,
        binding: None,
        radio_ctx: Some(RadioContext {
            radio_index: 0,
            radio_name: None,
            frequency_mhz: None,
            player_callsign: None,
            recipient: Some("Kiki".to_string()),
            recipient_category: Some("System".to_string()),
            recipients_on_frequency: vec![("Kiki".to_string(), "System".to_string())],
            is_intercom: false,
        }),
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        committed: None,
    }
}

pub(crate) async fn resolve_release_radio_context(
    channel: PttTxSlot,
    world_model: &tokio::sync::RwLock<WorldModel>,
) -> Option<(RadioContext, Vec<(String, u64)>)> {
    match channel {
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let model = world_model.read().await;
            let radio = model.radio_for_tx_slot(radio_slot(channel).unwrap());
            let flight_units = model
                .recipients_for_tx(ActiveTx::Radio(radio.radio_index))
                .into_iter()
                .filter(|(category, _)| category.eq_ignore_ascii_case("Flight"))
                .map(|(_, member)| (member.callsign.clone(), member.id))
                .collect();
            Some((radio, flight_units))
        }
        PttTxSlot::TX4 => None,
    }
}

/// Resolve the `ActiveTx` for a PTT slot.
///
/// When an aircraft definition is available, finds the correct radio array
/// index by matching the slot's device ID against `CommsRadio.device_id`,
/// returning `ActiveTx::Radio(correct_index)`.  Falls back to positional
/// indexing when no definition is loaded or the device ID is not present.
pub(crate) async fn active_tx_for_slot(
    channel: PttTxSlot,
    world_model: &tokio::sync::RwLock<WorldModel>,
) -> ActiveTx {
    match channel {
        PttTxSlot::TX4 => ActiveTx::None,
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let (slot_name, positional_index) = match channel {
                PttTxSlot::TX1 => ("tx1", 0usize),
                PttTxSlot::TX2 => ("tx2", 1),
                PttTxSlot::TX3 => ("tx3", 2),
                _ => unreachable!(),
            };
            let model = world_model.read().await;
            if let Some(def) = model.aircraft_definition.as_ref() {
                if let Some(device_id) = def.resolve_tx_device_id(slot_name) {
                    if let Some(comms) = model.comms.as_ref() {
                        if let Some(idx) = comms
                            .radios
                            .iter()
                            .position(|r| r.device_id == Some(device_id))
                        {
                            return ActiveTx::Radio(idx);
                        }
                    }
                }
            }
            ActiveTx::Radio(positional_index)
        }
    }
}

pub(crate) fn create_stub_channel_context(channel: PttTxSlot) -> PttChannelContext {
    match channel {
        PttTxSlot::TX4 => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::SystemAgent,
        },
        _ => PttChannelContext {
            channel,
            radio_name: None,
            frequency_mhz: None,
            recipient: None,
            recipient_category: None,
            recipient_type: RecipientType::Radio,
        },
    }
}

pub(crate) fn has_listener_stub(context: &PttChannelContext) -> bool {
    match context.recipient_type {
        RecipientType::SystemAgent => true,
        RecipientType::Radio | RecipientType::Ics => context.recipient.is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_api::world_model::{CommsRadio, CommsState};
    use kiki_core::aircraft::AircraftDefinition;

    #[test]
    fn stub_listener_is_true_for_system_agent() {
        let stub = create_stub_channel_context(PttTxSlot::TX4);
        assert!(has_listener_stub(&stub));
    }

    #[tokio::test]
    async fn active_tx_for_slot_positional_fallback() {
        let model = tokio::sync::RwLock::new(WorldModel::default());
        assert_eq!(
            active_tx_for_slot(PttTxSlot::TX1, &model).await,
            ActiveTx::Radio(0)
        );
        assert_eq!(
            active_tx_for_slot(PttTxSlot::TX2, &model).await,
            ActiveTx::Radio(1)
        );
        assert_eq!(
            active_tx_for_slot(PttTxSlot::TX3, &model).await,
            ActiveTx::Radio(2)
        );
        assert_eq!(
            active_tx_for_slot(PttTxSlot::TX4, &model).await,
            ActiveTx::None
        );
    }

    /// Build a WorldModel with F-14 aircraft definition and radios in non-positional order:
    /// index 0 = ICS (device 2), index 1 = UHF (device 3), index 2 = VHF (device 4).
    fn make_f14_world_model() -> WorldModel {
        let mut model = WorldModel::default();
        let def = AircraftDefinition::load("F-14B").expect("F-14B should match definition");
        model.aircraft_definition = Some(def);
        let comms = CommsState {
            radios: vec![
                CommsRadio {
                    name: "ICS".to_string(),
                    frequency_mhz: 0.0,
                    modulation: None,
                    volume: None,
                    guard: None,
                    intercom: Some(true),
                    device_id: Some(2),
                },
                CommsRadio {
                    name: "AN/ARC-159".to_string(),
                    frequency_mhz: 251.0,
                    modulation: Some("AM".to_string()),
                    volume: None,
                    guard: None,
                    intercom: None,
                    device_id: Some(3),
                },
                CommsRadio {
                    name: "VHF/UHF ARC-182".to_string(),
                    frequency_mhz: 132.55,
                    modulation: Some("AM".to_string()),
                    volume: None,
                    guard: None,
                    intercom: None,
                    device_id: Some(4),
                },
            ],
            ..CommsState::default()
        };
        model.comms = Some(comms);
        model
    }

    #[tokio::test]
    async fn active_tx_for_slot_uses_device_id_for_f14() {
        let model = tokio::sync::RwLock::new(make_f14_world_model());
        // TX1 should resolve to index 1 (UHF, device 3), not index 0 (ICS)
        assert_eq!(
            active_tx_for_slot(PttTxSlot::TX1, &model).await,
            ActiveTx::Radio(1)
        );
        // TX2 should resolve to index 2 (VHF, device 4)
        assert_eq!(
            active_tx_for_slot(PttTxSlot::TX2, &model).await,
            ActiveTx::Radio(2)
        );
        // TX4 always None
        assert_eq!(
            active_tx_for_slot(PttTxSlot::TX4, &model).await,
            ActiveTx::None
        );
    }

    #[tokio::test]
    async fn resolve_press_context_tx1_resolves_to_uhf_not_ics() {
        let model = tokio::sync::RwLock::new(make_f14_world_model());
        let ctx = resolve_press_context(PttTxSlot::TX1, &model).await;

        let rctx = ctx.radio_ctx.expect("should have radio context");
        assert_eq!(
            rctx.radio_name.as_deref(),
            Some("AN/ARC-159"),
            "TX1 must resolve to UHF radio, not ICS"
        );
        assert!(!rctx.is_intercom, "TX1 must not be intercom");
    }

    #[tokio::test]
    async fn resolve_press_context_tx3_resolves_to_f14_ics() {
        let model = tokio::sync::RwLock::new(make_f14_world_model());
        let ctx = resolve_press_context(PttTxSlot::TX3, &model).await;

        let mut radio = ctx.radio_ctx.expect("TX3 should have a radio context");
        let world = model.read().await;
        let radios = &world.comms.as_ref().unwrap().radios;
        assert_eq!(radios[radio.radio_index].device_id, Some(2));
        assert_eq!(radio.radio_name.as_deref(), Some("ICS"));
        assert!(radio.is_intercom);
        assert_eq!(ctx.channel_context.recipient_type, RecipientType::Ics);
        assert!(ctx.has_listener);

        // WorldModel supplies Jester and Ground Crew for ICS. Exercise the
        // press decision again with only the intercom flag providing a listener.
        radio.recipients_on_frequency.clear();
        radio.recipient = None;
        radio.recipient_category = None;
        let empty = radio_press(PttTxSlot::TX3, radio, ctx.binding);
        assert!(empty.has_listener);
    }

    #[tokio::test]
    async fn resolve_release_radio_context_tx1_resolves_to_uhf() {
        let model = tokio::sync::RwLock::new(make_f14_world_model());
        let (rctx, _) = resolve_release_radio_context(PttTxSlot::TX1, &model)
            .await
            .expect("should have radio context");

        assert_eq!(rctx.radio_name.as_deref(), Some("AN/ARC-159"));
        assert!(!rctx.is_intercom);
    }
}
