use std::sync::Arc;
use std::thread;

use super::handler::PttHandler;

pub fn start_raw_input_listener(
    #[allow(unused_variables)] handler: Arc<PttHandler>,
) -> thread::JoinHandle<()> {
    thread::spawn(move || {
        #[cfg(windows)]
        {
            if let Err(error) = run_message_loop(handler) {
                eprintln!("Raw input listener failed: {error}");
            }
        }
    })
}

#[cfg(windows)]
mod windows_raw_input {
    use std::cell::RefCell;
    use std::sync::Arc;

    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::{
        GetRawInputData, RegisterRawInputDevices, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTHEADER, RAW_INPUT_DATA_COMMAND_FLAGS, RIDEV_INPUTSINK,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, RegisterClassW,
        TranslateMessage, HWND_MESSAGE, MSG, WM_INPUT, WNDCLASSW,
    };

    use super::super::handler::PttHandler;

    const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
    const HID_USAGE_MOUSE: u16 = 0x02;
    const HID_USAGE_KEYBOARD: u16 = 0x06;

    const RI_MOUSE_BUTTON_4_DOWN: u16 = 0x0040;
    const RI_MOUSE_BUTTON_4_UP: u16 = 0x0080;
    const RI_MOUSE_BUTTON_5_DOWN: u16 = 0x0100;
    const RI_MOUSE_BUTTON_5_UP: u16 = 0x0200;

    const RI_KEY_BREAK: u16 = 0x0001;

    thread_local! {
        static HANDLER: RefCell<Option<Arc<PttHandler>>> = const { RefCell::new(None) };
    }

    pub fn run_message_loop(handler: Arc<PttHandler>) -> Result<(), String> {
        let class_name = windows::core::w!("JarvisRawInputListener");
        let hinstance = unsafe { GetModuleHandleW(PCWSTR::null()) }
            .map_err(|error| format!("Failed to get module handle: {error}"))?;

        let window_class = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };

        let atom = unsafe { RegisterClassW(&window_class) };
        if atom == 0 {
            return Err("Failed to register raw input window class".to_string());
        }

        let hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                class_name,
                class_name,
                Default::default(),
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                None,
                hinstance,
                None,
            )
        }
        .map_err(|error| format!("Failed to create raw input window: {error}"))?;

        register_raw_input(hwnd)?;

        HANDLER.with(|slot| {
            *slot.borrow_mut() = Some(handler);
        });

        unsafe { message_loop()? };
        Ok(())
    }

    fn register_raw_input(hwnd: HWND) -> Result<(), String> {
        let devices = [
            RAWINPUTDEVICE {
                usUsagePage: HID_USAGE_PAGE_GENERIC,
                usUsage: HID_USAGE_KEYBOARD,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
            RAWINPUTDEVICE {
                usUsagePage: HID_USAGE_PAGE_GENERIC,
                usUsage: HID_USAGE_MOUSE,
                dwFlags: RIDEV_INPUTSINK,
                hwndTarget: hwnd,
            },
        ];

        unsafe {
            RegisterRawInputDevices(&devices, std::mem::size_of::<RAWINPUTDEVICE>() as u32)
                .map_err(|error| format!("Failed to register raw input devices: {error}"))?;
        }

        Ok(())
    }

    unsafe fn message_loop() -> Result<(), String> {
        let mut msg = MSG::default();
        loop {
            let result = GetMessageW(&mut msg, HWND::default(), 0, 0);
            if result == windows::Win32::Foundation::BOOL(0) {
                break;
            }
            if result == windows::Win32::Foundation::BOOL(-1) {
                return Err("GetMessageW failed".to_string());
            }

            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        Ok(())
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == WM_INPUT {
            handle_raw_input(lparam);
            return LRESULT(0);
        }

        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    fn handle_raw_input(lparam: LPARAM) {
        let hraw = HRAWINPUT(lparam.0 as *mut _);
        let mut size = 0u32;

        unsafe {
            let header_size = std::mem::size_of::<RAWINPUTHEADER>() as u32;
            let result = GetRawInputData(
                hraw,
                RAW_INPUT_DATA_COMMAND_FLAGS(0),
                None,
                &mut size,
                header_size,
            );

            if result == u32::MAX || size == 0 {
                return;
            }

            let mut buffer = vec![0u8; size as usize];
            let result = GetRawInputData(
                hraw,
                RAW_INPUT_DATA_COMMAND_FLAGS(0),
                Some(buffer.as_mut_ptr() as *mut _),
                &mut size,
                header_size,
            );

            if result == u32::MAX {
                return;
            }

            let raw = &*(buffer.as_ptr() as *const RAWINPUT);
            match raw.header.dwType {
                0 => handle_mouse(raw),
                1 => handle_keyboard(raw),
                _ => {}
            }
        }
    }

    fn handle_keyboard(raw: &RAWINPUT) {
        let keyboard = unsafe { raw.data.keyboard };
        let key_code = keyboard.VKey as u32;
        let is_key_up = (keyboard.Flags & RI_KEY_BREAK) != 0;

        HANDLER.with(|slot| {
            if let Some(handler) = slot.borrow().as_ref() {
                if is_key_up {
                    handler.on_key_up(key_code);
                } else {
                    handler.on_key_down(key_code);
                }
            }
        });
    }

    fn handle_mouse(raw: &RAWINPUT) {
        let mouse = unsafe { raw.data.mouse };
        let button_flags = unsafe { mouse.Anonymous.Anonymous.usButtonFlags };

        let notify = |button: u32, is_down: bool| {
            HANDLER.with(|slot| {
                if let Some(handler) = slot.borrow().as_ref() {
                    if is_down {
                        handler.on_mouse_down(button);
                    } else {
                        handler.on_mouse_up(button);
                    }
                }
            });
        };

        if (button_flags & RI_MOUSE_BUTTON_4_DOWN) != 0 {
            notify(4, true);
        }
        if (button_flags & RI_MOUSE_BUTTON_4_UP) != 0 {
            notify(4, false);
        }
        if (button_flags & RI_MOUSE_BUTTON_5_DOWN) != 0 {
            notify(5, true);
        }
        if (button_flags & RI_MOUSE_BUTTON_5_UP) != 0 {
            notify(5, false);
        }
    }
}

#[cfg(windows)]
use windows_raw_input::run_message_loop;

#[cfg(not(windows))]
fn run_message_loop(_handler: Arc<PttHandler>) -> Result<(), String> {
    Err("Raw input is only supported on Windows".to_string())
}
