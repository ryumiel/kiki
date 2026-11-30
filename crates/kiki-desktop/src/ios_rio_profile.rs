//! This-device Keychain state, scoped by a nonsecret app-container installation ID.
use crate::protected_rio::{
    self, account, random, AuthenticatedStream, InstallationPairing, Invitation, PairingError,
    SavedPairings, INSTALLATION_MARKER,
};
use std::{
    ffi::{c_char, c_void, CString},
    fs,
    net::SocketAddr,
    os::unix::ffi::OsStrExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};
use zeroize::Zeroizing;

const MAX_PROFILE: usize = 4_096;
const ENDPOINT: &str = "rio-endpoint.txt";
static ACTIVITY: AtomicU64 = AtomicU64::new(0);
static PROFILE_ACCESS: parking_lot::Mutex<()> = parking_lot::Mutex::new(());

extern "C" {
    fn kiki_rio_keychain_read(account: *const u8, out: *mut u8, cap: usize) -> isize;
    fn kiki_rio_keychain_write(
        account: *const u8,
        bytes: *const u8,
        length: usize,
        replace: bool,
    ) -> bool;
    fn kiki_rio_observe_activity(notify: extern "C" fn(bool));
    fn kiki_rio_exclude_marker_from_backup(path: *const c_char) -> bool;
    fn kiki_rio_pairing_prompt(
        context: *mut c_void,
        respond: extern "C" fn(*mut c_void, *const u8, usize),
    );
}

fn load(account: &[u8; 22]) -> Result<Option<SavedPairings>, PairingError> {
    let mut buffer = Zeroizing::new([0; MAX_PROFILE]);
    // SAFETY: Swift copies synchronously and retains neither buffer.
    let length =
        unsafe { kiki_rio_keychain_read(account.as_ptr(), buffer.as_mut_ptr(), buffer.len()) };
    match length {
        0 => Ok(None),
        1..=4096 => serde_json::from_slice(&buffer[..length as usize])
            .map(Some)
            .map_err(|_| PairingError::Storage),
        _ => Err(PairingError::Storage),
    }
}

fn save(account: &[u8; 22], profile: &SavedPairings, replace: bool) -> Result<(), PairingError> {
    let bytes = Zeroizing::new(serde_json::to_vec(profile).map_err(|_| PairingError::Storage)?);
    if bytes.len() > MAX_PROFILE {
        return Err(PairingError::Storage);
    }
    // SAFETY: Swift copies the account and complete encoded item synchronously.
    if unsafe { kiki_rio_keychain_write(account.as_ptr(), bytes.as_ptr(), bytes.len(), replace) } {
        Ok(())
    } else {
        Err(PairingError::Storage)
    }
}

fn remember_address(folder: &Path, address: SocketAddr) -> Result<(), PairingError> {
    let endpoint = folder.join(ENDPOINT);
    let staged = folder.join("rio-protected-endpoint.pending");
    fs::write(&staged, format!("tls+v3://{address}"))
        .and_then(|()| fs::rename(&staged, &endpoint))
        .map_err(|_| PairingError::Storage)
}

pub(super) fn connect(
    folder: &Path,
    address: SocketAddr,
) -> Result<AuthenticatedStream, PairingError> {
    let _access = PROFILE_ACCESS.lock();
    let account = account(folder, false)?;
    let mut saved = load(&account)?.ok_or(PairingError::Storage)?;
    let recovering = saved.recovering(&address.to_string());
    let pairing = if recovering {
        &saved.staged
    } else {
        &saved.active
    };
    let pairing = pairing.as_ref().ok_or(PairingError::Storage)?;
    let connected = protected_rio::reconnect(address, pairing);
    if recovering && matches!(connected, Err(PairingError::CredentialRejected)) {
        saved.staged = None;
        save(&account, &saved, true)?;
        return connected;
    }
    let stream = connected?;
    if recovering {
        saved.active = saved.staged.take();
    }
    if let Some(active) = &mut saved.active {
        if recovering || active.address != address.to_string() {
            active.address = address.to_string();
            save(&account, &saved, true)?;
        }
    }
    remember_address(folder, address)?;
    Ok(stream)
}

