use super::*;
use std::sync::{atomic::Ordering, Arc};

#[test]
fn selected_native_config_survives_debug_defaults() {
    let mut config: tauri::utils::config::Config = serde_json::from_value(serde_json::json!({
        "identifier": "com.kiki.desktop",
        "app": {
            "windows": [{
                "title": "Kiki", "width": 800, "height": 600, "visible": false,
                "additionalBrowserArgs": "--remote-debugging-port=56380 --disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection"
            }],
            "appDirectoriesOverride": {"localData": r"C:\private\owned-profile"}
        }
    })).unwrap();
    let original = config.clone();
    configure_debug_webviews(&mut config);
    assert_eq!(config, original);
}

#[test]
fn configured_cdp_observation_rejects_ambiguous_or_missing_ports() {
    let mut config = tauri::utils::config::Config::default();
    config.app.windows.push(Default::default());
    for (args, expected) in [
        (None, None),
        (
            Some("--remote-debugging-port=56380 --disable-features=msWebOOUI"),
            Some(56380),
        ),
        (Some("--remote-debugging-port=0"), None),
        (
            Some("--remote-debugging-port=56380 --remote-debugging-port=56380"),
            None,
        ),
        (
            Some("--remote-debugging-port=56380 --remote-debugging-port=1"),
            None,
        ),
        (Some("--remote-debugging-port=56380SECRET"), None),
    ] {
        config.app.windows[0].additional_browser_args = args.map(str::to_owned);
        assert_eq!(configured_cdp_port(&config), expected);
    }
    config.app.windows[0].additional_browser_args = Some(DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.into());
    config.app.windows.push(Default::default());
    assert_eq!(configured_cdp_port(&config), None);
    config.app.windows[1].additional_browser_args = Some(DEBUG_WEBVIEW2_BROWSER_ARGUMENTS.into());
    assert_eq!(configured_cdp_port(&config), Some(9222));
    config.app.windows.clear();
    assert_eq!(configured_cdp_port(&config), None);
}

#[test]
fn native_startup_receipt_accepts_only_one_bounded_cdp_switch() {
    for port in [1, 54564, u16::MAX] {
        assert_eq!(
            selected_cdp_port(&format!("--remote-debugging-port={port}")),
            Some(port)
        );
    }
    for value in [
        "",
        "--remote-debugging-port=",
        "--remote-debugging-port=0",
        "--remote-debugging-port=65536",
        "--remote-debugging-port=000001",
        "--remote-debugging-port=-1",
        "--remote-debugging-port=+1",
        "--remote-debugging-port=５４５６４",
        " --remote-debugging-port=54564",
        "--remote-debugging-port=54564 ",
        "--remote-debugging-port=\"54564\"",
        "--remote-debugging-port=9222 --remote-debugging-port=54564",
        "--token=SECRET --remote-debugging-port=54564",
    ] {
        assert_eq!(selected_cdp_port(value), None);
    }
}

#[test]
fn native_startup_receipt_redacts_values_and_reports_stage() {
    for (stage, expected_stage, reached) in [
        (
            NativeStartupStage::Preconstruction,
            "preconstruction",
            false,
        ),
        (NativeStartupStage::SetupReached, "setup-reached", true),
    ] {
        let receipt = native_startup_receipt(stage, 42, Some(54564), None, |key| {
            Ok(match key {
                "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS" => "--remote-debugging-port=54564".into(),
                "WEBVIEW2_USER_DATA_FOLDER" => "C:\\private\\SECRET\nINJECTED".repeat(10000),
                _ => panic!("unexpected environment key"),
            })
        });
        assert_eq!(receipt, format!("[native-startup] stage={expected_stage} pid=42 selected_cdp_input=54564 profile_env=present configured_api_cdp=54564 setup_reached={reached} token_query=not-attempted integrity_rid=unknown elevated=unknown"));
        assert!(receipt.len() <= 1024);
        assert!(!receipt.contains("SECRET"));
        assert!(!receipt.contains('\n'));
    }
}

#[test]
fn native_startup_receipt_preserves_unknown_and_profile_presence_states() {
    use std::env::VarError;
    for (profile, expected) in [
        (Ok(String::new()), "empty"),
        (Err(VarError::NotPresent), "missing"),
        (Err(VarError::NotUnicode("SECRET".into())), "unreadable"),
    ] {
        let receipt =
            native_startup_receipt(NativeStartupStage::Preconstruction, 42, None, None, |key| {
                if key == "WEBVIEW2_USER_DATA_FOLDER" {
                    profile.clone()
                } else {
                    Ok("--remote-debugging-port=54564\nSECRET".into())
                }
            });
        assert!(receipt.contains("selected_cdp_input=unknown"));
        assert!(receipt.contains(&format!("profile_env={expected} ")));
        assert!(!receipt.contains("SECRET"));
        assert!(receipt.len() <= 1024);
    }
    let receipt = native_startup_receipt(NativeStartupStage::SetupReached, 42, None, None, |_| {
        Err(VarError::NotPresent)
    });
    assert!(receipt.contains("selected_cdp_input=unknown"));
}

