//! Native prompts. Closing or dismissing the prompt cancels Stop.

#[cfg(windows)]
pub(super) fn show(app: &tauri::AppHandle, text: &str, confirm: bool) -> std::io::Result<bool> {
    use tauri::Manager;
    use windows::{
        core::{w, PCWSTR},
        Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{
                MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND,
                MB_YESNO,
            },
        },
    };

    let parent = app
        .get_webview_window("main")
        .and_then(|window| window.hwnd().ok())
        .ok_or_else(|| std::io::Error::other("Frontend window is unavailable"))?;
    let text: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let buttons = if confirm {
        MB_YESNO | MB_DEFBUTTON2
    } else {
        MB_OK
    };
    // SAFETY: the caller is the owning UI thread, and the UTF-16 text lives
    // through the synchronous dialog call.
    let choice = unsafe {
        MessageBoxW(
            HWND(parent.0),
            PCWSTR(text.as_ptr()),
            w!("Local Rio service"),
            buttons | MB_ICONINFORMATION | MB_SETFOREGROUND,
        )
    };
    if choice.0 == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(choice == IDYES)
}

#[cfg(target_os = "macos")]
pub(super) fn show(text: &str, confirm: bool) -> std::io::Result<bool> {
    use std::{ffi::c_void, io, ptr};
    type Reference = *const c_void;
    const UTF8: u32 = 0x0800_0100;
    const NOTE_ALERT: usize = 1;
    const ALTERNATE_RESPONSE: usize = 1;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateWithBytes(
            allocator: Reference,
            bytes: *const u8,
            count: isize,
            encoding: u32,
            external_representation: u8,
        ) -> Reference;
        fn CFRelease(value: Reference);
        fn CFUserNotificationDisplayAlert(
            timeout: f64,
            flags: usize,
            icon: Reference,
            sound: Reference,
            localization: Reference,
            title: Reference,
            message: Reference,
            default_button: Reference,
            alternate_button: Reference,
            other_button: Reference,
            response: *mut usize,
        ) -> i32;
    }

    struct Message(Reference);
    impl Message {
        fn new(value: &str) -> io::Result<Self> {
            // SAFETY: the bytes remain valid throughout the call. CF copies UTF-8
            // into a retained string which Message owns.
            let handle = unsafe {
                CFStringCreateWithBytes(ptr::null(), value.as_ptr(), value.len() as isize, UTF8, 0)
            };
            if handle.is_null() {
                return Err(io::Error::other("Could not allocate Local Rio dialog text"));
            }
            Ok(Self(handle))
        }
    }
    impl Drop for Message {
        fn drop(&mut self) {
            // SAFETY: Message holds the one retained reference.
            unsafe { CFRelease(self.0) }
        }
    }

    let title = Message::new("Local Rio service")?;
    let message = Message::new(text)?;
    let default = Message::new(if confirm { "Cancel" } else { "OK" })?;
    let stop = confirm.then(|| Message::new("Stop Rio")).transpose()?;
    let mut response = 0;
    // SAFETY: all strings and the response storage remain live throughout
    // the native alert.
    let status = unsafe {
        CFUserNotificationDisplayAlert(
            60.0,
            NOTE_ALERT,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            title.0,
            message.0,
            default.0,
            stop.as_ref().map_or(ptr::null(), |text| text.0),
            ptr::null(),
            &mut response,
        )
    };
    if status != 0 {
        return Err(io::Error::other("Local Rio dialog was unavailable"));
    }
    Ok(confirm && response == ALTERNATE_RESPONSE)
}
