//! Typed binding table for settings field access.
//!
//! Maps dot-notation config keys (e.g. `"audio.input-volume"`) to typed
//! `fn`-pointer accessors on [`Settings`], providing a single source of truth
//! for field access used by [`crate::settings_accessor`] and
//! [`crate::settings::clamp_settings_to_spec`].

use crate::settings::Settings;
use kiki_desktop_contracts::settings::AudioDeviceSelection;

/// Type-preserving accessor for a single [`Settings`] field.
///
/// Each variant carries a `get`/`set` pair of `fn` pointers operating on the
/// concrete Rust type of the field.  Callers dispatch on the variant to perform
/// type-specific operations (serialisation, parsing, clamping) without going
/// through an intermediate string representation.
#[derive(Clone, Copy)]
pub(crate) enum FieldAccessor {
    F32 {
        get: fn(&Settings) -> f32,
        set: fn(&mut Settings, f32),
    },
    U8 {
        get: fn(&Settings) -> u8,
        set: fn(&mut Settings, u8),
    },
    U32 {
        get: fn(&Settings) -> u32,
        set: fn(&mut Settings, u32),
    },
    U64 {
        get: fn(&Settings) -> u64,
        set: fn(&mut Settings, u64),
    },
    Bool {
        get: fn(&Settings) -> bool,
        set: fn(&mut Settings, bool),
    },
    Str {
        get: fn(&Settings) -> &str,
        set: fn(&mut Settings, String),
    },
    OptionStr {
        get: fn(&Settings) -> Option<&str>,
        set: fn(&mut Settings, Option<String>),
    },
}

