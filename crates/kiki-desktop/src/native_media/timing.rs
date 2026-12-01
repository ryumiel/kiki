//! Checked CoreAudio accounting for the selected CPAL output UID.
//! Layouts/selectors follow the installed Apple SDK AudioHardware{,Base}.h,
//! CoreAudioBaseTypes.h and CFString.h. All native pointers stay in this module.

use super::{Accounting, MediaError};
#[cfg(test)]
use std::sync::atomic::AtomicUsize;
use std::{
    ffi::c_void,
    mem::size_of,
    ptr,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

const fn fourcc(bytes: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*bytes)
}
const GLOBAL: u32 = fourcc(b"glob");
const OUTPUT: u32 = fourcc(b"outp");
const INPUT: u32 = fourcc(b"inpt");
const UID_TO_DEVICE: u32 = fourcc(b"uidd");
const DEFAULT_OUTPUT: u32 = fourcc(b"dOut");
const SYSTEM_OBJECT: u32 = 1;
const DEVICE_UID: u32 = fourcc(b"uid ");
const ALIVE: u32 = fourcc(b"livn");
const RATE: u32 = fourcc(b"nsrt");
const BUFFER: u32 = fourcc(b"fsiz");
const VARIABLE_BUFFER: u32 = fourcc(b"vfsz");
const LATENCY: u32 = fourcc(b"ltnc");
const SAFETY: u32 = fourcc(b"saft");
const STREAMS: u32 = fourcc(b"stm#");
const STREAM_CONFIGURATION: u32 = fourcc(b"slay");
const UTF8: u32 = 0x0800_0100;
const HOST_TIME_VALID: u32 = 1 << 1;
const SAMPLE_TIME_VALID: u32 = 1;
static INPUT_REVISION: AtomicU64 = AtomicU64::new(0);
static INPUT_OWNER: AtomicBool = AtomicBool::new(false);
static OUTPUT_REVISION: AtomicU64 = AtomicU64::new(0);
static OUTPUT_OWNER: AtomicBool = AtomicBool::new(false);

pub(super) fn output_revision() -> u64 {
    OUTPUT_REVISION.load(Ordering::Acquire)
}

fn signal_output_changed() {
    let _ = OUTPUT_REVISION.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
        old.checked_add(1)
    });
}

extern "C" fn output_property_changed(_: u32, _: u32, _: *const Address, _: *mut c_void) -> i32 {
    signal_output_changed();
    0
}

fn default_output() -> Result<(u32, String), MediaError> {
    let id = u32_property(SYSTEM_OBJECT, DEFAULT_OUTPUT, GLOBAL).map_err(|_| MediaError::Device)?;
    if id == 0 {
        return Err(MediaError::Device);
    }
    let uid = read_uid(id).map_err(|_| MediaError::Device)?;
    if uid.is_empty() {
        return Err(MediaError::Device);
    }
    Ok((id, uid))
}

pub(super) struct OutputWatch {
    uid: String,
    rate: u32,
    default_id: u32,
    default_uid: String,
    revision: u64,
    registered: AtomicBool,
    owned: AtomicBool,
    #[cfg(test)]
    fixture: bool,
    #[cfg(test)]
    remove_failed: AtomicBool,
    #[cfg(test)]
    trip_check: AtomicUsize,
}

