use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use gilrs::{EventType, GamepadId, Gilrs};
use log::{error, info, warn};

use super::gamepad_source::GamepadSource;
use super::handler::{JoystickButton, PttHandler};

#[derive(Debug, Clone)]
pub struct GamepadInfo {
    pub uuid: String,
    pub name: String,
}

pub(super) fn gamepad_info(gilrs: &Gilrs, id: GamepadId) -> GamepadInfo {
    let gp = gilrs.gamepad(id);
    let uuid_bytes = gp.uuid();
    let uuid = format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        uuid_bytes[0], uuid_bytes[1], uuid_bytes[2], uuid_bytes[3],
        uuid_bytes[4], uuid_bytes[5],
        uuid_bytes[6], uuid_bytes[7],
        uuid_bytes[8], uuid_bytes[9],
        uuid_bytes[10], uuid_bytes[11], uuid_bytes[12], uuid_bytes[13], uuid_bytes[14], uuid_bytes[15],
    );
    GamepadInfo {
        uuid,
        name: gp.name().to_string(),
    }
}

fn make_joystick_button(info: &GamepadInfo, button_code: u32) -> JoystickButton {
    JoystickButton {
        device_uuid: Some(info.uuid.clone()),
        device_name: info.name.clone(),
        button_code,
    }
}

/// Spawns a thread that polls gilrs for button events and dispatches
/// them to `PttHandler`. Runs until `stop` is set to `true`.
pub fn start_joystick_listener(
    handler: Arc<PttHandler>,
    stop: Arc<AtomicBool>,
) -> thread::JoinHandle<()> {
    start_source_listener(handler, stop, GamepadSource::default())
}

pub(crate) fn start_source_listener(
    handler: Arc<PttHandler>,
    stop: Arc<AtomicBool>,
    source: GamepadSource,
) -> thread::JoinHandle<()> {
    thread::spawn(move || run_joystick_loop(handler, stop, source))
}

