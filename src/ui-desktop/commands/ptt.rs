use crate::AppState;
use crate::ptt::{CapturedBinding, PttBinding, PttState, PttTxSlot};
use jarvis_platform::settings;
use std::time::{Duration, Instant};
use tauri::State;

#[derive(serde::Serialize, Clone)]
pub struct SlotRecipient {
    pub callsign: String,
    pub category: String,
}

#[derive(serde::Serialize, Clone)]
pub struct PttSlotInfo {
    pub slot: PttTxSlot,
    pub label: String,
    pub radio_name: Option<String>,
    pub frequency_mhz: Option<f64>,
    pub recipients: Vec<SlotRecipient>,
}

#[tauri::command]
pub fn get_ptt_state(state: State<AppState>) -> PttState {
    state.ptt_handler.get_state()
}

#[tauri::command]
pub async fn get_ptt_slot_info(state: State<'_, AppState>) -> Result<Vec<PttSlotInfo>, String> {
    let model = state.world_model.read().await;

    let radios = model.comms.as_ref().map(|c| &c.radios).cloned().unwrap_or_default();

    let make_radio_slot = |slot: PttTxSlot, radio_idx: Option<usize>, fallback: &str| -> PttSlotInfo {
        match radio_idx {
            Some(idx) => {
                let rctx = model.resolve_radio_context(idx);
                PttSlotInfo {
                    slot,
                    label: rctx.radio_name.clone().unwrap_or_else(|| fallback.to_string()),
                    radio_name: rctx.radio_name.clone(),
                    frequency_mhz: rctx.frequency_mhz,
                    recipients: rctx
                        .recipients_on_frequency
                        .iter()
                        .map(|(cs, cat)| SlotRecipient {
                            callsign: cs.clone(),
                            category: cat.clone(),
                        })
                        .collect(),
                }
            }
            None => PttSlotInfo {
                slot,
                label: fallback.to_string(),
                radio_name: None,
                frequency_mhz: None,
                recipients: vec![],
            },
        }
    };

    let slots = vec![
        make_radio_slot(PttTxSlot::TX1, if !radios.is_empty() { Some(0) } else { None }, "Radio 1"),
        make_radio_slot(PttTxSlot::TX2, if radios.len() > 1 { Some(1) } else { None }, "Radio 2"),
        make_radio_slot(PttTxSlot::TX3, if radios.len() > 2 { Some(2) } else { None }, "Radio 3"),
        PttSlotInfo {
            slot: PttTxSlot::TX4,
            label: "System+Agent".to_string(),
            radio_name: None,
            frequency_mhz: None,
            recipients: vec![SlotRecipient {
                callsign: "Jarvis".to_string(),
                category: "System".to_string(),
            }],
        },
    ];
    Ok(slots)
}

#[tauri::command]
pub fn set_ptt_binding(state: State<AppState>, channel: PttTxSlot, binding: Option<PttBinding>) {
    let binding_for_settings = binding.clone();
    state.ptt_handler.set_binding(channel, binding);

    if let Err(error) = (|| -> Result<(), String> {
        let mut current_settings = settings::get_settings()?;
        crate::apply_ptt_binding_to_settings(&mut current_settings, channel, binding_for_settings);
        settings::save_settings(current_settings)
    })() {
        eprintln!("[PTT] Failed to persist PTT binding: {}", error);
    }
}

#[tauri::command]
pub fn start_ptt_listening(state: State<AppState>, channel: PttTxSlot) {
    state.ptt_handler.start_listening(channel);
}

#[tauri::command]
pub fn stop_ptt_listening(state: State<AppState>) {
    state.ptt_handler.stop_listening();
}

#[tauri::command]
pub fn poll_captured_binding(state: State<AppState>) -> Option<CapturedBinding> {
    state.ptt_handler.try_get_captured_binding()
}

#[tauri::command]
pub fn simulate_ptt(state: State<AppState>, channel: PttTxSlot, pressed: bool) -> Result<(), String> {
    if pressed {
        state
            .ptt_handler
            .simulate_press(channel)
            .map_err(|active| format!("Channel {:?} already active", active))?;
    } else {
        state.ptt_handler.simulate_release(channel);
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub struct PttSmokeResult {
    channel: PttTxSlot,
    hold_ms: u64,
    elapsed_ms: u64,
    session_active_after_release: bool,
}

#[tauri::command]
pub async fn run_ptt_smoke(
    state: State<'_, AppState>,
    channel: PttTxSlot,
    hold_ms: Option<u64>,
) -> Result<PttSmokeResult, String> {
    let hold_ms = hold_ms.unwrap_or(1200).clamp(100, 10_000);
    let started = Instant::now();

    state
        .ptt_handler
        .simulate_press(channel)
        .map_err(|active| format!("Channel {:?} already active", active))?;

    tokio::time::sleep(Duration::from_millis(hold_ms)).await;
    state.ptt_handler.simulate_release(channel);

    tokio::time::sleep(Duration::from_millis(250)).await;

    Ok(PttSmokeResult {
        channel,
        hold_ms,
        elapsed_ms: started.elapsed().as_millis() as u64,
        session_active_after_release: state.speech_handle.is_session_active(),
    })
}
