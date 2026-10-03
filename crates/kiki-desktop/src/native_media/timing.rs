//! Checked CoreAudio accounting for the selected CPAL output UID.
//! Layouts/selectors follow the installed Apple SDK AudioHardware{,Base}.h,
//! CoreAudioBaseTypes.h and CFString.h. All native pointers stay in this module.

use super::{Accounting, MediaError};
use std::{ffi::c_void, mem::size_of, ptr};

const fn fourcc(bytes: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*bytes)
}
const GLOBAL: u32 = fourcc(b"glob");
const OUTPUT: u32 = fourcc(b"outp");
const UID_TO_DEVICE: u32 = fourcc(b"uidd");
const DEVICE_UID: u32 = fourcc(b"uid ");
const ALIVE: u32 = fourcc(b"livn");
const RATE: u32 = fourcc(b"nsrt");
const BUFFER: u32 = fourcc(b"fsiz");
const VARIABLE_BUFFER: u32 = fourcc(b"vfsz");
const LATENCY: u32 = fourcc(b"ltnc");
const SAFETY: u32 = fourcc(b"saft");
const STREAMS: u32 = fourcc(b"stm#");
const UTF8: u32 = 0x0800_0100;
const HOST_TIME_VALID: u32 = 1 << 1;
const SAMPLE_TIME_VALID: u32 = 1;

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
    fn AudioDeviceGetCurrentTime(id: u32, timestamp: *mut AudioTimeStamp) -> i32;
    fn AudioConvertHostTimeToNanos(host_time: u64) -> u64;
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
    let mut timestamp = AudioTimeStamp::default();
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
    }
}
