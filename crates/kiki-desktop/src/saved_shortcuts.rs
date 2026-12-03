//! Dispatch fixed, locally registered shortcuts under the current Windows token.

use std::{
    mem::size_of,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    path::{Path, PathBuf},
    time::Instant,
};
use windows::{
    core::PWSTR,
    Win32::{
        Foundation::{BOOL, E_ACCESSDENIED, HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM},
        Security::{
            GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, IsValidSid,
            TokenIntegrityLevel, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        },
        System::Threading::{
            GetCurrentProcess, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
            WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, GetKeyboardLayout, IsWindowEnabled, MapVirtualKeyExW, SendInput,
                INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYBD_EVENT_FLAGS,
                KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC_EX, VIRTUAL_KEY,
                VK_CONTROL, VK_F10, VK_LMENU, VK_LWIN, VK_MENU, VK_RMENU, VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                EnumWindows, GetAncestor, GetForegroundWindow, GetGUIThreadInfo,
                GetWindowThreadProcessId, IsWindowVisible, PostMessageW, GA_ROOT, GUITHREADINFO,
                WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
            },
        },
    },
};

#[derive(Debug, Eq, PartialEq)]
pub(super) enum DispatchError {
    InvalidShortcut,
    Unavailable,
    AmbiguousTarget,
    Busy,
    DeadlineElapsed,
    Denied,
    SendFailed,
    Partial,
}

/// A registration supplies the keys and target. The remote request supplies neither.
/// Success means that Windows accepted all key events for dispatch.
pub(super) fn dispatch(
    keys: &[VIRTUAL_KEY],
    target: Option<&Path>,
    deadline: Instant,
) -> Result<(), DispatchError> {
    if !valid_keys(keys) {
        return Err(DispatchError::InvalidShortcut);
    }
    check_deadline(deadline)?;
    match target {
        Some(executable) => {
            let target = TargetWindow::find(executable)?;
            let events = key_events(keys, target.identity.thread)?;
            send_to_window(events.len(), deadline, |index| target.post(&events[index]))
        }
        None => send_to_foreground(keys, deadline),
    }
}

pub(super) fn valid_keys(keys: &[VIRTUAL_KEY]) -> bool {
    (1..=8).contains(&keys.len())
        && keys
            .iter()
            .enumerate()
            .all(|(index, key)| (0x08..=0xfe).contains(&key.0) && !keys[..index].contains(key))
}

struct KeyEvent {
    key: VIRTUAL_KEY,
    scan: u32,
    extended: bool,
    release: bool,
    system: bool,
    alt_down: bool,
}

fn key_events(keys: &[VIRTUAL_KEY], thread: u32) -> Result<Vec<KeyEvent>, DispatchError> {
    // SAFETY: The layout handle is used only to map virtual keys for this thread.
    let layout = unsafe { GetKeyboardLayout(thread) };
    let mut alt_count = 0;
    keys.iter()
        .map(|&key| (key, false))
        .chain(keys.iter().rev().map(|&key| (key, true)))
        .map(|(key, release)| {
            // SAFETY: The mapping API accepts a numeric virtual key and a layout handle.
            let scan = unsafe { MapVirtualKeyExW(key.0.into(), MAPVK_VK_TO_VSC_EX, layout) };
            if scan == 0 {
                return Err(DispatchError::InvalidShortcut);
            }
            let is_alt = matches!(key, VK_MENU | VK_LMENU | VK_RMENU);
            let alt_down = alt_count != 0;
            if is_alt {
                alt_count += if release { -1 } else { 1 };
            }
            Ok(KeyEvent {
                key,
                scan: scan & 0xff,
                extended: scan >> 8 == 0xe0,
                release,
                system: is_alt || alt_down || key == VK_F10,
                alt_down,
            })
        })
        .collect()
}

fn send_to_foreground(keys: &[VIRTUAL_KEY], deadline: Instant) -> Result<(), DispatchError> {
    let foreground = current_foreground()?;
    let identity = WindowIdentity::read(foreground)?;
    // Verify the integrity boundary before injecting. SendInput reports
    // input-stream acceptance.
    check_foreground_integrity(&identity)?;
    let inputs: Vec<_> = key_events(keys, identity.thread)?
        .iter()
        .map(|event| {
            let mut flags = KEYBD_EVENT_FLAGS(0);
            if event.extended {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if event.release {
                flags |= KEYEVENTF_KEYUP;
            }
            INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: event.key,
                        dwFlags: flags,
                        ..Default::default()
                    },
                },
            }
        })
        .collect();
    if keys
        .iter()
        .chain([VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].iter())
        .any(|key| {
            // SAFETY: Read-only query of the current physical key state.
            unsafe { GetAsyncKeyState(key.0.into()) < 0 }
        })
    {
        return Err(DispatchError::Busy);
    }
    if current_foreground()? != foreground || WindowIdentity::read(foreground)? != identity {
        return Err(DispatchError::Unavailable);
    }
    check_deadline(deadline)?;
    // SAFETY: The input array contains initialized keyboard events and the ABI size is correct.
    let accepted = unsafe { SendInput(&inputs, size_of::<INPUT>() as i32) } as usize;
    input_outcome(accepted, inputs.len())
}

