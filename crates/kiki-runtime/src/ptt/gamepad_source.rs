//! The flight input loop owns the catalog and the single temporary observer.

use super::joystick::GamepadInfo;
use super::{JoystickButton, PttBinding, PttHandler, PttTxSlot};
use crate::application::settings_session::{
    SettingsChoice, SettingsChoiceAvailability, SettingsSelection, SettingsSessionCode,
    TemporaryActivation,
};
use gilrs::{GamepadId, Gilrs};
use parking_lot::Mutex;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

type Code = SettingsSessionCode;
pub(crate) type Candidate = Result<PttBinding, Code>;

struct SourceDevice {
    choice_id: String,
    info: GamepadInfo,
    label: String,
}

struct Catalog {
    revision: String,
    choices: Vec<SettingsChoice>,
}

impl Catalog {
    fn resolve(&self, selection: &SettingsSelection) -> Result<(), Code> {
        if selection.generation != self.revision {
            return Err(Code::StaleRevision);
        }
        let available = self.choices.iter().any(|choice| {
            choice.id == selection.id
                && matches!(choice.availability, SettingsChoiceAvailability::Available)
        });
        available.then_some(()).ok_or(Code::Unavailable)
    }
}

#[derive(Clone)]
pub(crate) struct GamepadSource {
    catalog: Arc<Mutex<Option<Arc<Catalog>>>>,
    commands: mpsc::Sender<Command>,
    inbox: Arc<Mutex<Option<mpsc::Receiver<Command>>>>,
}

impl Default for GamepadSource {
    fn default() -> Self {
        // At most one admitted observer owns an arm or removal request.
        let (commands, inbox) = mpsc::channel(1);
        Self {
            catalog: Arc::new(Mutex::new(None)),
            commands,
            inbox: Arc::new(Mutex::new(Some(inbox))),
        }
    }
}

impl GamepadSource {
    fn snapshot(&self) -> Result<Arc<Catalog>, Code> {
        self.catalog.lock().clone().ok_or(Code::Unavailable)
    }

    pub(crate) fn choices(
        &self,
        emit: &mut dyn FnMut(SettingsChoice) -> Result<(), Code>,
    ) -> Result<String, Code> {
        let catalog = self.snapshot()?;
        for choice in &catalog.choices {
            emit(choice.clone())?;
        }
        Ok(catalog.revision.clone())
    }

    pub(crate) fn resolve(&self, selection: &SettingsSelection) -> Result<(), Code> {
        self.snapshot()?.resolve(selection)
    }

    pub(crate) async fn arm(
        &self,
        selection: SettingsSelection,
        observer_id: Uuid,
        activation: TemporaryActivation,
    ) -> Result<oneshot::Receiver<Candidate>, Code> {
        let (candidate, observe) = oneshot::channel();
        let (accept, accepted) = oneshot::channel();
        self.commands
            .send(Command::Arm {
                selection,
                observer_id,
                activation,
                candidate,
                accept,
            })
            .await
            .map_err(|_| Code::Unavailable)?;
        accepted.await.map_err(|_| Code::Unavailable)??;
        Ok(observe)
    }

    pub(crate) async fn remove(&self, observer_id: Uuid) {
        let (ack, detached) = oneshot::channel();
        if self
            .commands
            .send(Command::Remove { observer_id, ack })
            .await
            .is_ok()
        {
            // Closure also confirms retirement. The receiver lives in the
            // input loop and drops after the loop's observer has been dropped.
            let _ = detached.await;
        }
    }

    pub(super) fn input_owner(&self) -> InputOwner {
        InputOwner {
            commands: self.inbox.lock().take().expect("one input owner"),
            published: self.catalog.clone(),
            observer: None,
            devices: BTreeMap::new(),
            catalog: None,
            publish_pending: true,
        }
    }
}

enum Command {
    Arm {
        selection: SettingsSelection,
        observer_id: Uuid,
        activation: TemporaryActivation,
        candidate: oneshot::Sender<Candidate>,
        accept: oneshot::Sender<Result<(), Code>>,
    },
    Remove {
        observer_id: Uuid,
        ack: oneshot::Sender<()>,
    },
}

struct Observer {
    id: Uuid,
    source: usize,
    choice_id: String,
    armed_at: SystemTime,
    candidate: oneshot::Sender<Candidate>,
}

