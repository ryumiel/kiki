pub mod handler;
pub mod raw_input;

pub use handler::{PttBinding, PttBindingType, PttEvent, PttHandler, PttState};
#[cfg(windows)]
pub use raw_input::start_raw_input_listener;

#[cfg(target_os = "linux")]
pub fn start_evdev_listener(handler: std::sync::Arc<PttHandler>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        // TODO: Implement in Task 5
        let _ = handler; // Silence unused warning
    })
}