fn check_foreground_integrity(identity: &WindowIdentity) -> Result<(), DispatchError> {
    // SAFETY: This opens a query-only handle for the foreground owner PID.
    let target = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, identity.process) }
        .map_err(|_| DispatchError::Denied)?;
    // SAFETY: OpenProcess returned a new owned handle. GetCurrentProcess returns
    // a borrowed pseudohandle for the current process.
    let (target, own) = unsafe { (OwnedHandle::from_raw_handle(target.0), GetCurrentProcess()) };
    let target_level = integrity_level(HANDLE(target.as_raw_handle()))?;
    if target_level > integrity_level(own)? {
        return Err(DispatchError::Denied);
    }
    Ok(())
}

fn integrity_level(process: HANDLE) -> Result<u32, DispatchError> {
    let mut token = HANDLE::default();
    // SAFETY: The process handle is live and the token output is writable.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) }
        .map_err(|_| DispatchError::Denied)?;
    // SAFETY: OpenProcessToken returned a new owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    // Aligned storage for one mandatory label and its SID (at most 68 bytes).
    let mut storage = [0usize; 32];
    let mut returned = 0;
    // SAFETY: The live token is query-only. Storage is aligned and has the
    // specified capacity. Use the label and SID only after the call succeeds.
    unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenIntegrityLevel,
            Some(storage.as_mut_ptr().cast()),
            std::mem::size_of_val(&storage) as u32,
            &mut returned,
        )
        .map_err(|_| DispatchError::Denied)?;
        if (returned as usize) < size_of::<TOKEN_MANDATORY_LABEL>() {
            return Err(DispatchError::Denied);
        }
        let label = &*storage.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        let sid = label.Label.Sid;
        if !IsValidSid(sid).as_bool() {
            return Err(DispatchError::Denied);
        }
        let count = *GetSidSubAuthorityCount(sid);
        let last = count.checked_sub(1).ok_or(DispatchError::Denied)?;
        Ok(*GetSidSubAuthority(sid, last.into()))
    }
}

fn input_outcome(accepted: usize, count: usize) -> Result<(), DispatchError> {
    match accepted {
        accepted if accepted == count => Ok(()),
        // Windows does not distinguish UIPI denial from other SendInput failures here.
        0 => Err(DispatchError::SendFailed),
        _ => Err(DispatchError::Partial),
    }
}

fn current_foreground() -> Result<HWND, DispatchError> {
    // SAFETY: GetForegroundWindow is a read-only query.
    let window = unsafe { GetForegroundWindow() };
    if window.is_invalid() {
        return Err(DispatchError::Unavailable);
    }
    Ok(window)
}

fn send_to_window(
    count: usize,
    deadline: Instant,
    mut post: impl FnMut(usize) -> Result<(), DispatchError>,
) -> Result<(), DispatchError> {
    for index in 0..count {
        if let Err(error) = check_deadline(deadline).and_then(|()| post(index)) {
            return Err(if index == 0 {
                error
            } else {
                DispatchError::Partial
            });
        }
    }
    Ok(())
}