pub(super) fn enroll(folder: &Path, address: SocketAddr, code: &str) -> Result<(), PairingError> {
    let _access = PROFILE_ACCESS.lock();
    let invitation = Invitation::decode(code)?;
    fs::create_dir_all(folder).map_err(|_| PairingError::Storage)?;
    let account = account(folder, true)?;
    let marker = CString::new(folder.join(INSTALLATION_MARKER).as_os_str().as_bytes())
        .map_err(|_| PairingError::Storage)?;
    // SAFETY: Swift borrows the NUL-terminated path only during this call.
    if !unsafe { kiki_rio_exclude_marker_from_backup(marker.as_ptr()) } {
        return Err(PairingError::Storage);
    }
    let existing = load(&account)?;
    let replace = existing.is_some();
    let mut saved = existing.unwrap_or_default();
    if saved
        .staged
        .as_ref()
        .is_some_and(|pending| pending.pin == invitation.pin)
    {
        return Err(PairingError::Pending);
    }
    if let Some(active) = saved
        .active
        .as_ref()
        .filter(|active| active.pin == invitation.pin)
    {
        match protected_rio::reconnect(address, active) {
            Ok(stream) => {
                drop(stream);
                saved.reselect_active(address.to_string());
                save(&account, &saved, true)?;
                return remember_address(folder, address);
            }
            Err(PairingError::CredentialRejected) => {}
            Err(error) => return Err(error),
        }
    }
    saved.staged = Some(InstallationPairing {
        pin: invitation.pin,
        installation: random()?,
        credential: random()?,
        address: address.to_string(),
    });
    let candidate = saved.staged.as_ref().ok_or(PairingError::Storage)?;
    let result = protected_rio::enroll(address, candidate, &invitation, "iPhone", || {
        save(&account, &saved, replace)
    });
    match result {
        Ok(()) => {
            saved.active = saved.staged.take();
            save(&account, &saved, true)?;
            remember_address(folder, address)
        }
        Err(PairingError::CodeRejected) => {
            saved.staged = None;
            save(&account, &saved, true)?;
            result
        }
        Err(error) => Err(error),
    }
}

type PromptReply = tokio::sync::oneshot::Sender<Option<Zeroizing<String>>>;

pub(super) async fn prompt() -> Option<Zeroizing<String>> {
    let (send, receive) = tokio::sync::oneshot::channel();
    // SAFETY: the bridge invokes the callback once with this exact context,
    // including on cancellation and when UIKit cannot present the prompt.
    unsafe { kiki_rio_pairing_prompt(Box::into_raw(Box::new(send)).cast(), prompt_reply) };
    receive.await.ok().flatten()
}

extern "C" fn prompt_reply(context: *mut c_void, bytes: *const u8, length: usize) {
    // SAFETY: paired with the Box transferred to the one-shot UIKit bridge.
    let reply = unsafe { Box::from_raw(context.cast::<PromptReply>()) };
    let code = if !bytes.is_null() && (1..=128).contains(&length) {
        // SAFETY: UIKit borrows these bytes for this synchronous callback.
        std::str::from_utf8(unsafe { std::slice::from_raw_parts(bytes, length) })
            .ok()
            .map(|code| Zeroizing::new(code.to_owned()))
    } else {
        None
    };
    let _ = reply.send(code);
}

pub(super) fn observe_activity() {
    // SAFETY: registers a process-lifetime callback that accesses only an atomic.
    unsafe { kiki_rio_observe_activity(activity_changed) };
}

#[derive(Clone, Copy)]
pub(super) struct ForegroundActivity(u64);

impl ForegroundActivity {
    pub(super) fn current() -> Option<Self> {
        let activity = ACTIVITY.load(Ordering::Acquire);
        (activity & 1 == 1).then_some(Self(activity))
    }

    pub(super) fn is_current(self) -> bool {
        ACTIVITY.load(Ordering::Acquire) == self.0
    }

    pub(super) fn token(self) -> String {
        self.0.to_string()
    }
}

extern "C" fn activity_changed(active: bool) {
    // Keep the foreground bit and the action generation in the same atomic.
    // App and scene notifications can report the same transition twice.
    let _ = ACTIVITY.try_update(Ordering::AcqRel, Ordering::Acquire, |generation| {
        ((generation & 1 == 1) != active).then(|| generation.wrapping_add(1))
    });
}