pub(super) struct InputOwner {
    // Keep the observer before the receiver in Rust's field drop order.
    observer: Option<Observer>,
    commands: mpsc::Receiver<Command>,
    published: Arc<Mutex<Option<Arc<Catalog>>>>,
    devices: BTreeMap<usize, SourceDevice>,
    catalog: Option<Arc<Catalog>>,
    publish_pending: bool,
}

impl InputOwner {
    pub(super) fn connect(&mut self, gilrs: &Gilrs, id: GamepadId) {
        let info = super::joystick::gamepad_info(gilrs, id);
        #[cfg(windows)]
        let label = {
            let device = gilrs.gamepad(id);
            super::controller_name::registered_name(device.vendor_id(), device.product_id())
                .unwrap_or_else(|| info.name.clone())
        };
        #[cfg(not(windows))]
        let label = info.name.clone();
        self.add_device(id.into(), info, label);
    }

    fn add_device(&mut self, source: usize, info: GamepadInfo, label: String) {
        self.devices.insert(
            source,
            SourceDevice {
                choice_id: Uuid::new_v4().to_string(),
                info,
                label,
            },
        );
        self.update_catalog();
    }

    pub(super) fn disconnect(&mut self, id: GamepadId) {
        if self.devices.remove(&id.into()).is_some() {
            self.update_catalog();
        }
    }

    pub(super) fn controls(&mut self, handler: &PttHandler) {
        if self.catalog.is_none() {
            self.update_catalog();
        }
        if self.publish_pending {
            // Flight input must never wait for a settings consumer.
            if let Some(mut published) = self.published.try_lock() {
                *published = self.catalog.clone();
                self.publish_pending = false;
            }
        }
        match self.commands.try_recv() {
            Ok(Command::Arm {
                selection,
                observer_id,
                activation,
                candidate,
                accept,
            }) => {
                let result = self.arm(&selection, observer_id, candidate, handler, activation);
                let _ = accept.send(result);
            }
            Ok(Command::Remove { observer_id, ack }) => {
                if self.observer.as_ref().is_some_and(|o| o.id == observer_id) {
                    self.observer = None;
                }
                let _ = ack.send(());
            }
            Err(_) => {}
        }
    }

    fn arm(
        &mut self,
        selection: &SettingsSelection,
        observer_id: Uuid,
        candidate: oneshot::Sender<Candidate>,
        handler: &PttHandler,
        activation: TemporaryActivation,
    ) -> Result<(), Code> {
        if self.observer.is_some() || handler.is_listening() {
            return Err(Code::Busy);
        }
        self.catalog
            .as_ref()
            .ok_or(Code::Unavailable)?
            .resolve(selection)
            .map_err(|_| Code::Unavailable)?;
        let (&source, _) = self
            .devices
            .iter()
            .find(|(_, device)| device.choice_id == selection.id)
            .ok_or(Code::Unavailable)?;
        let choice_id = selection.id.clone();
        // Fence the actual publication, after queue waits and allocation.
        activation.activate(|| {
            self.observer = Some(Observer {
                id: observer_id,
                source,
                choice_id,
                armed_at: SystemTime::now(),
                candidate,
            });
        })
    }

    pub(super) fn route_press(
        &mut self,
        handler: &PttHandler,
        source: usize,
        time: SystemTime,
        button: JoystickButton,
        capture_eligible: bool,
    ) -> Result<Option<PttTxSlot>, PttTxSlot> {
        let (flight_result, legacy_captured) = handler.route_joystick_button_down(&button);
        let eligible = capture_eligible
            && self
                .observer
                .as_ref()
                .is_some_and(|observer| observer.source == source && time >= observer.armed_at);
        if eligible {
            let observer = self.observer.take().expect("matching observer");
            // One record per observer, never a trace of the flight input stream.
            // Keep backend event time distinct from observer installation time.
            log::debug!(
                "Settings binding press: source={source} code={} event_time={time:?} armed_at={:?} legacy_captured={legacy_captured}",
                button.button_code,
                observer.armed_at,
            );
            let result = if legacy_captured {
                Err(Code::Busy)
            } else {
                Ok(PttBinding {
                    display_name: format!("Button {}", button.button_code),
                    button,
                })
            };
            let _ = observer.candidate.send(result);
        }
        flight_result
    }