impl OutputWatch {
    pub(super) fn start(
        uid: &str,
        rate: u32,
        cleanup_failed: &mut bool,
    ) -> Result<Self, MediaError> {
        if uid.is_empty()
            || OUTPUT_OWNER
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            return Err(MediaError::Device);
        }
        let mut native_registered = false;
        let result = (|| {
            properties(uid, rate)?;
            let (default_id, default_uid) = default_output()?;
            let revision = output_revision();
            if revision == u64::MAX {
                return Err(MediaError::Device);
            }
            let watch = Self {
                uid: uid.into(),
                rate,
                default_id,
                default_uid,
                revision,
                registered: AtomicBool::new(false),
                owned: AtomicBool::new(true),
                #[cfg(test)]
                fixture: false,
                #[cfg(test)]
                remove_failed: AtomicBool::new(false),
                #[cfg(test)]
                trip_check: AtomicUsize::new(0),
            };
            // SAFETY: SDK C ABI, system object/global default output address, null client data.
            let status = unsafe {
                AudioObjectAddPropertyListener(
                    SYSTEM_OBJECT,
                    &Address::new(DEFAULT_OUTPUT, GLOBAL),
                    Some(output_property_changed),
                    ptr::null_mut(),
                )
            };
            watch.accept_registration(status)?;
            native_registered = true;
            if let Err(error) = watch.check() {
                let cleanup = watch.finish();
                *cleanup_failed |= cleanup.is_err();
                return Err(cleanup.err().unwrap_or(error));
            }
            Ok(watch)
        })();
        if result.is_err() && !native_registered {
            OUTPUT_OWNER.store(false, Ordering::Release);
        }
        result
    }
    fn accept_registration(&self, status: i32) -> Result<(), MediaError> {
        if status != 0 || self.registered.swap(true, Ordering::AcqRel) {
            return Err(MediaError::Device);
        }
        Ok(())
    }
    pub(super) fn check(&self) -> Result<(), MediaError> {
        #[cfg(test)]
        if self.fixture
            && self
                .trip_check
                .try_update(Ordering::AcqRel, Ordering::Acquire, |left| {
                    left.checked_sub(1)
                })
                .is_ok_and(|left| left == 1)
        {
            signal_output_changed();
        }
        if self.revision == u64::MAX || output_revision() != self.revision {
            return Err(MediaError::Device);
        }
        #[cfg(test)]
        if self.fixture {
            return (TEST_DEFAULT_OUTPUT.load(Ordering::Acquire) == self.default_id)
                .then_some(())
                .ok_or(MediaError::Device);
        }
        if !self.registered.load(Ordering::Acquire) {
            return Err(MediaError::Device);
        }
        let (current_id, current_uid) = default_output()?;
        if current_id != self.default_id || current_uid != self.default_uid {
            return Err(MediaError::Device);
        }
        properties(&self.uid, self.rate).map_err(|_| MediaError::Device)?;
        let (current_id, current_uid) = default_output()?;
        if current_id != self.default_id || current_uid != self.default_uid {
            return Err(MediaError::Device);
        }
        if output_revision() != self.revision {
            return Err(MediaError::Device);
        }
        Ok(())
    }
    pub(super) fn finish(&self) -> Result<(), MediaError> {
        #[cfg(test)]
        if self.fixture {
            return if self.remove_failed.load(Ordering::Acquire) {
                Err(MediaError::Device)
            } else {
                self.registered.store(false, Ordering::Release);
                Ok(())
            };
        }
        if self.registered.load(Ordering::Acquire) {
            // SAFETY: exact registered object/address/function/null client data.
            if unsafe {
                AudioObjectRemovePropertyListener(
                    SYSTEM_OBJECT,
                    &Address::new(DEFAULT_OUTPUT, GLOBAL),
                    Some(output_property_changed),
                    ptr::null_mut(),
                )
            } != 0
            {
                signal_output_changed();
                return Err(MediaError::Device);
            }
            self.registered.store(false, Ordering::Release);
        }
        if self.owned.swap(false, Ordering::AcqRel) {
            OUTPUT_OWNER.store(false, Ordering::Release);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(super) fn fixture() -> Self {
        Self {
            uid: "fixture output".into(),
            rate: 48_000,
            default_id: TEST_DEFAULT_OUTPUT.load(Ordering::Acquire),
            default_uid: "fixture default".into(),
            revision: output_revision(),
            registered: AtomicBool::new(false),
            owned: AtomicBool::new(false),
            fixture: true,
            remove_failed: AtomicBool::new(false),
            trip_check: AtomicUsize::new(0),
        }
    }
    #[cfg(test)]
    pub(super) fn test_fail_remove(&self) {
        self.remove_failed.store(true, Ordering::Release);
    }
    #[cfg(test)]
    pub(super) fn test_change_on_check(&self, ordinal: usize) {
        self.trip_check.store(ordinal, Ordering::Release);
    }
    pub(super) fn revision(&self) -> u64 {
        self.revision
    }
}

impl Drop for OutputWatch {
    fn drop(&mut self) {
        if self.registered.load(Ordering::Acquire) {
            let _ = self.finish();
        }
    }
}

#[cfg(test)]
static TEST_DEFAULT_OUTPUT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);

#[cfg(test)]
pub(super) fn test_output_change() {
    signal_output_changed();
}

#[cfg(test)]
pub(super) fn test_default_output(id: u32) {
    TEST_DEFAULT_OUTPUT.store(id, Ordering::Release);
}

#[repr(C)]
struct Address {
    selector: u32,
    scope: u32,
    element: u32,
}
impl Address {
    fn new(selector: u32, scope: u32) -> Self {
        Self {
            selector,
            scope,
            element: 0,
        }
    }
}