fn check_deadline(deadline: Instant) -> Result<(), DispatchError> {
    if Instant::now() >= deadline {
        return Err(DispatchError::DeadlineElapsed);
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
struct WindowIdentity {
    thread: u32,
    process: u32,
}

impl WindowIdentity {
    fn read(window: HWND) -> Result<Self, DispatchError> {
        let mut process = 0;
        // SAFETY: Windows writes only to the supplied process ID parameter.
        let thread = unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        if thread == 0 || process == 0 {
            return Err(DispatchError::Unavailable);
        }
        Ok(Self { thread, process })
    }
}

struct TargetWindow {
    window: HWND,
    identity: WindowIdentity,
    process: OwnedHandle,
}

impl TargetWindow {
    fn find(executable: &Path) -> Result<Self, DispatchError> {
        if !executable.is_absolute() {
            return Err(DispatchError::InvalidShortcut);
        }
        let executable = executable
            .canonicalize()
            .map_err(|_| DispatchError::Unavailable)?;
        let mut windows = Vec::<HWND>::new();
        // SAFETY: Enumeration is synchronous. The callback exclusively borrows this vector.
        unsafe {
            EnumWindows(
                Some(collect_windows),
                LPARAM(std::ptr::from_mut(&mut windows) as isize),
            )
        }
        .map_err(|_| DispatchError::Unavailable)?;

        let mut found = None;
        for root in windows {
            let Ok(identity) = WindowIdentity::read(root) else {
                continue;
            };
            // SAFETY: The handle is limited to querying and checking process lifetime.
            let Ok(handle) = (unsafe {
                OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    identity.process,
                )
            }) else {
                continue;
            };
            // SAFETY: OpenProcess returned a new owned handle.
            let process = unsafe { OwnedHandle::from_raw_handle(handle.0) };
            if process_image(handle).as_ref() != Some(&executable) {
                continue;
            }
            if found.is_some() {
                return Err(DispatchError::AmbiguousTarget);
            }
            let window = input_window(root, &identity);
            if WindowIdentity::read(window)? != identity {
                return Err(DispatchError::Unavailable);
            }
            found = Some(Self {
                window,
                identity,
                process,
            });
        }
        found.ok_or(DispatchError::Unavailable)
    }

    fn post(&self, event: &KeyEvent) -> Result<(), DispatchError> {
        // SAFETY: This handle is owned and the wait is nonblocking.
        if unsafe { WaitForSingleObject(HANDLE(self.process.as_raw_handle()), 0) } != WAIT_TIMEOUT
            || WindowIdentity::read(self.window)? != self.identity
        {
            return Err(DispatchError::Unavailable);
        }
        let message = match (event.system, event.release) {
            (false, false) => WM_KEYDOWN,
            (false, true) => WM_KEYUP,
            (true, false) => WM_SYSKEYDOWN,
            (true, true) => WM_SYSKEYUP,
        };
        let data = 1
            | (event.scan << 16)
            | (u32::from(event.extended) << 24)
            | (u32::from(event.alt_down) << 29)
            | (if event.release { 3 << 30 } else { 0 });
        // SAFETY: The HWND is non-null and its owner was rechecked. Key messages carry numeric values.
        unsafe {
            PostMessageW(
                self.window,
                message,
                WPARAM(event.key.0.into()),
                LPARAM(data as i32 as isize),
            )
        }
        .map_err(|error| {
            if error.code() == E_ACCESSDENIED {
                DispatchError::Denied
            } else {
                DispatchError::SendFailed
            }
        })
    }
}

unsafe extern "system" fn collect_windows(window: HWND, context: LPARAM) -> BOOL {
    // SAFETY: EnumWindows supplies a valid HWND and the caller owns the vector for this call.
    unsafe {
        if IsWindowVisible(window).as_bool() && IsWindowEnabled(window).as_bool() {
            (*((context.0) as *mut Vec<HWND>)).push(window);
        }
    }
    true.into()
}

fn process_image(handle: HANDLE) -> Option<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    let mut path = vec![0u16; 32_768];
    let mut length = path.len() as u32;
    // SAFETY: The owned handle is live and the buffer has the supplied capacity.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut length,
        )
    }
    .ok()?;
    PathBuf::from(OsString::from_wide(&path[..length as usize]))
        .canonicalize()
        .ok()
}

fn input_window(root: HWND, identity: &WindowIdentity) -> HWND {
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: gui is initialized and GetGUIThreadInfo writes into it.
    if unsafe { GetGUIThreadInfo(identity.thread, &mut gui) }.is_ok()
        && !gui.hwndFocus.is_invalid()
        && WindowIdentity::read(gui.hwndFocus).as_ref() == Ok(identity)
        // SAFETY: GetAncestor is a read-only query for this HWND.
        && unsafe { GetAncestor(gui.hwndFocus, GA_ROOT) } == root
    {
        gui.hwndFocus
    } else {
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use windows::Win32::{
        System::Threading::GetCurrentThreadId,
        UI::Input::KeyboardAndMouse::{VK_F8, VK_RCONTROL},
    };

    #[test]
    fn chord_releases_in_reverse_order_and_keeps_extended_key_information() {
        // SAFETY: This returns the current thread's ID.
        let thread = unsafe { GetCurrentThreadId() };
        let events = key_events(&[VK_RCONTROL, VK_F8], thread).unwrap();
        let events: Vec<_> = events
            .iter()
            .map(|event| (event.key, event.release, event.extended))
            .collect();
        assert_eq!(
            events,
            [
                (VK_RCONTROL, false, true),
                (VK_F8, false, false),
                (VK_F8, true, false),
                (VK_RCONTROL, true, true),
            ],
        );
    }

    #[test]
    fn input_outcome_requires_every_event_to_be_accepted() {
        assert_eq!(input_outcome(0, 4), Err(DispatchError::SendFailed));
        assert_eq!(input_outcome(1, 4), Err(DispatchError::Partial));
        assert_eq!(input_outcome(3, 4), Err(DispatchError::Partial));
        assert_eq!(input_outcome(4, 4), Ok(()));
    }

    #[test]
    fn targeted_send_stops_on_first_failure_without_repeating_events() {
        let deadline = Instant::now() + Duration::from_secs(10);
        for (failing_event, expected) in [(0, DispatchError::Denied), (2, DispatchError::Partial)] {
            let mut attempts = Vec::new();
            let result = send_to_window(4, deadline, |index| {
                attempts.push(index);
                if index == failing_event {
                    Err(DispatchError::Denied)
                } else {
                    Ok(())
                }
            });
            assert_eq!(result, Err(expected));
            assert_eq!(attempts, (0..=failing_event).collect::<Vec<_>>());
        }
    }

    #[test]
    fn elapsed_deadline_dispatches_nothing() {
        let past = Instant::now();
        assert_eq!(
            dispatch(&[VK_F8], None, past),
            Err(DispatchError::DeadlineElapsed),
        );
        assert_eq!(
            send_to_window(4, past, |_| panic!("expired dispatch must not post")),
            Err(DispatchError::DeadlineElapsed),
        );
    }
}