#[test]
fn native_startup_receipt_observer_failures_do_not_escape() {
    emit_native_startup_receipt(
        NativeStartupStage::Preconstruction,
        None,
        |_| panic!("environment observer failure"),
        || None,
        |_| panic!("must not emit"),
    );
    emit_native_startup_receipt(
        NativeStartupStage::SetupReached,
        None,
        |_| Err(std::env::VarError::NotPresent),
        || None,
        |_| panic!("logger failure"),
    );
}

#[test]
fn native_token_decoder_checks_bounds_and_sid_shape() {
    use windows::Win32::Security::{PSID, TOKEN_MANDATORY_LABEL};
    let mut storage = [0usize; 8];
    let offset = std::mem::size_of::<TOKEN_MANDATORY_LABEL>();
    let size = offset + 12;
    let mut label = TOKEN_MANDATORY_LABEL::default();
    // SAFETY: Initialized aligned fixture storage fits label and its SID.
    unsafe {
        label.Label.Sid = PSID(storage.as_mut_ptr().cast::<u8>().add(offset).cast());
        storage
            .as_mut_ptr()
            .cast::<TOKEN_MANDATORY_LABEL>()
            .write(label);
        std::ptr::copy_nonoverlapping(
            [1u8, 1, 0, 0, 0, 0, 0, 16, 0, 48, 0, 0].as_ptr(),
            storage.as_mut_ptr().cast::<u8>().add(offset),
            12,
        );
    }
    assert_eq!(decode_token_integrity(&storage, size), Some(0x3000));
    for bytes in [
        0,
        offset - 1,
        size - 1,
        std::mem::size_of_val(&storage) + 1,
        TOKEN_LABEL_MAX_BYTES + 1,
    ] {
        assert_eq!(decode_token_integrity(&storage, bytes), None);
    }
    for (index, invalid) in [(0, 2), (1, 0), (1, 2), (7, 5)] {
        // SAFETY: Only mutate a byte within the initialized fixture SID.
        let byte = unsafe { storage.as_mut_ptr().cast::<u8>().add(offset + index) };
        let original = unsafe { *byte };
        unsafe { *byte = invalid };
        assert_eq!(decode_token_integrity(&storage, size), None);
        unsafe { *byte = original };
    }
    for pointer in [
        0usize,
        storage.as_ptr() as usize,
        storage.as_ptr() as usize - 1,
        storage.as_ptr() as usize + offset + 1,
        usize::MAX,
    ] {
        // SAFETY: Store but never dereference deliberately invalid pointers.
        unsafe {
            (*storage.as_mut_ptr().cast::<TOKEN_MANDATORY_LABEL>())
                .Label
                .Sid = PSID(pointer as *mut _)
        };
        assert_eq!(decode_token_integrity(&storage, size), None);
    }
}

#[test]
fn native_token_decoder_checks_sizes_and_elevation_independently() {
    use windows::Win32::Security::TOKEN_ELEVATION;
    assert_eq!(bounded_token_label_size(0), None);
    assert_eq!(
        bounded_token_label_size(TOKEN_LABEL_MAX_BYTES as u32 + 1),
        None
    );
    assert_eq!(
        bounded_token_label_size(TOKEN_LABEL_MAX_BYTES as u32),
        Some(TOKEN_LABEL_MAX_BYTES)
    );
    let bytes = std::mem::size_of::<TOKEN_ELEVATION>() as u32;
    assert_eq!(
        decode_token_elevation(TOKEN_ELEVATION { TokenIsElevated: 0 }, bytes),
        Some(false)
    );
    assert_eq!(
        decode_token_elevation(TOKEN_ELEVATION { TokenIsElevated: 1 }, bytes),
        Some(true)
    );
    assert_eq!(
        decode_token_elevation(TOKEN_ELEVATION { TokenIsElevated: 1 }, bytes - 1),
        None
    );
}