#[repr(C)]
#[derive(Default)]
struct SmpteTime {
    subframes: i16,
    divisor: i16,
    counter: u32,
    kind: u32,
    flags: u32,
    hours: i16,
    minutes: i16,
    seconds: i16,
    frames: i16,
}
#[repr(C)]
#[derive(Default)]
struct AudioTimeStamp {
    sample_time: f64,
    host_time: u64,
    rate_scalar: f64,
    word_clock_time: u64,
    smpte: SmpteTime,
    flags: u32,
    reserved: u32,
}
impl AudioTimeStamp {
    fn current_time_request() -> Self {
        Self {
            flags: HOST_TIME_VALID | SAMPLE_TIME_VALID,
            ..Self::default()
        }
    }
}

#[link(name = "CoreAudio", kind = "framework")]
unsafe extern "C" {
    fn AudioObjectHasProperty(id: u32, address: *const Address) -> u8;
    fn AudioObjectGetPropertyDataSize(
        id: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> i32;
    fn AudioObjectGetPropertyData(
        id: u32,
        address: *const Address,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectAddPropertyListener(
        id: u32,
        address: *const Address,
        listener: Option<extern "C" fn(u32, u32, *const Address, *mut c_void) -> i32>,
        data: *mut c_void,
    ) -> i32;
    fn AudioObjectRemovePropertyListener(
        id: u32,
        address: *const Address,
        listener: Option<extern "C" fn(u32, u32, *const Address, *mut c_void) -> i32>,
        data: *mut c_void,
    ) -> i32;
    fn AudioDeviceGetCurrentTime(id: u32, timestamp: *mut AudioTimeStamp) -> i32;
    fn AudioConvertHostTimeToNanos(host_time: u64) -> u64;
}

// CoreAudio permits in-flight notifications after removal. This callback has
// no client-data lifetime: retired notifications can only invalidate media.
fn signal_input_changed() {
    let _ = INPUT_REVISION.try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
        old.checked_add(1)
    });
}

extern "C" fn input_property_changed(_: u32, _: u32, _: *const Address, _: *mut c_void) -> i32 {
    signal_input_changed();
    0
}

pub(super) fn input_revision() -> u64 {
    INPUT_REVISION.load(Ordering::Acquire)
}

fn input_addresses() -> [Address; 3] {
    [
        Address::new(ALIVE, GLOBAL),
        Address::new(RATE, GLOBAL),
        Address::new(STREAM_CONFIGURATION, INPUT),
    ]
}

fn input_layout(device: u32) -> Result<Vec<u32>, MediaError> {
    let address = Address::new(STREAM_CONFIGURATION, INPUT);
    let count = size(device, &address, ptr::null(), 0)? as usize;
    if !(24..=4096).contains(&count) {
        return Err(MediaError::Device);
    }
    let mut bytes = vec![0u8; count];
    let mut actual = count as u32;
    // SAFETY: bounded allocation is live and large enough for the returned list.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &address,
            0,
            ptr::null(),
            &mut actual,
            bytes.as_mut_ptr().cast(),
        )
    };
    if status != 0 || actual != count as u32 {
        return Err(MediaError::Device);
    }
    let buffers =
        u32::from_ne_bytes(bytes[0..4].try_into().map_err(|_| MediaError::Device)?) as usize;
    if buffers == 0 || buffers > 32 || count != 8 + 16 * buffers {
        return Err(MediaError::Device);
    }
    let mut layout = Vec::with_capacity(buffers);
    for index in 0..buffers {
        let offset = 8 + 16 * index;
        let channels = u32::from_ne_bytes(
            bytes[offset..offset + 4]
                .try_into()
                .map_err(|_| MediaError::Device)?,
        );
        if channels == 0 || channels > 32 {
            return Err(MediaError::Device);
        }
        layout.push(channels);
    }
    Ok(layout)
}

fn validate_input(
    device: u32,
    uid: &str,
    rate: u32,
    channels: usize,
    layout: Option<&[u32]>,
) -> Result<Vec<u32>, MediaError> {
    if device_for_uid(uid).map_err(|_| MediaError::Device)? != device
        || u32_property(device, ALIVE, GLOBAL).map_err(|_| MediaError::Device)? != 1
    {
        return Err(MediaError::Device);
    }
    let observed = f64_property(device, RATE, GLOBAL).map_err(|_| MediaError::Device)?;
    if !observed.is_finite() || (observed - f64::from(rate)).abs() > 0.001 {
        return Err(MediaError::Device);
    }
    let current = input_layout(device)?;
    if current.iter().map(|value| *value as usize).sum::<usize>() != channels
        || layout.is_some_and(|old| old != current)
    {
        return Err(MediaError::Device);
    }
    Ok(current)
}