fn run_joystick_loop(handler: Arc<PttHandler>, stop: Arc<AtomicBool>, source: GamepadSource) {
    let mut input = source.input_owner();
    let mut gilrs = match Gilrs::new() {
        Ok(g) => g,
        Err(e) => {
            error!("Failed to initialise gilrs: {e}. Joystick PTT disabled.");
            return;
        }
    };

    for (id, gp) in gilrs.gamepads() {
        input.connect(&gilrs, id);
        info!(
            "Joystick detected: {} (id={:?}, connected={})",
            gp.name(),
            id,
            gp.is_connected()
        );
    }

    while !stop.load(Ordering::Relaxed) {
        loop {
            input.controls(&handler);
            let Some(event) = gilrs.next_event() else {
                break;
            };
            let id = event.id;

            match event.event {
                EventType::ButtonPressed(button, code) => {
                    let info = gamepad_info(&gilrs, id);
                    let button_code = code.into_u32();
                    let joy_btn = make_joystick_button(&info, button_code);
                    let result = input.route_press(&handler, id.into(), event.time, joy_btn);
                    match result {
                        Ok(Some(ch)) => {
                            info!(
                                "PTT pressed: {:?} via {} button {:?} (code {})",
                                ch, info.name, button, button_code
                            );
                        }
                        Ok(None) => {}
                        Err(active) => {
                            warn!(
                                "PTT rejected: {:?} already active (tried {} button {:?})",
                                active, info.name, button
                            );
                        }
                    }
                }

                EventType::ButtonReleased(_button, code) => {
                    let info = gamepad_info(&gilrs, id);
                    let button_code = code.into_u32();
                    let joy_btn = make_joystick_button(&info, button_code);
                    handler.on_joystick_button_up(&joy_btn);
                }

                EventType::Connected => {
                    input.connect(&gilrs, id);
                    let info = gamepad_info(&gilrs, id);
                    info!("Joystick connected: {} (uuid={})", info.name, info.uuid);
                }

                EventType::Disconnected => {
                    input.disconnect(id);
                    let gp = gilrs.gamepad(id);
                    let name = gp.name().to_string();
                    warn!("Joystick disconnected: {}. Releasing active PTT.", name);
                    handler.release_all();
                }

                _ => {}
            }
        }

        thread::sleep(Duration::from_millis(16));
    }

    info!("Joystick listener stopped.");
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ptt::handler::{PttBinding, PttHandler, PttTxSlot};
    use std::sync::Arc;

    // ── Helper factories ──

    fn make_button(device: &str, code: u32) -> JoystickButton {
        JoystickButton {
            device_uuid: Some(format!("uuid-{}", device)),
            device_name: device.to_string(),
            button_code: code,
        }
    }

    fn make_binding(device: &str, code: u32) -> PttBinding {
        PttBinding {
            button: make_button(device, code),
            display_name: format!("{} Button {}", device, code),
        }
    }

    // ── GamepadInfo + make_joystick_button ──

    #[test]
    fn test_make_joystick_button_populates_all_fields() {
        let info = GamepadInfo {
            uuid: "abcd-1234".to_string(),
            name: "Thrustmaster Warthog".to_string(),
        };
        let btn = make_joystick_button(&info, 7);

        assert_eq!(btn.device_uuid, Some("abcd-1234".to_string()));
        assert_eq!(btn.device_name, "Thrustmaster Warthog");
        assert_eq!(btn.button_code, 7);
    }

    #[test]
    fn test_gamepad_info_clone() {
        let info = GamepadInfo {
            uuid: "uuid-123".to_string(),
            name: "Test Pad".to_string(),
        };
        let cloned = info.clone();
        assert_eq!(cloned.uuid, info.uuid);
        assert_eq!(cloned.name, info.name);
    }

    // ── Gilrs initialisation (CI-safe) ──

    #[test]
    fn test_gilrs_init_without_gamepad_does_not_panic() {
        // CI environments may lack udev/gamepad — must not panic either way
        let result = Gilrs::new();
        match result {
            Ok(mut gilrs) => {
                assert!(gilrs.next_event().is_none());
            }
            Err(e) => {
                eprintln!("gilrs init failed (expected on headless CI): {e}");
            }
        }
    }

    // ── Button dispatch via PttHandler ──

    #[test]
    fn test_button_press_dispatches_to_handler() {
        let handler = PttHandler::new();
        let btn = make_button("Warthog", 5);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));

        let result = handler.on_joystick_button_down(&btn);
        assert_eq!(result, Ok(Some(PttTxSlot::TX1)));
        assert!(handler.is_pressed());
        assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
    }

    #[test]
    fn test_button_release_dispatches_to_handler() {
        let handler = PttHandler::new();
        let btn = make_button("Warthog", 5);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));

        handler.on_joystick_button_down(&btn).unwrap();
        handler.on_joystick_button_up(&btn);
        assert!(!handler.is_pressed());
        assert!(handler.active_channel().is_none());
    }

    // ── Disconnect handling ──

    #[test]
    fn test_disconnect_releases_active_ptt() {
        let handler = PttHandler::new();
        let btn = make_button("Warthog", 5);
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));

        handler.on_joystick_button_down(&btn).unwrap();
        assert!(handler.is_pressed());

        handler.release_all();
        assert!(!handler.is_pressed());
        assert!(handler.active_channel().is_none());
    }

    #[test]
    fn test_disconnect_without_active_ptt_is_noop() {
        let handler = PttHandler::new();
        handler.release_all();
        assert!(!handler.is_pressed());
    }

    // ── Listening mode ──

    #[test]
    fn test_listening_mode_captures_button() {
        let handler = PttHandler::new();
        handler.start_listening(PttTxSlot::TX2);

        let btn = make_button("Virpil", 3);
        let result = handler.on_joystick_button_down(&btn);

        assert_eq!(result, Ok(None));
        assert!(!handler.is_listening());

        let captured = handler.try_get_captured_binding();
        assert!(captured.is_some());
        let captured = captured.unwrap();
        assert_eq!(captured.channel, PttTxSlot::TX2);
        assert_eq!(captured.binding.button.device_name, "Virpil");
        assert_eq!(captured.binding.button.button_code, 3);
        assert!(captured.binding.button.device_uuid.is_some());
    }

    #[test]
    fn test_listening_mode_does_not_activate_channel() {
        let handler = PttHandler::new();
        handler.start_listening(PttTxSlot::TX3);

        let btn = make_button("Warthog", 0);
        handler.on_joystick_button_down(&btn).unwrap();

        assert!(!handler.is_pressed());
        assert!(handler.active_channel().is_none());
    }

    #[test]
    fn test_listening_mode_auto_stops_after_capture() {
        let handler = PttHandler::new();
        handler.start_listening(PttTxSlot::TX4);
        assert!(handler.is_listening());

        let btn = make_button("Warthog", 1);
        handler.on_joystick_button_down(&btn).unwrap();

        assert!(!handler.is_listening());
        assert!(handler.listening_channel().is_none());
    }

    // ── Multi-device ──

    #[test]
    fn test_different_devices_independently_bind() {
        let handler = PttHandler::new();
        handler.set_binding(PttTxSlot::TX1, Some(make_binding("Warthog", 5)));
        handler.set_binding(PttTxSlot::TX2, Some(make_binding("Virpil", 3)));

        let warthog_btn = make_button("Warthog", 5);
        let virpil_btn = make_button("Virpil", 3);

        let r = handler.on_joystick_button_down(&warthog_btn);
        assert_eq!(r, Ok(Some(PttTxSlot::TX1)));

        let r = handler.on_joystick_button_down(&virpil_btn);
        assert_eq!(r, Err(PttTxSlot::TX1));

        handler.on_joystick_button_up(&warthog_btn);
        let r = handler.on_joystick_button_down(&virpil_btn);
        assert_eq!(r, Ok(Some(PttTxSlot::TX2)));
    }

    // ── Stop flag ──

    #[test]
    fn test_stop_flag_terminates_listener_thread() {
        let handler = Arc::new(PttHandler::new());
        let stop = Arc::new(AtomicBool::new(false));

        stop.store(true, Ordering::Relaxed);

        let handle = start_joystick_listener(handler, stop);
        let result = handle.join();
        assert!(result.is_ok(), "Joystick listener thread panicked");
    }
}