#[test]
fn native_token_observation_releases_handles_on_success_failure_and_unwind() {
    use std::cell::Cell;
    struct Handle<'a>(&'a Cell<usize>);
    impl Drop for Handle<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let closed = Cell::new(0);
    for (rid, elevated) in [(Some(0x3000), None), (None, Some(false)), (None, None)] {
        let result = native_token_observation_with(|| Some(Handle(&closed)), |_| rid, |_| elevated);
        assert_eq!(
            result,
            NativeTokenObservation {
                integrity_rid: rid,
                elevated
            }
        );
    }
    assert_eq!(closed.get(), 3);
    assert_eq!(
        native_token_observation_with(
            || None::<Handle<'_>>,
            |_| panic!("no handle"),
            |_| panic!("no handle")
        ),
        NativeTokenObservation::default()
    );
    assert_eq!(closed.get(), 3);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        native_token_observation_with(
            || Some(Handle(&closed)),
            |_| panic!("observer failure"),
            |_| None,
        )
    }));
    assert!(result.is_err());
    assert_eq!(closed.get(), 4);
}

#[test]
fn native_token_receipt_bounds_unknowns_and_contains_observer_failure() {
    for token in [
        NativeTokenObservation::default(),
        NativeTokenObservation {
            integrity_rid: Some(u32::MAX),
            elevated: Some(false),
        },
    ] {
        let receipt = native_startup_receipt(
            NativeStartupStage::Preconstruction,
            u32::MAX,
            None,
            Some(token),
            |_| Err(std::env::VarError::NotPresent),
        );
        assert!(receipt.contains("token_query=attempted"));
        assert!(receipt.contains(&format!(
            "integrity_rid={}",
            token
                .integrity_rid
                .map_or_else(|| "unknown".into(), |rid| rid.to_string())
        )));
        assert!(receipt.contains(&format!(
            "elevated={}",
            token
                .elevated
                .map_or_else(|| "unknown".into(), |value| value.to_string())
        )));
        assert!(receipt.len() <= 1024);
    }
    emit_native_startup_receipt(
        NativeStartupStage::Preconstruction,
        None,
        |_| Err(std::env::VarError::NotPresent),
        || panic!("token observer failure"),
        |_| panic!("must not emit"),
    );
}

struct ProfileTestBuffer {
    units: Vec<u16>,
    drops: Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for ProfileTestBuffer {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

fn profile_test_observation(
    expected: &std::path::Path,
    units: Vec<u16>,
    succeeded: bool,
    null: bool,
) -> NativeProfileAdmission {
    let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // SAFETY: The owned fixture is NUL-terminated or contains MAX readable units.
    let result = unsafe {
        native_profile_admission_with(Some(expected), |raw| {
            let mut allocation = ProfileTestBuffer {
                units,
                drops: drops.clone(),
            };
            *raw = windows_core::PWSTR(if null {
                std::ptr::null_mut()
            } else {
                allocation.units.as_mut_ptr()
            });
            (succeeded, allocation)
        })
    };
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    result
}

#[test]
fn native_profile_expected_requires_the_paired_bounded_absolute_input() {
    use std::os::windows::ffi::OsStringExt;
    use tauri::utils::config::{AppDirectoriesOverride, AppDirectoryOverrides};
    let expected = std::path::PathBuf::from(r"C:\private\profile");
    let mut config = tauri::utils::config::Config::default();
    config.app.app_directories_override =
        Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
            local_data: Some(expected.clone()),
            ..Default::default()
        }));
    assert_eq!(
        expected_native_profile(&config, Some(expected.clone().into_os_string())),
        Some(expected)
    );
    for input in [
        None,
        Some("relative".into()),
        Some(r"C:\different\profile".into()),
    ] {
        assert_eq!(expected_native_profile(&config, input), None);
    }
    config.app.app_directories_override =
        Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
            local_data: Some(r"C:\private\profile".into()),
            data: Some(r"C:\other".into()),
            ..Default::default()
        }));
    assert!(expected_native_profile(&config, Some(r"C:\private\profile".into())).is_none());
    for invalid in [
        std::path::PathBuf::from("relative"),
        std::path::PathBuf::from(std::ffi::OsString::from_wide(&[67, 58, 92, 0, 88])),
    ] {
        config.app.app_directories_override =
            Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
                local_data: Some(invalid.clone()),
                ..Default::default()
            }));
        assert!(expected_native_profile(&config, Some(invalid.into_os_string())).is_none());
    }
    config.app.app_directories_override =
        Some(AppDirectoriesOverride::Root(r"C:\private\profile".into()));
    assert!(expected_native_profile(&config, Some(r"C:\private\profile".into())).is_none());
    config.app.app_directories_override = None;
    assert!(expected_native_profile(&config, Some(r"C:\private\profile".into())).is_none());
    let oversized = std::path::PathBuf::from(format!("C:\\{}", "x".repeat(PROFILE_PATH_MAX_UTF16)));
    config.app.app_directories_override =
        Some(AppDirectoriesOverride::Directories(AppDirectoryOverrides {
            local_data: Some(oversized.clone()),
            ..Default::default()
        }));
    assert!(expected_native_profile(&config, Some(oversized.into_os_string())).is_none());
}

