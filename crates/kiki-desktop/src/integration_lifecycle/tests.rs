use super::*;
use crate::fence_failed_setup;

#[tokio::test(start_paused = true)]
async fn administration_observation_expires_at_five_seconds_without_dropping_cleanup() {
    use std::{task::Poll, time::Duration};
    use tokio::sync::oneshot;

    let (release, held) = oneshot::channel();
    let (started, mut start_seen) = oneshot::channel();
    let mut administration = std::pin::pin!(async {
        started.send(()).unwrap();
        held.await.expect("cleanup release")
    });
    {
        let mut observation = std::pin::pin!(observe_administration(administration.as_mut()));
        assert_eq!(futures_util::poll!(&mut observation), Poll::Pending);
        start_seen.try_recv().expect("observation started cleanup");

        tokio::time::advance(Duration::from_millis(4_999)).await;
        assert_eq!(futures_util::poll!(&mut observation), Poll::Pending);
        tokio::time::advance(Duration::from_millis(1)).await;
        assert_eq!(futures_util::poll!(&mut observation), Poll::Ready(None));
    }
    assert_eq!(futures_util::poll!(administration.as_mut()), Poll::Pending);
    release.send(true).expect("original cleanup still owns the receiver");
    assert!(administration.await);
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn product_admission_preserves_all_temporary_settings_capabilities() {
    use kiki_core::paths::{AppMode, AppPaths};
    use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
    use kiki_runtime::application::settings_session::{
        SettingsAction, SettingsChoiceCategory, SettingsOutcome, TemporarySettingsKind,
    };
    let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
    let root = temp.path().join("Kiki");
    let paths = AppPaths {
        config: root.join("config"),
        frontend_settings_root: root.join("frontend"),
        logs: root.join("logs"),
        dcs_backups: root.join("backups"),
        dcs_patcher: root.join("patcher"),
        runtime: root.join("runtime"),
        sessions: root.join("sessions"),
        mode: AppMode::Custom(root.clone()),
        root,
    };
    run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
    let IntegrationAdmission::Primary(host) =
        admit_product_integration(&paths, || Box::pin(async { false }))
            .await
            .unwrap()
    else {
        panic!("expected primary Integration")
    };
    let session = host.open_settings_view(1).unwrap();
    let outcome = host
        .settings_request(
            uuid::Uuid::parse_str(&session.session_id).unwrap(),
            SettingsAction::Choices {
                category: SettingsChoiceCategory::Capabilities,
            },
        )
        .await
        .unwrap();
    assert!(host.retire().await);
    let SettingsOutcome::Choices(choices) = outcome else {
        panic!("expected production capabilities")
    };
    for kind in [
        TemporarySettingsKind::CaptureTest,
        TemporarySettingsKind::BindingListen,
        TemporarySettingsKind::SamplePlayback,
        TemporarySettingsKind::VrPreview,
    ] {
        assert!(choices.supported_kinds.contains(&kind), "missing {kind:?}");
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_partial_integration_setup_fences_and_rebinds() {
    use kiki_core::paths::{AppMode, AppPaths};
    use kiki_runtime::application::identity::{run_stopped_identity_action, IdentityAction};
    let temp = tempfile::tempdir_in(std::env::var_os("APPDATA").unwrap()).unwrap();
    let root = temp.path().join("Kiki");
    let paths = AppPaths {
        config: root.join("config"),
        frontend_settings_root: root.join("frontend"),
        logs: root.join("logs"),
        dcs_backups: root.join("backups"),
        dcs_patcher: root.join("patcher"),
        runtime: root.join("runtime"),
        sessions: root.join("sessions"),
        mode: AppMode::Custom(root.clone()),
        root,
    };
    run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
    let IntegrationAdmission::Primary(host) =
        IntegrationHost::admit(&paths, || Box::pin(async { false }))
            .await
            .unwrap()
    else {
        panic!("expected primary")
    };
    let result = fence_failed_setup(Err::<(), _>("partial setup failed"), || drop(host.retire()));
    assert!(result.is_err());
    assert!(!host.allows_settings());
    assert!(host.retire().await);
    drop(host);
    let IntegrationAdmission::Primary(rebound) =
        IntegrationHost::admit(&paths, || Box::pin(async { false }))
            .await
            .unwrap()
    else {
        panic!("expected rebind")
    };
    assert!(rebound.retire().await);
}
