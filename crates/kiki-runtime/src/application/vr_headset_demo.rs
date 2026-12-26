//! Settings-owned demo on the current ordinary VR producer.

use super::settings_session::{
    LeaseResult, SettingsAdapters, SettingsSessionCode, TemporaryActivation, TemporaryDevice,
    TemporaryDeviceCompletion, TemporarySettingsKind, TemporarySettingsParameters,
};
use futures_util::future::BoxFuture;
use kiki_vr::headset_demo::{
    DemoPublicationGate, DemoStatus, HeadsetDemoOperation, HeadsetDemoRequest,
};
use parking_lot::Mutex;
use std::{
    sync::{Arc, Weak},
    time::Duration,
};

const POLL: Duration = Duration::from_millis(50);

impl DemoPublicationGate for TemporaryActivation {
    fn publish(&self, commit: &mut dyn FnMut() -> bool) -> bool {
        self.activate(commit).unwrap_or(false)
    }
}

fn draft(
    parameters: &TemporarySettingsParameters,
) -> Result<(String, kiki_vr::VrSettings), SettingsSessionCode> {
    let TemporarySettingsParameters::VrHeadsetDemo { draft_id, settings } = parameters else {
        return Err(SettingsSessionCode::InvalidRequest);
    };
    let settings = crate::configuration::validate_vr_preview_draft(settings)
        .map_err(|_| SettingsSessionCode::InvalidRequest)?;
    super::vr_colors::validate(&settings.style_overrides)?;
    Ok((draft_id.clone(), settings.into()))
}

pub(super) fn register(adapters: &mut SettingsAdapters) -> Result<(), SettingsSessionCode> {
    let application = adapters.headset_demo_application.clone();
    adapters.register_device(
        TemporarySettingsKind::VrHeadsetDemo,
        |parameters| draft(parameters).map(|_| ()),
        move |parameters| {
            let (draft_id, settings) = draft(parameters)?;
            Ok(Box::new(Demo {
                draft_id,
                settings,
                application: application.clone(),
                operation: None,
            }))
        },
    )
}

struct Demo {
    draft_id: String,
    settings: kiki_vr::VrSettings,
    application: Arc<Mutex<Weak<super::DesktopApplication>>>,
    operation: Option<Arc<HeadsetDemoOperation>>,
}

impl Demo {
    async fn retire(&self) {
        if let Some(operation) = &self.operation {
            operation.cancel();
            while !matches!(
                operation.status(),
                DemoStatus::Removed | DemoStatus::Unavailable
            ) {
                tokio::time::sleep(POLL).await;
            }
        }
    }
}

impl TemporaryDevice for Demo {
    fn start(
        &mut self,
        activation: TemporaryActivation,
    ) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        Box::pin(async move {
            let application = self
                .application
                .lock()
                .upgrade()
                .ok_or(SettingsSessionCode::Unavailable)?;
            let wiring = application
                .wiring()
                .ok_or(SettingsSessionCode::Unavailable)?;
            let endpoint = wiring
                .with_application_vr(|handle| handle.headset_demo_endpoint())
                .flatten()
                .ok_or(SettingsSessionCode::Unavailable)?;
            let operation = HeadsetDemoOperation::new(Arc::new(activation));
            self.operation = Some(operation.clone());
            endpoint
                .begin(HeadsetDemoRequest {
                    settings: self.settings.clone(),
                    operation,
                })
                .map_err(|error| match error {
                    kiki_vr::VrWorkerError::Retiring
                    | kiki_vr::VrWorkerError::QueueFull
                    | kiki_vr::VrWorkerError::Disconnected => SettingsSessionCode::Unavailable,
                })
        })
    }

    fn observe<'a>(
        &'a mut self,
        report: &'a mut (dyn FnMut(LeaseResult) + Send),
    ) -> BoxFuture<'a, Result<TemporaryDeviceCompletion, SettingsSessionCode>> {
        Box::pin(async move {
            let operation = self.operation.as_ref().expect("started headset demo");
            let mut reported = false;
            loop {
                match operation.status() {
                    DemoStatus::Published if !reported => {
                        report(LeaseResult::HeadsetDemo {
                            draft_id: self.draft_id.clone(),
                            published: true,
                        });
                        reported = true;
                    }
                    DemoStatus::Removed | DemoStatus::Unavailable => {
                        return Err(SettingsSessionCode::Unavailable)
                    }
                    _ => {}
                }
                tokio::time::sleep(POLL).await;
            }
        })
    }

    fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        Box::pin(async move {
            self.retire().await;
            Ok(())
        })
    }
    fn confirm_retirement(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async move { self.retire().await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headset_demo_draft_validates_optional_colors() {
        crate::application::vr_colors::check_draft_colors(|settings| {
            let request = TemporarySettingsParameters::VrHeadsetDemo {
                draft_id: "demo".into(),
                settings,
            };
            let (id, settings) = draft(&request)?;
            assert_eq!(id, "demo");
            Ok(serde_json::to_value(settings.style_overrides).unwrap())
        });
    }

    #[tokio::test]
    async fn headset_demo_publication_uses_actual_lease_fence_after_queueing() {
        let (activation, revoke) =
            super::super::settings_session::temporary_activation_fixture(Duration::from_secs(1));
        let mut commits = 0;
        assert!(activation.publish(&mut || {
            commits += 1;
            true
        }));
        revoke();
        assert!(!activation.publish(&mut || {
            commits += 1;
            true
        }));
        assert_eq!(commits, 1);
    }

    #[tokio::test]
    async fn headset_demo_without_current_application_cannot_allocate_or_publish() {
        let mut adapters = SettingsAdapters::default();
        register(&mut adapters).unwrap();
        let mut demo = Demo {
            draft_id: "draft".into(),
            settings: kiki_vr::VrSettings::default(),
            application: adapters.headset_demo_application.clone(),
            operation: None,
        };
        let (activation, _) =
            super::super::settings_session::temporary_activation_fixture(Duration::from_secs(1));
        assert_eq!(
            demo.start(activation).await,
            Err(SettingsSessionCode::Unavailable)
        );
        assert!(demo.operation.is_none());
        assert_eq!(demo.cleanup().await, Ok(()));
    }
}