pub(super) fn check_input(uid: &str, rate: u32, channels: usize) -> Result<(), MediaError> {
    let device = device_for_uid(uid).map_err(|_| MediaError::Device)?;
    validate_input(device, uid, rate, channels, None).map(|_| ())
}

pub(super) struct InputWatch {
    device: u32,
    uid: String,
    rate: u32,
    channels: usize,
    layout: Vec<u32>,
    registered: usize,
    revision: u64,
}

impl InputWatch {
    pub(super) fn start(
        uid: &str,
        rate: u32,
        channels: usize,
        cleanup_failed: &mut bool,
    ) -> Result<Self, MediaError> {
        if INPUT_OWNER
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(MediaError::Device);
        }
        let result = (|| {
            let device = device_for_uid(uid).map_err(|_| MediaError::Device)?;
            let layout = validate_input(device, uid, rate, channels, None)?;
            Ok(Self {
                device,
                uid: uid.into(),
                rate,
                channels,
                layout,
                registered: 0,
                revision: input_revision(),
            })
        })();
        let mut watch = match result {
            Ok(watch) => watch,
            Err(error) => {
                INPUT_OWNER.store(false, Ordering::Release);
                return Err(error);
            }
        };
        for address in input_addresses() {
            // SAFETY: matching C ABI; null client data and process-lifetime revision.
            if unsafe {
                AudioObjectAddPropertyListener(
                    watch.device,
                    &address,
                    Some(input_property_changed),
                    ptr::null_mut(),
                )
            } != 0
            {
                *cleanup_failed |= watch.finish().is_err();
                return Err(MediaError::Device);
            }
            watch.registered += 1;
        }
        if watch.check().is_err() {
            *cleanup_failed |= watch.finish().is_err();
            return Err(MediaError::Device);
        }
        Ok(watch)
    }
    pub(super) fn check(&self) -> Result<(), MediaError> {
        if self.revision == u64::MAX || input_revision() != self.revision {
            return Err(MediaError::Device);
        }
        validate_input(
            self.device,
            &self.uid,
            self.rate,
            self.channels,
            Some(&self.layout),
        )
        .map(|_| ())
    }
    pub(super) fn finish(&mut self) -> Result<(), MediaError> {
        let mut failed = false;
        for address in input_addresses().into_iter().take(self.registered) {
            // SAFETY: same object/address/proc/null data as registration.
            if unsafe {
                AudioObjectRemovePropertyListener(
                    self.device,
                    &address,
                    Some(input_property_changed),
                    ptr::null_mut(),
                )
            } != 0
            {
                failed = true;
            }
        }
        self.registered = 0;
        if failed {
            signal_input_changed();
            return Err(MediaError::Device);
        }
        INPUT_OWNER.store(false, Ordering::Release);
        Ok(())
    }
}

impl Drop for InputWatch {
    fn drop(&mut self) {
        if self.registered > 0 {
            let _ = self.finish();
        }
    }
}
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithBytes(
        allocator: *const c_void,
        bytes: *const u8,
        count: isize,
        encoding: u32,
        external: u8,
    ) -> *const c_void;
    fn CFStringGetCString(
        value: *const c_void,
        buffer: *mut i8,
        capacity: isize,
        encoding: u32,
    ) -> u8;
    fn CFRelease(value: *const c_void);
}

struct OwnedCf(*const c_void);
impl Drop for OwnedCf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}

