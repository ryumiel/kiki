//! Linux evdev PTT input capture.
//!
//! Enumerates `/dev/input/event*` devices and captures keyboard/mouse events,
//! translating evdev key codes to Windows VK codes at the boundary so the
//! `PttHandler` interface remains platform-agnostic.

use std::os::unix::io::AsRawFd;
use std::sync::Arc;
use std::thread;

use nix::libc;

use super::handler::PttHandler;

/// Translate an evdev key code to Windows Virtual-Key code.
///
/// Reference: <https://www.kernel.org/doc/Documentation/input/event-codes.txt>
/// and Windows VK constants from `<winuser.h>`.
fn evdev_key_to_vk(code: u16) -> Option<u32> {
    match code {
        1 => Some(0x1B),        // KEY_ESC → VK_ESCAPE
        14 => Some(0x08),       // KEY_BACKSPACE → VK_BACK
        15 => Some(0x09),       // KEY_TAB → VK_TAB
        28 => Some(0x0D),       // KEY_ENTER → VK_RETURN
        57 => Some(0x20),       // KEY_SPACE → VK_SPACE
        58 => Some(0x14),       // KEY_CAPSLOCK → VK_CAPITAL
        42 | 54 => Some(0x10),  // KEY_LEFTSHIFT|RIGHTSHIFT → VK_SHIFT
        29 | 97 => Some(0x11),  // KEY_LEFTCTRL|RIGHTCTRL → VK_CONTROL
        56 | 100 => Some(0x12), // KEY_LEFTALT|RIGHTALT → VK_MENU

        2..=10 => Some(0x30 + (code - 1) as u32), // KEY_1..KEY_9 → VK_1..VK_9
        11 => Some(0x30),                         // KEY_0 → VK_0

        16 => Some(0x51), // KEY_Q → VK_Q
        17 => Some(0x57), // KEY_W → VK_W
        18 => Some(0x45), // KEY_E → VK_E
        19 => Some(0x52), // KEY_R → VK_R
        20 => Some(0x54), // KEY_T → VK_T
        21 => Some(0x59), // KEY_Y → VK_Y
        22 => Some(0x55), // KEY_U → VK_U
        23 => Some(0x49), // KEY_I → VK_I
        24 => Some(0x4F), // KEY_O → VK_O
        25 => Some(0x50), // KEY_P → VK_P
        30 => Some(0x41), // KEY_A → VK_A
        31 => Some(0x53), // KEY_S → VK_S
        32 => Some(0x44), // KEY_D → VK_D
        33 => Some(0x46), // KEY_F → VK_F
        34 => Some(0x47), // KEY_G → VK_G
        35 => Some(0x48), // KEY_H → VK_H
        36 => Some(0x4A), // KEY_J → VK_J
        37 => Some(0x4B), // KEY_K → VK_K
        38 => Some(0x4C), // KEY_L → VK_L
        44 => Some(0x5A), // KEY_Z → VK_Z
        45 => Some(0x58), // KEY_X → VK_X
        46 => Some(0x43), // KEY_C → VK_C
        47 => Some(0x56), // KEY_V → VK_V
        48 => Some(0x42), // KEY_B → VK_B
        49 => Some(0x4E), // KEY_N → VK_N
        50 => Some(0x4D), // KEY_M → VK_M

        59..=68 => Some(0x70 + (code - 59) as u32), // KEY_F1..KEY_F10 → VK_F1..VK_F10
        87 => Some(0x7A),                           // KEY_F11 → VK_F11
        88 => Some(0x7B),                           // KEY_F12 → VK_F12

        41 => Some(0xC0), // KEY_GRAVE → VK_OEM_3
        12 => Some(0xBD), // KEY_MINUS → VK_OEM_MINUS
        13 => Some(0xBB), // KEY_EQUAL → VK_OEM_PLUS
        26 => Some(0xDB), // KEY_LEFTBRACE → VK_OEM_4
        27 => Some(0xDD), // KEY_RIGHTBRACE → VK_OEM_6
        43 => Some(0xDC), // KEY_BACKSLASH → VK_OEM_5
        39 => Some(0xBA), // KEY_SEMICOLON → VK_OEM_1
        40 => Some(0xDE), // KEY_APOSTROPHE → VK_OEM_7
        51 => Some(0xBC), // KEY_COMMA → VK_OEM_COMMA
        52 => Some(0xBE), // KEY_DOT → VK_OEM_PERIOD
        53 => Some(0xBF), // KEY_SLASH → VK_OEM_2

        102 => Some(0x24), // KEY_HOME → VK_HOME
        107 => Some(0x23), // KEY_END → VK_END
        104 => Some(0x21), // KEY_PAGEUP → VK_PRIOR
        109 => Some(0x22), // KEY_PAGEDOWN → VK_NEXT
        111 => Some(0x2E), // KEY_DELETE → VK_DELETE
        110 => Some(0x2D), // KEY_INSERT → VK_INSERT

        103 => Some(0x26), // KEY_UP → VK_UP
        108 => Some(0x28), // KEY_DOWN → VK_DOWN
        105 => Some(0x25), // KEY_LEFT → VK_LEFT
        106 => Some(0x27), // KEY_RIGHT → VK_RIGHT

        69 => Some(0x90), // KEY_NUMLOCK → VK_NUMLOCK
        70 => Some(0x91), // KEY_SCROLLLOCK → VK_SCROLL

        _ => None,
    }
}

