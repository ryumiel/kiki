use naval_aviation_core::world_model::{ActiveTx, RadioContext, WorldModel};

use super::super::channel::{PttChannelContext, RecipientType};
use super::super::PttTxSlot;

pub(crate) struct PttPressContext {
    pub(crate) bridge_context: PttChannelContext,
    pub(crate) radio_ctx: Option<RadioContext>,
    pub(crate) has_listener: bool,
}

pub(crate) async fn resolve_press_context(
    channel: PttTxSlot,
    world_model: &tokio::sync::RwLock<WorldModel>,
) -> PttPressContext {
    let (bridge_context, radio_ctx) = match channel {
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let radio_index = match channel {
                PttTxSlot::TX1 => 0usize,
                PttTxSlot::TX2 => 1,
                PttTxSlot::TX3 => 2,
                _ => unreachable!(),
            };
            let rctx = {
                let model = world_model.read().await;
                model.resolve_radio_context(radio_index)
            };
            let bridge_ctx = PttChannelContext {
                channel,
                radio_name: rctx.radio_name.clone(),
                frequency_mhz: rctx.frequency_mhz,
                recipient: rctx.recipient.clone(),
                recipient_category: rctx.recipient_category.clone(),
                recipient_type: if rctx.is_intercom {
                    RecipientType::Ics
                } else {
                    RecipientType::Radio
                },
            };
            (bridge_ctx, Some(rctx))
        }
        PttTxSlot::TX4 => {
            let sys_ctx = RadioContext {
                radio_index: 0,
                radio_name: None,
                frequency_mhz: None,
                player_callsign: None,
                recipient: Some("Jarvis".to_string()),
                recipient_category: Some("System".to_string()),
                recipients_on_frequency: vec![("Jarvis".to_string(), "System".to_string())],
                is_intercom: false,
            };
            (create_stub_channel_context(channel), Some(sys_ctx))
        }
    };

    let has_listener = match (&bridge_context.recipient_type, &radio_ctx) {
        (RecipientType::Radio | RecipientType::Ics, Some(rctx)) => rctx.has_listener(),
        _ => has_listener_stub(&bridge_context),
    };

    PttPressContext {
        bridge_context,
        radio_ctx,
        has_listener,
    }
}

pub(crate) async fn resolve_release_radio_context(
    channel: PttTxSlot,
    world_model: &tokio::sync::RwLock<WorldModel>,
) -> Option<RadioContext> {
    match channel {
        PttTxSlot::TX1 | PttTxSlot::TX2 | PttTxSlot::TX3 => {
            let radio_index = match channel {
                PttTxSlot::TX1 => 0usize,
                PttTxSlot::TX2 => 1,
                PttTxSlot::TX3 => 2,
                _ => unreachable!(),
            };
            let model = world_model.read().await;
            let rctx = model.resolve_radio_context(radio_index);
            Some(rctx)
        }
        PttTxSlot::TX4 => None,
    }
}

pub(crate) fn active_tx_for_slot(channel: PttTxSlot) -> ActiveTx {
    match channel {
        PttTxSlot::TX1 => ActiveTx::Radio(0),
        PttTxSlot::TX2 => ActiveTx::Radio(1),
        PttTxSlot::TX3 => ActiveTx::Radio(2),
        PttTxSlot::TX4 => ActiveTx::None,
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

    #[test]
    fn active_tx_mapping_matches_slots() {
        assert_eq!(active_tx_for_slot(PttTxSlot::TX1), ActiveTx::Radio(0));
        assert_eq!(active_tx_for_slot(PttTxSlot::TX2), ActiveTx::Radio(1));
        assert_eq!(active_tx_for_slot(PttTxSlot::TX3), ActiveTx::Radio(2));
        assert_eq!(active_tx_for_slot(PttTxSlot::TX4), ActiveTx::None);
    }

    #[test]
    fn stub_listener_is_true_for_system_agent() {
        let stub = create_stub_channel_context(PttTxSlot::TX4);
        assert!(has_listener_stub(&stub));
    }
}