fn size(
    id: u32,
    address: &Address,
    qualifier: *const c_void,
    qualifier_size: u32,
) -> Result<u32, MediaError> {
    let mut size = 0u32;
    // SAFETY: address/size are live; qualifier is either null or a live CFString pointer.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(id, address, qualifier_size, qualifier, &mut size)
    };
    if status != 0 {
        return Err(MediaError::Timing);
    }
    Ok(size)
}
fn read_exact<T: Copy>(
    id: u32,
    address: &Address,
    qualifier: *const c_void,
    qualifier_size: u32,
    data: &mut T,
) -> Result<(), MediaError> {
    let expected = size_of::<T>() as u32;
    if size(id, address, qualifier, qualifier_size)? != expected {
        return Err(MediaError::Timing);
    }
    let mut actual = expected;
    // SAFETY: data points to a T of the checked property size; native status and returned
    // size are both checked before the value is observed by the caller.
    let status = unsafe {
        AudioObjectGetPropertyData(
            id,
            address,
            qualifier_size,
            qualifier,
            &mut actual,
            data as *mut T as *mut c_void,
        )
    };
    if status != 0 || actual != expected {
        return Err(MediaError::Timing);
    }
    Ok(())
}
fn u32_property(id: u32, selector: u32, scope: u32) -> Result<u32, MediaError> {
    let mut value = 0u32;
    read_exact(
        id,
        &Address::new(selector, scope),
        ptr::null(),
        0,
        &mut value,
    )?;
    Ok(value)
}
fn f64_property(id: u32, selector: u32, scope: u32) -> Result<f64, MediaError> {
    let mut value = 0f64;
    read_exact(
        id,
        &Address::new(selector, scope),
        ptr::null(),
        0,
        &mut value,
    )?;
    Ok(value)
}

fn cf_string(text: &str) -> Result<OwnedCf, MediaError> {
    if text.is_empty() || text.len() > 1024 {
        return Err(MediaError::Timing);
    }
    // SAFETY: UTF-8 bytes are live through this call; Create returns owned CF object.
    let value = unsafe {
        CFStringCreateWithBytes(ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0)
    };
    if value.is_null() {
        Err(MediaError::Timing)
    } else {
        Ok(OwnedCf(value))
    }
}
fn read_uid(device: u32) -> Result<String, MediaError> {
    let mut value: *const c_void = ptr::null();
    read_exact(
        device,
        &Address::new(DEVICE_UID, GLOBAL),
        ptr::null(),
        0,
        &mut value,
    )?;
    if value.is_null() {
        return Err(MediaError::Timing);
    }
    let owned = OwnedCf(value);
    let mut bytes = vec![0i8; 1025];
    // SAFETY: pointer is an owned CFString; buffer is 1025 bytes and remains live.
    let okay =
        unsafe { CFStringGetCString(owned.0, bytes.as_mut_ptr(), bytes.len() as isize, UTF8) };
    if okay == 0 {
        return Err(MediaError::Timing);
    }
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .ok_or(MediaError::Timing)?;
    let bytes = bytes[..end]
        .iter()
        .map(|byte| *byte as u8)
        .collect::<Vec<_>>();
    String::from_utf8(bytes).map_err(|_| MediaError::Timing)
}
fn device_for_uid(uid: &str) -> Result<u32, MediaError> {
    let cf = cf_string(uid)?;
    let mut id = 0u32;
    // AudioHardware.h defines the qualifier as a CFStringRef value; the
    // property call receives a pointer to that pointer plus its byte length.
    let qualifier = &cf.0 as *const *const c_void as *const c_void;
    read_exact(
        1,
        &Address::new(UID_TO_DEVICE, GLOBAL),
        qualifier,
        size_of::<*const c_void>() as u32,
        &mut id,
    )?;
    if id == 0 || read_uid(id)? != uid {
        return Err(MediaError::Timing);
    }
    Ok(id)
}

pub(super) fn properties(uid: &str, expected_rate: u32) -> Result<Accounting, MediaError> {
    let device = device_for_uid(uid)?;
    if u32_property(device, ALIVE, GLOBAL)? != 1 {
        return Err(MediaError::Timing);
    }
    let rate = f64_property(device, RATE, GLOBAL)?;
    if !rate.is_finite() || rate <= 0.0 || (rate - f64::from(expected_rate)).abs() > 0.001 {
        return Err(MediaError::Timing);
    }
    let stream_address = Address::new(STREAMS, OUTPUT);
    let byte_count = size(device, &stream_address, ptr::null(), 0)? as usize;
    if byte_count == 0 || byte_count > 4096 || !byte_count.is_multiple_of(size_of::<u32>()) {
        return Err(MediaError::Timing);
    }
    let mut streams = vec![0u32; byte_count / size_of::<u32>()];
    let mut actual = byte_count as u32;
    // SAFETY: bounded allocation has exactly the queried byte length; output scope selected.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device,
            &stream_address,
            0,
            ptr::null(),
            &mut actual,
            streams.as_mut_ptr().cast(),
        )
    };
    if status != 0 || actual != byte_count as u32 || streams.contains(&0) {
        return Err(MediaError::Timing);
    }
    let stream_latency = streams.iter().copied().try_fold(0u32, |maximum, stream| {
        u32_property(stream, LATENCY, GLOBAL).map(|latency| maximum.max(latency))
    })?;
    let fixed_buffer = u32_property(device, BUFFER, GLOBAL)?;
    let variable_address = Address::new(VARIABLE_BUFFER, GLOBAL);
    // SAFETY: address has the SDK's three-u32 layout. Absence means fixed-size IO.
    let variable_present = unsafe { AudioObjectHasProperty(device, &variable_address) != 0 };
    let buffer_frames = if variable_present {
        fixed_buffer.max(u32_property(device, VARIABLE_BUFFER, GLOBAL)?)
    } else {
        fixed_buffer
    };
    let accounting = Accounting {
        uid: uid.into(),
        sample_rate: expected_rate,
        buffer_frames,
        device_latency: u32_property(device, LATENCY, OUTPUT)?,
        safety_offset: u32_property(device, SAFETY, OUTPUT)?,
        stream_latency,
        stream_ids: streams,
    };
    accounting.delay_frames()?;
    Ok(accounting)
}