fn evdev_button_to_mouse(code: u16) -> Option<u32> {
    match code {
        0x113 => Some(4), // BTN_SIDE → Mouse4
        0x114 => Some(5), // BTN_EXTRA → Mouse5
        _ => None,
    }
}

fn is_mouse_button(code: u16) -> bool {
    (0x110..=0x11F).contains(&code)
}

/// Spawn a background thread that reads evdev input events and dispatches them
/// to the given `PttHandler`, mirroring `start_raw_input_listener` on Windows.
///
/// Evdev key codes are translated to Windows VK codes at the boundary so that
/// `PttHandler` remains platform-agnostic.  If no suitable devices are found
/// (e.g. permission denied on `/dev/input`) the thread logs a warning and
/// exits gracefully.
pub fn start_evdev_listener(handler: Arc<PttHandler>) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        if let Err(e) = run_evdev_loop(handler) {
            eprintln!("evdev listener exited: {e}");
        }
    })
}

fn collect_input_devices() -> Vec<evdev::Device> {
    let mut devices = Vec::new();

    for (_path, device) in evdev::enumerate() {
        let has_relevant_keys = device.supported_keys().map_or(false, |keys| {
            keys.contains(evdev::Key::KEY_ESC) || keys.contains(evdev::Key::BTN_SIDE)
        });
        if has_relevant_keys {
            devices.push(device);
        }
    }

    devices
}

fn run_evdev_loop(handler: Arc<PttHandler>) -> Result<(), String> {
    let mut devices = collect_input_devices();

    if devices.is_empty() {
        eprintln!(
            "evdev: no suitable input devices found — \
             check /dev/input permissions (user must be in 'input' group)"
        );
        return Ok(());
    }

    eprintln!("evdev listener started on {} device(s)", devices.len());

    for dev in &mut devices {
        let fd = dev.as_raw_fd();
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFL);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
    }

    loop {
        let mut had_events = false;

        for device in &mut devices {
            match device.fetch_events() {
                Ok(events) => {
                    for ev in events {
                        if ev.event_type() != evdev::EventType::KEY {
                            continue;
                        }

                        let code = ev.code();
                        let value = ev.value();

                        if is_mouse_button(code) {
                            if let Some(button) = evdev_button_to_mouse(code) {
                                match value {
                                    1 => handler.on_mouse_down(button),
                                    0 => handler.on_mouse_up(button),
                                    _ => {}
                                }
                            }
                        } else if let Some(vk) = evdev_key_to_vk(code) {
                            match value {
                                1 => handler.on_key_down(vk),
                                0 => handler.on_key_up(vk),
                                _ => {}
                            }
                        }
                        had_events = true;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => {
                    log::warn!("evdev: error reading events: {e}");
                }
            }
        }

        if !had_events {
            thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_evdev_key_code_to_vk() {
        assert_eq!(evdev_key_to_vk(63), Some(0x74)); // KEY_F5 → VK_F5
        assert_eq!(evdev_key_to_vk(1), Some(0x1B));
        assert_eq!(evdev_key_to_vk(57), Some(0x20));
        assert_eq!(evdev_key_to_vk(28), Some(0x0D));
        assert_eq!(evdev_key_to_vk(15), Some(0x09));

        assert_eq!(evdev_key_to_vk(42), Some(0x10));
        assert_eq!(evdev_key_to_vk(54), Some(0x10));
        assert_eq!(evdev_key_to_vk(29), Some(0x11));
        assert_eq!(evdev_key_to_vk(56), Some(0x12));

        assert_eq!(evdev_key_to_vk(59), Some(0x70));
        assert_eq!(evdev_key_to_vk(68), Some(0x79));
        assert_eq!(evdev_key_to_vk(87), Some(0x7A));
        assert_eq!(evdev_key_to_vk(88), Some(0x7B));

        assert_eq!(evdev_key_to_vk(2), Some(0x31));
        assert_eq!(evdev_key_to_vk(11), Some(0x30));

        assert_eq!(evdev_key_to_vk(16), Some(0x51));
        assert_eq!(evdev_key_to_vk(30), Some(0x41));
        assert_eq!(evdev_key_to_vk(44), Some(0x5A));

        assert_eq!(evdev_key_to_vk(41), Some(0xC0));

        assert_eq!(evdev_key_to_vk(9999), None);
    }

    #[test]
    fn test_evdev_mouse_button_to_vk() {
        assert_eq!(evdev_button_to_mouse(0x113), Some(4));
        assert_eq!(evdev_button_to_mouse(0x114), Some(5));
        assert_eq!(evdev_button_to_mouse(0x110), None);
        assert_eq!(evdev_button_to_mouse(0xFFFF), None);
    }

    #[test]
    fn test_is_mouse_button() {
        assert!(is_mouse_button(0x110));
        assert!(is_mouse_button(0x113));
        assert!(is_mouse_button(0x114));
        assert!(is_mouse_button(0x11F));
        assert!(!is_mouse_button(0x10F));
        assert!(!is_mouse_button(0x120));
        assert!(!is_mouse_button(1));
    }

    #[test]
    fn test_start_evdev_listener_returns_handle() {
        let handler = Arc::new(PttHandler::new());
        let handle = start_evdev_listener(handler);
        assert!(!handle.is_finished());
    }
}
