use super::super::settings_session::{
    LeaseResult, SettingsAdapters, SettingsChoiceCategory, SettingsSelection, SettingsSessionCode,
    TemporaryActivation, TemporaryDevice, TemporaryDeviceCompletion, TemporarySettingsKind,
    TemporarySettingsParameters,
};
use super::DesktopApplication;
use crate::ptt::gamepad_source::{Candidate, GamepadSource};
use crate::ptt::PttTxSlot;
use crate::wiring::RuntimeWiring;
use futures_util::future::BoxFuture;
use std::sync::{Arc, OnceLock, Weak};
use tokio::sync::oneshot;
use uuid::Uuid;

type Code = SettingsSessionCode;
pub(super) type GamepadApplication = Arc<OnceLock<Weak<DesktopApplication>>>;

pub(super) fn register(
    adapters: &mut SettingsAdapters,
    application: GamepadApplication,
) -> Result<(), Code> {
    let choices_application = application.clone();
    adapters.register_choices(SettingsChoiceCategory::Gamepad, move |emit| {
        wiring(&choices_application)?.gamepad_source.choices(emit)
    })?;
    adapters.register_device(
        TemporarySettingsKind::BindingListen,
        |_| Ok(()),
        move |parameters| {
            let TemporarySettingsParameters::BindingListen {
                gamepad,
                aircraft_key,
                slot,
                draft_id,
                expected_revision,
            } = parameters
            else {
                return Err(Code::InvalidRequest);
            };
            let wiring = wiring(&application)?;
            let source = wiring.gamepad_source.clone();
            source.resolve(gamepad)?;
            if wiring.ptt_handler.is_listening() {
                return Err(Code::Busy);
            }
            Ok(Box::new(BindingObserver {
                source,
                selection: gamepad.clone(),
                id: Uuid::new_v4(),
                result: None,
                requested: false,
                aircraft_key: aircraft_key.clone(),
                slot: *slot,
                draft_id: draft_id.clone(),
                expected_revision: expected_revision.clone(),
            }))
        },
    )
}

fn wiring(application: &GamepadApplication) -> Result<Arc<RuntimeWiring>, Code> {
    application
        .get()
        .and_then(Weak::upgrade)
        .and_then(|application| application.wiring())
        .ok_or(Code::Unavailable)
}

struct BindingObserver {
    source: GamepadSource,
    selection: SettingsSelection,
    id: Uuid,
    result: Option<oneshot::Receiver<Candidate>>,
    requested: bool,
    aircraft_key: String,
    slot: PttTxSlot,
    draft_id: String,
    expected_revision: String,
}

impl TemporaryDevice for BindingObserver {
    fn start(&mut self, activation: TemporaryActivation) -> BoxFuture<'_, Result<(), Code>> {
        Box::pin(async move {
            self.requested = true;
            self.result = Some(
                self.source
                    .arm(self.selection.clone(), self.id, activation)
                    .await?,
            );
            Ok(())
        })
    }

    fn observe<'a>(
        &'a mut self,
        _report: &'a mut (dyn FnMut(LeaseResult) + Send),
    ) -> BoxFuture<'a, Result<TemporaryDeviceCompletion, Code>> {
        Box::pin(async {
            let candidate = self
                .result
                .as_mut()
                .expect("started observer has a candidate receiver")
                .await
                .map_err(|_| Code::Unavailable)??;
            Ok(TemporaryDeviceCompletion::Succeeded(LeaseResult::Binding {
                draft_id: self.draft_id.clone(),
                aircraft_key: self.aircraft_key.clone(),
                slot: self.slot,
                expected_revision: self.expected_revision.clone(),
                candidate,
            }))
        })
    }

    fn cleanup(&mut self) -> BoxFuture<'_, Result<(), Code>> {
        Box::pin(async {
            if self.requested {
                self.source.remove(self.id).await;
            }
            Ok(())
        })
    }
}
