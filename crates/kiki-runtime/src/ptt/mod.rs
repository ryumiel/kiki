pub mod channel;
pub mod event_loop;
pub mod feedback_event;
pub mod handler;

#[cfg(feature = "gamepad")]
pub mod joystick;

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
