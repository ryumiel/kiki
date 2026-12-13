//! Private ts-rs export coverage, shared by ordinary tests and explicit codegen.
use kiki_desktop_contracts as contracts;
use std::any::TypeId;
use std::collections::HashSet;
use std::path::{Component, Path};
use ts_rs::{TypeVisitor, TS};

// Register independent roots here. Dependencies are discovered by ts-rs, not by
// the import injector's map. Keep iOS aligned with its existing module population.
macro_rules! roots {
    ($action:ident) => {
        $action!(contracts::error::DesktopErrorKind);
        $action!(contracts::error::DesktopErrorCode);
        $action!(contracts::audio_status::AudioStatusSnapshot);
        $action!(contracts::client::ClientSnapshot);
        $action!(contracts::client::ConfirmationOperation);
        $action!(contracts::client::NativeStateSubscription);
        $action!(contracts::client::NativeStateEnvelope);
        $action!(contracts::client::NativeStateInvalidation);
        $action!(contracts::client::NativeOwnedEffectRequest);
        $action!(contracts::client::NativeOwnedEffectReservation);
        #[cfg(not(target_os = "ios"))]
        {
            $action!(contracts::configuration::ConfigurationSnapshot);
            $action!(contracts::configuration::ConfigurationUpdate);
            $action!(contracts::configuration::ConfigurationCommit);
            $action!(contracts::configuration::ConfigurationProjection);
            $action!(contracts::configuration::CredentialStatus);
            $action!(contracts::rio_voice::RioPreferences);
            $action!(contracts::rio_voice::RioVoiceStatus);
            $action!(contracts::settings_session::SettingsSession);
            $action!(contracts::settings_session::SettingsAction);
            $action!(contracts::settings_session::SettingsOutcome);
            $action!(contracts::settings::DcsPromptPair);
            $action!(contracts::general_settings::Target);
            $action!(contracts::general_settings::Update);
            $action!(contracts::general_settings::Reply);
            $action!(contracts::feedback::FeedbackDraft);
            $action!(contracts::feedback::FeedbackRecord);
            $action!(contracts::feedback::FeedbackReply);
            $action!(contracts::markdown_inspector::MarkdownInspectorView);
            $action!(contracts::markdown_inspector::MarkdownInspectorAction);
            $action!(contracts::presentation::SettingsPresentationVisibility);
            $action!(contracts::bootstrap::DeploymentMode);
            $action!(contracts::bootstrap::BootstrapSnapshot);
            $action!(contracts::events::ConnectivityChangedPayload);
            $action!(contracts::events::CommsChangedPayload);
            $action!(contracts::events::FlightContextChangedPayload);
        }
    };
}

fn safe_output_path(path: &Path) -> bool {
    // Validate both separator spellings on every host, including drive/UNC syntax.
    let text = path.to_string_lossy();
    !text.is_empty()
        && !text.contains(':')
        && !text.starts_with(['/', '\\'])
        && text
            .split(['/', '\\'])
            .all(|part| !matches!(part, "" | "." | ".."))
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

#[derive(Default)]
struct Preflight {
    seen: HashSet<TypeId>,
    error: Option<String>,
}

impl TypeVisitor for Preflight {
    fn visit<T: TS + 'static + ?Sized>(&mut self) {
        if self.error.is_some() || !self.seen.insert(TypeId::of::<T>()) {
            return;
        }
        if let Some(path) = T::output_path() {
            if !safe_output_path(path) {
                self.error = Some(format!("unsafe ts-rs output path: {}", path.display()));
                return;
            }
            T::visit_dependencies(self);
        }
    }
}

fn checked_export<T: TS + 'static>(root: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut preflight = Preflight::default();
    preflight.visit::<T>();
    if let Some(error) = preflight.error {
        return Err(error.into());
    }
    T::export_all_to(root)?;
    Ok(())
}

fn export_roots(root: &Path) {
    let mut preflight = Preflight::default();
    macro_rules! validate {
        ($ty:ty) => {
            preflight.visit::<$ty>()
        };
    }
    roots!(validate);
    assert!(preflight.error.is_none(), "{:?}", preflight.error);
    // All roots and their closures passed before ts-rs can write its first file.
    macro_rules! export {
        ($ty:ty) => {
            checked_export::<$ty>(root).expect("private ts-rs export")
        };
    }
    roots!(export);
}

#[test]
fn export_bindings() {
    let parent = std::env::var_os("KIKI_TSRS_STAGE_PARENT").map(std::path::PathBuf::from);
    let staging = match &parent {
        Some(parent) => {
            assert!(parent.is_absolute(), "staging parent must be absolute");
            let metadata = std::fs::symlink_metadata(parent).expect("staging parent exists");
            assert!(metadata.is_dir() && !metadata.file_type().is_symlink());
            tempfile::Builder::new()
                .prefix("tsrs-")
                .tempdir_in(parent)
                .unwrap()
        }
        None => tempfile::tempdir().unwrap(),
    };
    export_roots(staging.path());
    assert!(std::fs::read_dir(staging.path()).unwrap().next().is_some());
    if parent.is_some() {
        // The Node invocation owns this parent and waits before cleanup.
        // Ordinary cargo test never retains exports.
        let _ = staging.keep();
    }
}

#[test]
fn rejects_escaping_paths_on_every_host() {
    for path in [
        "../escape.ts",
        "nested/../../escape.ts",
        "/escape.ts",
        "C:/escape.ts",
        "C:escape.ts",
        "\\\\server\\escape.ts",
        "nested\\..\\escape.ts",
        "./escape.ts",
    ] {
        assert!(!safe_output_path(Path::new(path)), "{path}");
    }
    assert!(safe_output_path(Path::new("nested/Valid.ts")));
}

#[test]
fn rejects_unsafe_transitive_path_before_export() {
    #[allow(dead_code)] // Type-only fixture: construction is irrelevant to path validation.
    #[derive(TS)]
    #[ts(export_to = "../escape.ts")]
    struct UnsafeDependency {
        value: String,
    }
    #[allow(dead_code)]
    #[derive(TS)]
    struct SafeRoot {
        dependency: UnsafeDependency,
    }
    let parent = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir_in(parent.path()).unwrap();
    let sentinel = parent.path().join("escape.ts");
    std::fs::write(&sentinel, "protected").unwrap();
    assert!(checked_export::<UnsafeDependency>(staging.path()).is_err());
    assert!(checked_export::<SafeRoot>(staging.path()).is_err());
    assert_eq!(std::fs::read_dir(staging.path()).unwrap().count(), 0);
    assert_eq!(std::fs::read_to_string(sentinel).unwrap(), "protected");
}

#[test]
fn independent_exports_do_not_share_outputs_or_cache() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    std::thread::scope(|scope| {
        scope.spawn(|| export_roots(first.path()));
        scope.spawn(|| export_roots(second.path()));
    });
    let mut names: Vec<_> = std::fs::read_dir(first.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    names.sort();
    assert!(!names.is_empty());
    for name in names {
        assert_eq!(
            std::fs::read(first.path().join(&name)).unwrap(),
            std::fs::read(second.path().join(&name)).unwrap()
        );
    }
}