    fn update_catalog(&mut self) {
        let mut aliases = BTreeMap::new();
        for device in self.devices.values() {
            *aliases
                .entry((&device.info.uuid, &device.info.name))
                .or_insert(0) += 1;
        }
        let choices = self
            .devices
            .values()
            .map(|device| {
                let info = &device.info;
                let supported = aliases[&(&info.uuid, &info.name)] == 1
                    && !info.name.is_empty()
                    && crate::configuration::valid_ptt_binding_fields(
                        &info.name,
                        "Button",
                        Some(&info.uuid),
                    );
                SettingsChoice {
                    id: device.choice_id.clone(),
                    label: device.label.clone(),
                    saved_selection: None,
                    is_default: false,
                    availability: if supported {
                        SettingsChoiceAvailability::Available
                    } else {
                        SettingsChoiceAvailability::Unavailable
                    },
                }
            })
            .collect::<Vec<_>>();
        if self.observer.as_ref().is_some_and(|observer| {
            !choices.iter().any(|choice| {
                choice.id == observer.choice_id
                    && matches!(choice.availability, SettingsChoiceAvailability::Available)
            })
        }) {
            let observer = self.observer.take().expect("invalidated observer");
            let _ = observer.candidate.send(Err(Code::Unavailable));
        }
        self.catalog = Some(Arc::new(Catalog {
            revision: Uuid::new_v4().to_string(),
            choices,
        }));
        self.publish_pending = true;
    }
}