pub(super) fn query(uid: &str, rate: u32) -> Result<(Accounting, u64, f64), MediaError> {
    let accounting = properties(uid, rate)?;
    let device = device_for_uid(uid)?;
    let mut timestamp = AudioTimeStamp::current_time_request();
    // SAFETY: timestamp has the exact C layout and live storage. This runs only
    // outside the realtime callback, after the CPAL output stream is started.
    let status = unsafe { AudioDeviceGetCurrentTime(device, &mut timestamp) };
    if status != 0
        || timestamp.flags & HOST_TIME_VALID == 0
        || timestamp.flags & SAMPLE_TIME_VALID == 0
        || timestamp.host_time == 0
        || !timestamp.sample_time.is_finite()
        || timestamp.sample_time < 0.0
    {
        return Err(MediaError::Timing);
    }
    // SAFETY: host_time came from the current device clock and CoreAudio owns
    // conversion to the same nanosecond origin used by CPAL 0.17.1 on macOS.
    let nanos = unsafe { AudioConvertHostTimeToNanos(timestamp.host_time) };
    if nanos == 0 {
        return Err(MediaError::Timing);
    }
    Ok((accounting, nanos, timestamp.sample_time))
}

#[cfg(test)]
pub(super) fn test_input_change() {
    signal_input_changed();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sdk_layout_and_selectors_match_checked_bindings() {
        assert_eq!(size_of::<Address>(), 12);
        assert_eq!(size_of::<SmpteTime>(), 24);
        assert_eq!(size_of::<AudioTimeStamp>(), 64);
        assert_eq!(UID_TO_DEVICE, 0x7569_6464);
        assert_eq!(BUFFER, 0x6673_697a);
        assert_eq!(VARIABLE_BUFFER, 0x7666_737a);
        assert_eq!(LATENCY, 0x6c74_6e63);
        assert_eq!(SAFETY, 0x7361_6674);
        assert_eq!(STREAMS, 0x7374_6d23);
        assert_eq!(STREAM_CONFIGURATION, 0x736c_6179);
        assert_eq!(INPUT, 0x696e_7074);
        assert_eq!(DEFAULT_OUTPUT, 0x644f_7574);
        assert_eq!(GLOBAL, 0x676c_6f62);
        assert_eq!(SYSTEM_OBJECT, 1);
    }

    #[test]
    fn failed_output_registration_never_marks_listener_owned() {
        let _media_guard = super::super::TEST_MEDIA_LOCK.lock();
        let watch = OutputWatch::fixture();
        assert_eq!(watch.accept_registration(-1), Err(MediaError::Device));
        assert!(!watch.registered.load(Ordering::Acquire));
        assert_eq!(watch.accept_registration(0), Ok(()));
        assert!(watch.registered.load(Ordering::Acquire));
        assert_eq!(watch.accept_registration(0), Err(MediaError::Device));
        assert_eq!(watch.finish(), Ok(()));
        assert!(!watch.registered.load(Ordering::Acquire));
    }

    #[test]
    fn current_time_request_asks_coreaudio_for_both_clocks() {
        let request = AudioTimeStamp::current_time_request();
        assert_eq!(
            request.flags & (HOST_TIME_VALID | SAMPLE_TIME_VALID),
            HOST_TIME_VALID | SAMPLE_TIME_VALID
        );
    }
}
