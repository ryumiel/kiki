#![deny(unsafe_op_in_unsafe_fn)]

pub mod angular_sizing;
pub mod atlas;
pub mod config;
pub mod layout;
pub mod preview;
pub mod protocol;
pub mod publisher;
#[cfg(windows)]
pub mod shmem;
pub mod theme;
pub mod triple_buffer;
pub mod widgets;
pub mod zone_layout;

pub fn spike_marker() -> &'static str {
    "vr-compositor-spike"
}