/// Look up the typed binding for a settings dot-key.
///
/// Returns `None` for keys that have no corresponding [`Settings`] struct field
/// (e.g. env-only keys or unknown keys).
pub(crate) fn find_binding(dot_key: &str) -> Option<FieldAccessor> {
    // ── Local macros ────────────────────────────────────────────────
    // Each macro reduces a binding entry to a single line in the match
    // below.  The closures are non-capturing, so they coerce to `fn`
    // pointers inside this function body (Rust edition 2021).

    macro_rules! f32_bind {
        ($($p:ident).+) => {
            FieldAccessor::F32 {
                get: |s| s.$($p).+,
                set: |s, v| { s.$($p).+ = v; },
            }
        };
    }
    macro_rules! u8_bind {
        ($($p:ident).+) => {
            FieldAccessor::U8 {
                get: |s| s.$($p).+,
                set: |s, v| { s.$($p).+ = v; },
            }
        };
    }
    macro_rules! u32_bind {
        ($($p:ident).+) => {
            FieldAccessor::U32 {
                get: |s| s.$($p).+,
                set: |s, v| { s.$($p).+ = v; },
            }
        };
    }
    macro_rules! u64_bind {
        ($($p:ident).+) => {
            FieldAccessor::U64 {
                get: |s| s.$($p).+,
                set: |s, v| { s.$($p).+ = v; },
            }
        };
    }
    macro_rules! bool_bind {
        ($($p:ident).+) => {
            FieldAccessor::Bool {
                get: |s| s.$($p).+,
                set: |s, v| { s.$($p).+ = v; },
            }
        };
    }
    macro_rules! str_bind {
        ($($p:ident).+) => {
            FieldAccessor::Str {
                get: |s| &s.$($p).+,
                set: |s, v| { s.$($p).+ = v; },
            }
        };
    }
    macro_rules! opt_str_bind {
        ($($p:ident).+) => {
            FieldAccessor::OptionStr {
                get: |s| s.$($p).+.as_deref(),
                set: |s, v| { s.$($p).+ = v; },
            }
        };
    }

    // ── Binding table ───────────────────────────────────────────────
    Some(match dot_key {
        // ── Audio (7) ──
        "audio.input-device" => FieldAccessor::OptionStr {
            get: |s| {
                s.audio
                    .input_device
                    .as_ref()
                    .map(AudioDeviceSelection::configured_value)
            },
            set: |s, v| s.audio.input_device = v.map(AudioDeviceSelection::LegacyName),
        },
        "audio.output-device" => FieldAccessor::OptionStr {
            get: |s| {
                s.audio
                    .output_device
                    .as_ref()
                    .map(AudioDeviceSelection::configured_value)
            },
            set: |s, v| s.audio.output_device = v.map(AudioDeviceSelection::LegacyName),
        },
        "audio.input-volume" => f32_bind!(audio.input_volume),
        "audio.output-volume" => f32_bind!(audio.output_volume),
        "audio.rio-volume" => f32_bind!(audio.rio_volume),
        "audio.sfx-volume" => f32_bind!(audio.sfx_volume),
        "audio.system-volume" => f32_bind!(audio.system_volume),

        // ── DCS (3) ──
        "dcs.install-path" => opt_str_bind!(dcs.install_path),
        "dcs.saved-games-path" => opt_str_bind!(dcs.saved_games_path),
        "dcs.auto-detect" => bool_bind!(dcs.auto_detect),

        // ── Services (2) ──
        "services.auto-start" => bool_bind!(services.auto_start),
        "services.start-on-boot" => bool_bind!(services.start_on_boot),

        // ── xAI (3) ──
        "xai.voice" => opt_str_bind!(xai.voice),
        "xai.model" => opt_str_bind!(xai.model),
        "xai.reasoning-effort" => str_bind!(xai.reasoning_effort),

        // ── Speech (2) — flat fields on Settings ──
        "speech.recognition-confidence-threshold" => {
            f32_bind!(speech_recognition_confidence_threshold)
        }
        "speech.session-timeout" => u64_bind!(speech_session_timeout_secs),

        // ── VR top-level (4) ──
        "vr.safe-zone-deg" => f32_bind!(vr.safe_zone_deg),
        "vr.cylinder-radius" => f32_bind!(vr.cylinder_radius_m),
        "vr.cylinder-vertical-offset" => f32_bind!(vr.cylinder_vertical_offset_m),
        "vr.theme-preset" => str_bind!(vr.theme_preset),

        // ── VR subtitle zone (4) ──
        "vr.subtitle.enabled" => bool_bind!(vr.subtitle.enabled),
        "vr.subtitle.anchor" => str_bind!(vr.subtitle.anchor),
        "vr.subtitle.max-stack" => u8_bind!(vr.subtitle.max_stack),
        "vr.subtitle.dismiss-ms" => u32_bind!(vr.subtitle.dismiss_ms),

        // ── VR comms zone (4) — "comms" maps to comms_card ──
        "vr.comms.enabled" => bool_bind!(vr.comms_card.enabled),
        "vr.comms.anchor" => str_bind!(vr.comms_card.anchor),
        "vr.comms.max-stack" => u8_bind!(vr.comms_card.max_stack),
        "vr.comms.dismiss-ms" => u32_bind!(vr.comms_card.dismiss_ms),

        // ── VR checklist zone (4) ──
        "vr.checklist.enabled" => bool_bind!(vr.checklist.enabled),
        "vr.checklist.anchor" => str_bind!(vr.checklist.anchor),
        "vr.checklist.max-stack" => u8_bind!(vr.checklist.max_stack),
        "vr.checklist.dismiss-ms" => u32_bind!(vr.checklist.dismiss_ms),

        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use kiki_core::config_registry::{all_keys, ConfigFile, FieldSpec};

    #[test]
    fn all_settings_keys_have_binding() {
        for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
            assert!(
                find_binding(key.key).is_some(),
                "find_binding should return Some for settings key '{}'",
                key.key,
            );
        }
    }

    #[test]
    fn unknown_key_returns_none() {
        assert!(find_binding("nonexistent.key").is_none());
        assert!(find_binding("xai.api-key").is_none()); // env key, not settings
    }

    #[test]
    fn f32_accessor_round_trip() {
        let mut s = Settings::default();
        let FieldAccessor::F32 { get, set } = find_binding("audio.input-volume").unwrap() else {
            panic!("expected F32");
        };
        assert_eq!(get(&s), 1.0);
        set(&mut s, 0.42);
        assert!((get(&s) - 0.42).abs() < f32::EPSILON);
    }

    #[test]
    fn u8_accessor_round_trip() {
        let mut s = Settings::default();
        let FieldAccessor::U8 { get, set } = find_binding("vr.subtitle.max-stack").unwrap() else {
            panic!("expected U8");
        };
        set(&mut s, 4);
        assert_eq!(get(&s), 4);
    }

    #[test]
    fn u32_accessor_round_trip() {
        let mut s = Settings::default();
        let FieldAccessor::U32 { get, set } = find_binding("vr.comms.dismiss-ms").unwrap() else {
            panic!("expected U32");
        };
        set(&mut s, 12000);
        assert_eq!(get(&s), 12000);
    }

    #[test]
    fn u64_accessor_round_trip() {
        let mut s = Settings::default();
        let FieldAccessor::U64 { get, set } = find_binding("speech.session-timeout").unwrap()
        else {
            panic!("expected U64");
        };
        set(&mut s, 45);
        assert_eq!(get(&s), 45);
    }

    #[test]
    fn bool_accessor_round_trip() {
        let mut s = Settings::default();
        let FieldAccessor::Bool { get, set } = find_binding("dcs.auto-detect").unwrap() else {
            panic!("expected Bool");
        };
        assert!(get(&s));
        set(&mut s, false);
        assert!(!get(&s));
    }

    #[test]
    fn str_accessor_round_trip() {
        let mut s = Settings::default();
        let FieldAccessor::Str { get, set } = find_binding("vr.theme-preset").unwrap() else {
            panic!("expected Str");
        };
        assert_eq!(get(&s), "dark");
        set(&mut s, "cockpit".to_string());
        assert_eq!(get(&s), "cockpit");
    }

    #[test]
    fn option_str_accessor_round_trip() {
        let mut s = Settings::default();
        let FieldAccessor::OptionStr { get, set } = find_binding("xai.voice").unwrap() else {
            panic!("expected OptionStr");
        };
        assert_eq!(get(&s), None);
        set(&mut s, Some("Sal".to_string()));
        assert_eq!(get(&s), Some("Sal"));
        set(&mut s, None);
        assert_eq!(get(&s), None);
    }

    #[test]
    fn comms_maps_to_comms_card() {
        let mut s = Settings::default();
        let FieldAccessor::Bool { get: _, set } = find_binding("vr.comms.enabled").unwrap() else {
            panic!("expected Bool");
        };
        set(&mut s, false);
        assert!(!s.vr.comms_card.enabled);
    }

    #[test]
    fn binding_field_type_matches_spec() {
        for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
            let accessor = find_binding(key.key).unwrap();
            let ok = matches!(
                (&key.spec, &accessor),
                (FieldSpec::Float { .. }, FieldAccessor::F32 { .. })
                    | (FieldSpec::Bool, FieldAccessor::Bool { .. })
                    | (FieldSpec::Int { .. }, FieldAccessor::U8 { .. })
                    | (FieldSpec::Int { .. }, FieldAccessor::U32 { .. })
                    | (FieldSpec::Int { .. }, FieldAccessor::U64 { .. })
                    | (FieldSpec::String, FieldAccessor::Str { .. })
                    | (FieldSpec::String, FieldAccessor::OptionStr { .. })
                    | (FieldSpec::Enum { .. }, FieldAccessor::Str { .. })
                    | (FieldSpec::ValidatedString { .. }, FieldAccessor::Str { .. })
                    | (
                        FieldSpec::ValidatedString { .. },
                        FieldAccessor::OptionStr { .. }
                    )
            );
            assert!(
                ok,
                "FieldSpec/FieldAccessor mismatch for '{}': spec={:?}",
                key.key, key.spec
            );
        }
    }

    #[test]
    fn clamp_covers_all_ranged_keys() {
        use crate::settings::clamp_settings_to_spec;

        let mut s = Settings::default();

        // Set every ranged field to an out-of-range value.
        for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
            let accessor = find_binding(key.key).unwrap();
            match (&key.spec, accessor) {
                (FieldSpec::Float { max, .. }, FieldAccessor::F32 { set, .. }) => {
                    set(&mut s, *max as f32 + 100.0);
                }
                // Guards skip maxes at the integer-type upper bound — saturating_add(1)
                // would be a no-op, so no out-of-range value is produced for clamp to fix.
                (FieldSpec::Int { max, .. }, FieldAccessor::U8 { set, .. }) if *max < 255 => {
                    set(&mut s, (*max as u8).saturating_add(1));
                }
                (FieldSpec::Int { max, .. }, FieldAccessor::U32 { set, .. })
                    if *max < u32::MAX as u64 =>
                {
                    set(&mut s, (*max as u32).saturating_add(1));
                }
                (FieldSpec::Int { max, .. }, FieldAccessor::U64 { set, .. }) if *max < u64::MAX => {
                    set(&mut s, max.saturating_add(1));
                }
                (FieldSpec::Enum { .. }, FieldAccessor::Str { set, .. }) => {
                    set(&mut s, "INVALID_VALUE_FOR_TEST".to_string());
                }
                _ => {}
            }
        }

        clamp_settings_to_spec(&mut s);

        // Verify every ranged field was actually clamped.
        for key in all_keys().iter().filter(|k| k.file == ConfigFile::Settings) {
            let accessor = find_binding(key.key).unwrap();
            match (&key.spec, accessor) {
                (FieldSpec::Float { max, .. }, FieldAccessor::F32 { get, .. }) => {
                    let val = get(&s);
                    assert!(
                        val <= *max as f32,
                        "Float key '{}' not clamped: {} > {}",
                        key.key,
                        val,
                        max
                    );
                }
                (FieldSpec::Int { max, .. }, FieldAccessor::U8 { get, .. }) => {
                    assert!((get(&s) as u64) <= *max, "U8 key '{}' not clamped", key.key);
                }
                (FieldSpec::Int { max, .. }, FieldAccessor::U32 { get, .. }) => {
                    assert!(
                        (get(&s) as u64) <= *max,
                        "U32 key '{}' not clamped",
                        key.key
                    );
                }
                (FieldSpec::Int { max, .. }, FieldAccessor::U64 { get, .. }) => {
                    assert!(get(&s) <= *max, "U64 key '{}' not clamped", key.key);
                }
                (FieldSpec::Enum { variants }, FieldAccessor::Str { get, .. }) => {
                    let val = get(&s);
                    assert!(
                        variants.contains(&val),
                        "Enum key '{}' not reset: '{}'",
                        key.key,
                        val
                    );
                }
                _ => {}
            }
        }
    }
}
