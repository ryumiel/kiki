pub mod aircraft_store;
pub mod channel;
pub mod event_loop;
pub mod feedback_event;
pub mod handler;

#[cfg(all(feature = "gamepad", windows))]
mod controller_name;
#[cfg(feature = "gamepad")]
pub(crate) mod gamepad_source;
#[cfg(feature = "gamepad")]
pub mod joystick;
#[cfg(feature = "gamepad")]
pub(crate) use joystick::start_source_listener;

pub use aircraft_store::{
    ptt_bindings_to_config, ptt_config_to_bindings, AircraftPttStore, SharedAircraftPttStore,
};
pub use handler::{
    CapturedBinding, JoystickButton, PttBinding, PttEvent, PttHandler, PttState, PttTxSlot,
};

#[cfg(feature = "gamepad")]
pub use joystick::start_joystick_listener;

/// No-op joystick listener when the `gamepad` feature is disabled.
#[cfg(not(feature = "gamepad"))]
pub fn start_joystick_listener(
    _handler: std::sync::Arc<PttHandler>,
    _stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> std::thread::JoinHandle<()> {
    log::info!("[ptt] Gamepad support disabled — joystick listener is a no-op");
    std::thread::spawn(|| {})
}