impl Drop for InputOwner {
    fn drop(&mut self) {
        self.observer = None;
        *self.published.lock() = None;
        self.commands.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::settings_session::temporary_activation_fixture;
    use std::time::Duration;

    fn gamepad(name: &str) -> GamepadInfo {
        GamepadInfo {
            uuid: "controller-model".into(),
            name: name.into(),
        }
    }

    async fn arm(
        source: &GamepadSource,
        input: &mut InputOwner,
        handler: &PttHandler,
        selection: SettingsSelection,
    ) -> oneshot::Receiver<Candidate> {
        let (activation, _revoke) = temporary_activation_fixture(Duration::from_secs(30));
        let mut arm = Box::pin(source.arm(selection, Uuid::new_v4(), activation));
        assert!(futures_util::poll!(&mut arm).is_pending());
        input.controls(handler);
        arm.await.expect("source accepted observer")
    }

    fn selection(source: &GamepadSource) -> SettingsSelection {
        let catalog = source.snapshot().unwrap();
        SettingsSelection {
            id: catalog.choices[0].id.clone(),
            generation: catalog.revision.clone(),
        }
    }

    #[tokio::test]
    async fn selected_press_is_observed_without_consuming_flight_routing() {
        let source = GamepadSource::default();
        let mut input = source.input_owner();
        let handler = PttHandler::new();
        input.add_device(0, gamepad("Throttle"), "LEFT VPC Throttle MT-50CM3".into());
        input.add_device(1, gamepad("Stick"), "Stick".into());
        input.controls(&handler);
        assert_eq!(
            source.snapshot().unwrap().choices[0].label,
            "LEFT VPC Throttle MT-50CM3"
        );
        let mut capture = arm(&source, &mut input, &handler, selection(&source)).await;

        let button = JoystickButton {
            device_uuid: Some("controller-model".into()),
            device_name: "Throttle".into(),
            button_code: 7,
        };
        handler.set_binding(
            PttTxSlot::TX2,
            Some(PttBinding {
                button: button.clone(),
                display_name: "Flight transmit".into(),
            }),
        );
        let earlier = SystemTime::now() - Duration::from_secs(1);
        let _ = input.route_press(&handler, 0, earlier, button.clone(), true);
        let _ = input.route_press(&handler, 1, SystemTime::now(), button.clone(), true);
        handler.on_joystick_button_up(&button);
        assert!(matches!(
            capture.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));

        assert_eq!(
            input.route_press(&handler, 0, SystemTime::now(), button.clone(), true),
            Ok(Some(PttTxSlot::TX2))
        );
        assert_eq!(capture.await.unwrap().unwrap().button, button);
        assert!(handler.is_pressed());
        handler.on_joystick_button_up(&button);
        assert!(!handler.is_pressed());
    }

    #[tokio::test]
    async fn ignored_axis_presses_preserve_capture_and_existing_flight_bindings() {
        // Injected mapped-stream fixtures, not raw hardware/threshold execution.
        // Pinned gilrs can emit a press after a tiny change to an already-high
        // axis with unknown mapped state, or after a fresh threshold crossing.
        // A steady held reading emits nothing; arming must not replay it.
        for (scenario, axis_code) in [
            (
                "already high, tiny jitter, unknown mapped state",
                0x0001_0003,
            ),
            ("fresh trigger threshold crossing", 0x0001_0004),
            ("another analog axis mapped as a button", 0x0001_0009),
        ] {
            let source = GamepadSource::default();
            let mut input = source.input_owner();
            let handler = PttHandler::new();
            input.add_device(0, gamepad("Throttle"), "Throttle".into());
            input.controls(&handler);
            let button = |button_code| JoystickButton {
                device_uuid: Some("controller-model".into()),
                device_name: "Throttle".into(),
                button_code,
            };
            handler.set_binding(
                PttTxSlot::TX1,
                Some(PttBinding {
                    button: button(axis_code),
                    display_name: "Existing analog-derived flight binding".into(),
                }),
            );
            handler.set_binding(
                PttTxSlot::TX2,
                Some(PttBinding {
                    button: button(18),
                    display_name: "Physical flight button".into(),
                }),
            );
            let mut capture = arm(&source, &mut input, &handler, selection(&source)).await;
            // Arming alone never replays an already-held state as a press.
            assert!(matches!(
                capture.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            let armed_at = input.observer.as_ref().unwrap().armed_at;
            assert_eq!(
                input.route_press(&handler, 0, armed_at, button(axis_code), false),
                Ok(Some(PttTxSlot::TX1)),
                "{scenario} still follows its persisted flight binding"
            );
            assert!(matches!(
                capture.try_recv(),
                Err(oneshot::error::TryRecvError::Empty)
            ));
            assert!(input.observer.is_some(), "{scenario} cannot retire capture");
            assert_eq!(handler.active_channel(), Some(PttTxSlot::TX1));
            handler.on_joystick_button_up(&button(axis_code));
            assert!(!handler.is_pressed());

            assert_eq!(
                input.route_press(
                    &handler,
                    0,
                    armed_at + Duration::from_millis(2),
                    button(18),
                    true
                ),
                Ok(Some(PttTxSlot::TX2))
            );
            assert_eq!(capture.await.unwrap().unwrap().button, button(18));
            assert!(input.observer.is_none());
            handler.on_joystick_button_up(&button(18));
            assert!(!handler.is_pressed());
        }
    }

    #[tokio::test]
    async fn a_steady_held_axis_is_not_replayed_when_capture_arms() {
        let source = GamepadSource::default();
        let mut input = source.input_owner();
        let handler = PttHandler::new();
        input.add_device(0, gamepad("Throttle"), "Throttle".into());
        input.controls(&handler);
        let button = |code| JoystickButton {
            device_uuid: Some("controller-model".into()),
            device_name: "Throttle".into(),
            button_code: code,
        };
        let axis = button(0x0001_0003);
        handler.set_binding(
            PttTxSlot::TX1,
            Some(PttBinding {
                button: axis.clone(),
                display_name: "Existing axis binding".into(),
            }),
        );
        assert_eq!(
            input.route_press(&handler, 0, SystemTime::now(), axis.clone(), false),
            Ok(Some(PttTxSlot::TX1))
        );
        let mut capture = arm(&source, &mut input, &handler, selection(&source)).await;
        // A steady raw reading gives the loop no new event. Processing control
        // work cannot replay the already-pressed mapped state into the observer.
        input.controls(&handler);
        assert!(matches!(
            capture.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        assert!(handler.is_pressed());
        handler.on_joystick_button_up(&axis);
        let _ = input.route_press(&handler, 0, SystemTime::now(), button(18), true);
        assert_eq!(capture.await.unwrap().unwrap().button, button(18));
    }

    #[tokio::test]
    async fn eligible_hat_directions_are_captured_without_consuming_flight_input() {
        // Injected WGI switch and synthesized D-pad representations.
        for code in [
            0x0002_0000,
            0x0002_0001,
            u32::MAX - 3,
            u32::MAX - 2,
            u32::MAX - 1,
            u32::MAX,
        ] {
            let source = GamepadSource::default();
            let mut input = source.input_owner();
            let handler = PttHandler::new();
            input.add_device(0, gamepad("Throttle"), "Throttle".into());
            input.controls(&handler);
            let button = JoystickButton {
                device_uuid: Some("controller-model".into()),
                device_name: "Throttle".into(),
                button_code: code,
            };
            handler.set_binding(
                PttTxSlot::TX4,
                Some(PttBinding {
                    button: button.clone(),
                    display_name: "Existing hat binding".into(),
                }),
            );
            let capture = arm(&source, &mut input, &handler, selection(&source)).await;
            assert_eq!(
                input.route_press(&handler, 0, SystemTime::now(), button.clone(), true),
                Ok(Some(PttTxSlot::TX4))
            );
            assert_eq!(capture.await.unwrap().unwrap().button, button);
            assert!(handler.is_pressed());
            handler.on_joystick_button_up(&button);
            assert!(!handler.is_pressed());
        }
    }

    #[tokio::test]
    async fn reconnect_retires_old_identity_and_ambiguous_choices_are_unavailable() {
        let source = GamepadSource::default();
        let mut input = source.input_owner();
        let handler = PttHandler::new();
        input.add_device(0, gamepad("Throttle"), "LEFT VPC Throttle MT-50CM3".into());
        input.controls(&handler);
        let before = selection(&source);
        let capture = arm(&source, &mut input, &handler, before.clone()).await;

        input.add_device(0, gamepad("Throttle"), "LEFT VPC Throttle MT-50CM3".into());
        input.controls(&handler);
        assert!(matches!(
            capture.await.expect("failure sent"),
            Err(Code::Unavailable)
        ));
        assert_eq!(source.resolve(&before), Err(Code::StaleRevision));
        assert_ne!(selection(&source).id, before.id);

        input.add_device(1, gamepad("Throttle"), "LEFT VPC Throttle MT-50CM3".into());
        input.controls(&handler);
        assert_eq!(source.resolve(&selection(&source)), Err(Code::Unavailable));
        assert_eq!(source.snapshot().unwrap().choices.len(), 2);
    }

    #[tokio::test]
    async fn revoked_arm_cannot_publish_before_or_after_queue_admission() {
        for remove_before_arm in [false, true] {
            let source = GamepadSource::default();
            let mut input = source.input_owner();
            let handler = PttHandler::new();
            input.add_device(0, gamepad("Throttle"), "Throttle".into());
            input.controls(&handler);
            let observer_id = Uuid::new_v4();
            let (activation, revoke) = temporary_activation_fixture(Duration::from_secs(30));

            let mut removal = remove_before_arm.then(|| Box::pin(source.remove(observer_id)));
            if let Some(removal) = removal.as_mut() {
                assert!(futures_util::poll!(removal).is_pending());
            }
            let mut pending = Box::pin(source.arm(selection(&source), observer_id, activation));
            assert!(futures_util::poll!(&mut pending).is_pending());
            // Revocation is synchronous while Arm is queued, or while a prior
            // Remove fills the queue and Arm is still waiting to enqueue.
            revoke();
            if let Some(removal) = removal {
                input.controls(&handler);
                removal.await;
                assert!(input.observer.is_none());
                assert!(futures_util::poll!(&mut pending).is_pending());
            }
            input.controls(&handler);
            assert!(matches!(pending.await, Err(Code::Unavailable)));
            assert!(input.observer.is_none());

            let _capture = arm(&source, &mut input, &handler, selection(&source)).await;
            assert!(input.observer.is_some());
        }
    }

    #[tokio::test]
    async fn cleanup_waits_for_the_input_owner_and_removes_only_its_observer() {
        let source = GamepadSource::default();
        let mut input = source.input_owner();
        let handler = PttHandler::new();
        input.add_device(0, gamepad("Throttle"), "LEFT VPC Throttle MT-50CM3".into());
        input.controls(&handler);
        let capture = arm(&source, &mut input, &handler, selection(&source)).await;
        let observer_id = input.observer.as_ref().unwrap().id;

        let mut foreign_remove = Box::pin(source.remove(Uuid::new_v4()));
        assert!(futures_util::poll!(&mut foreign_remove).is_pending());
        input.controls(&handler);
        foreign_remove.await;
        assert!(input.observer.is_some());

        let mut remove = Box::pin(source.remove(observer_id));
        assert!(futures_util::poll!(&mut remove).is_pending());
        assert!(input.observer.is_some());
        input.controls(&handler);
        remove.await;
        assert!(input.observer.is_none());
        assert!(capture.await.is_err());
    }
}