#[test]
fn native_profile_getter_results_keep_the_owner_on_all_returns() {
    let expected = std::path::Path::new(r"C:\private\profile");
    for (actual, result) in [
        (r"C:\private\profile", NativeProfileAdmission::Match),
        (r"C:\private\other", NativeProfileAdmission::Mismatch),
        (r"C:\private\PROFILE", NativeProfileAdmission::Mismatch),
        (r"\\?\C:\private\profile", NativeProfileAdmission::Mismatch),
        ("relative", NativeProfileAdmission::Unknown),
        ("", NativeProfileAdmission::Unknown),
    ] {
        let units = actual.encode_utf16().chain(Some(0)).collect();
        assert_eq!(
            profile_test_observation(expected, units, true, false),
            result
        );
    }
    let units = r"C:\private\profile"
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // Includes an allocated, nonnull output with HRESULT failure.
    assert_eq!(
        profile_test_observation(expected, units.clone(), false, false),
        NativeProfileAdmission::Unknown
    );
    assert_eq!(
        profile_test_observation(expected, units, true, true),
        NativeProfileAdmission::Unknown
    );
    // SAFETY: Missing/invalid expected input returns without invoking the getter.
    unsafe {
        assert_eq!(
            native_profile_admission_with::<()>(None, |_| panic!("must not query")),
            NativeProfileAdmission::Unknown
        );
        assert_eq!(
            native_profile_admission_with::<()>(
                Some(std::path::Path::new("relative")),
                |_| panic!("must not query")
            ),
            NativeProfileAdmission::Unknown
        );
    }
}

#[test]
fn native_profile_path_read_is_bounded_and_preserves_native_utf16() {
    use std::os::windows::ffi::OsStringExt;
    let mut units = "C:\\".encode_utf16().collect::<Vec<_>>();
    units.resize(PROFILE_PATH_MAX_UTF16 - 1, b'x' as u16);
    let expected = std::path::PathBuf::from(std::ffi::OsString::from_wide(&units));
    units.push(0);
    assert_eq!(
        profile_test_observation(&expected, units, true, false),
        NativeProfileAdmission::Match
    );
    assert_eq!(
        profile_test_observation(
            &expected,
            vec![b'x' as u16; PROFILE_PATH_MAX_UTF16],
            true,
            false
        ),
        NativeProfileAdmission::Unknown
    );
    let mut over = vec![b'x' as u16; PROFILE_PATH_MAX_UTF16];
    over.push(0);
    assert_eq!(
        profile_test_observation(&expected, over, true, false),
        NativeProfileAdmission::Unknown
    );
    let mut native = "C:\\private\\".encode_utf16().collect::<Vec<_>>();
    native.push(0xd800);
    let expected = std::path::PathBuf::from(std::ffi::OsString::from_wide(&native));
    native.push(0);
    assert_eq!(
        profile_test_observation(&expected, native.clone(), true, false),
        NativeProfileAdmission::Match
    );
    let changed_unit = native.len() - 2;
    native[changed_unit] = 0xd801;
    assert_eq!(
        profile_test_observation(&expected, native, true, false),
        NativeProfileAdmission::Mismatch
    );
}

#[test]
fn native_profile_receipt_is_bounded_and_observer_failure_stays_unknown() {
    let records = std::sync::Mutex::new(Vec::new());
    for admission in [
        NativeProfileAdmission::Match,
        NativeProfileAdmission::Mismatch,
        NativeProfileAdmission::Unknown,
    ] {
        emit_native_profile_receipt(
            Some(u16::MAX),
            || admission,
            |record| {
                assert!(record.len() <= 256);
                assert!(record.is_ascii());
                assert!(!record.contains('\n'));
                records.lock().unwrap().push(record.to_owned());
            },
        );
    }
    let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    emit_native_profile_receipt(
        None,
        || {
            let _allocation = ProfileTestBuffer {
                units: vec![0],
                drops: drops.clone(),
            };
            panic!("getter unavailable");
        },
        |record| records.lock().unwrap().push(record.to_owned()),
    );
    assert_eq!(drops.load(Ordering::SeqCst), 1);
    let records = records.lock().unwrap();
    assert_eq!(records.len(), 4);
    assert!(records[0].ends_with("admission=match"));
    assert!(records[1].ends_with("admission=mismatch"));
    assert!(records[2].ends_with("admission=unknown"));
    assert!(records[3].ends_with("configured_api_cdp=unknown admission=unknown"));
    emit_native_profile_receipt(
        None,
        || NativeProfileAdmission::Unknown,
        |_| panic!("logger unavailable"),
    );
}
