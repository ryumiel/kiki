//! Windows joystick OEM names are display metadata. Gilrs retains input identity.

use std::ffi::c_void;

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: *mut c_void,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        value_type: *mut u32,
        data: *mut c_void,
        bytes: *mut u32,
    ) -> i32;
}

pub(super) fn registered_name(vendor: Option<u16>, product: Option<u16>) -> Option<String> {
    let (vendor, product) = (vendor?, product?);
    if vendor == 0 || product == 0 {
        return None;
    }
    let path = format!(
        "System\\CurrentControlSet\\Control\\MediaProperties\\PrivateProperties\\Joystick\\OEM\\VID_{vendor:04X}&PID_{product:04X}"
    );
    let subkey: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    let value: Vec<u16> = "OEMName".encode_utf16().chain(Some(0)).collect();
    // Predefined HKEY_CURRENT_USER and HKEY_LOCAL_MACHINE pseudo-handles.
    for root in [0x80000001u32, 0x80000002u32] {
        let mut buffer = [0u16; 513];
        let mut bytes = std::mem::size_of_val(&buffer) as u32;
        // SAFETY: the native call reads terminated UTF-16 inputs and writes at
        // most bytes into the aligned buffer. Only REG_SZ is accepted. It
        // opens the fixed subkey for this query and closes that handle itself.
        let status = unsafe {
            RegGetValueW(
                root as i32 as isize as *mut c_void,
                subkey.as_ptr(),
                value.as_ptr(),
                0x00000002 | 0x20000000,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if status != 0 {
            continue;
        }
        if let Some(name) = decode_name(&buffer, bytes) {
            return Some(name);
        }
    }
    None
}

fn decode_name(buffer: &[u16], bytes: u32) -> Option<String> {
    let bytes = bytes as usize;
    if bytes < 2 || !bytes.is_multiple_of(2) || bytes > std::mem::size_of_val(buffer) {
        return None;
    }
    let text = &buffer[..bytes / 2];
    let (&0, text) = text.split_last()? else {
        return None;
    };
    let name = String::from_utf16(text).ok()?;
    if name.is_empty() || name.chars().count() > 256 || name.chars().any(char::is_control) {
        return None;
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_truncated_invalid_or_unbounded_registry_labels() {
        let name: Vec<u16> = "LEFT VPC Throttle MT-50CM3\0".encode_utf16().collect();
        assert_eq!(
            decode_name(&name, (name.len() * 2) as u32).as_deref(),
            Some("LEFT VPC Throttle MT-50CM3")
        );
        assert!(decode_name(&name, 3).is_none());
        assert!(decode_name(&name, (name.len() * 2 + 2) as u32).is_none());
        assert!(decode_name(&[0], 2).is_none());
        assert!(decode_name(&[0xD800, 0], 4).is_none());
        assert!(decode_name(&[65, 0, 66, 0], 8).is_none());
        assert!(decode_name(&[65, 66], 4).is_none());
        let mut oversized = vec![65; 257];
        oversized.push(0);
        assert!(decode_name(&oversized, 516).is_none());
    }
}
