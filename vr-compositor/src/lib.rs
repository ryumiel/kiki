#![deny(unsafe_op_in_unsafe_fn)]

pub mod layout;
pub mod protocol;
pub mod triple_buffer;

pub fn spike_marker() -> &'static str {
    "vr-compositor-spike"
}
