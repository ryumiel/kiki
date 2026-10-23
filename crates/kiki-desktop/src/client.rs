//! Desktop projection of the bounded native Rio attachment.
#[cfg(target_os = "macos")]
use crate::client_transport::{ClientTransport, Command, Endpoint};
use crate::error::{DesktopCommandError, DesktopErrorCode};
use parking_lot::Mutex;
use serde::Serialize;
#[cfg(target_os = "macos")]
use std::path::PathBuf;
use std::sync::Arc;
use tauri::State;
use ts_rs::TS;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
// Native transport is macOS-only; retain modes in the all-platform DTO shape.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum ConversationMode {
    Dcs,
    General,
    Training,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum TranscriptRole {
    Pilot,
    Rio,
    Tower,
    Instructor,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, TS)]
pub struct TranscriptEntry {
    pub id: String,
    #[ts(inline)]
    pub role: TranscriptRole,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, TS)]
#[ts(export, export_to = "../../../desktop/src/contracts/")]
pub struct ClientSnapshot {
    pub endpoint: String,
    pub service_ready: bool,
    pub authorized: bool,
    pub provider_ready: bool,
    pub input_ready: bool,
    pub output_ready: bool,
    pub core_ready: bool,
    #[ts(inline)]
    pub conversation_mode: Option<ConversationMode>,
    pub core_applicable: Option<bool>,
    pub operation_active: bool,
    pub operation_generation: u32,
    pub ptt_pressed: bool,
    pub selected_input: Option<String>,
    pub selected_output: Option<String>,
    pub available_inputs: Vec<String>,
    pub available_outputs: Vec<String>,
    pub device_names: std::collections::BTreeMap<String, String>,
    #[ts(inline)]
    pub transcript: Vec<TranscriptEntry>,
    pub observed_actions: Vec<String>,
    pub recovery: String,
    pub restart_required: bool,
}

pub struct ClientState {
    inner: Arc<Mutex<ClientSnapshot>>,
    #[cfg(target_os = "macos")]
    transport: Option<ClientTransport>,
}

impl ClientState {
    pub fn unavailable(endpoint: String) -> Self {
        Self::with_inventory(
            endpoint,
            crate::native_media::available_devices(true),
            crate::native_media::available_devices(false),
        )
    }
    #[cfg(target_os = "macos")]
    pub fn attached(endpoint: String) -> Self {
        Self::attached_configured(
            endpoint,
            std::env::var_os("KIKI_RIO_CLIENT_ENDPOINT").as_deref(),
        )
    }
    #[cfg(target_os = "macos")]
    fn attached_configured(endpoint: String, configured: Option<&std::ffi::OsStr>) -> Self {
        let selected = Endpoint::select(PathBuf::from(&endpoint), configured);
        let selected = match selected {
            Ok(selected) => selected,
            Err(reason) => {
                // Invalid configuration must not enumerate or prepare audio devices.
                let state =
                    Self::with_inventory("Invalid KIKI_RIO_CLIENT_ENDPOINT".into(), vec![], vec![]);
                state.inner.lock().recovery = reason;
                return state;
            }
        };
        let mut state = Self::unavailable(selected.label());
        {
            let mut snapshot = state.inner.lock();
            snapshot.recovery = "Checking the configured Rio endpoint".into();
            snapshot.input_ready = false;
            snapshot.output_ready = false;
        }
        state.transport = Some(ClientTransport::spawn(selected, Arc::clone(&state.inner)));
        state
    }
    fn with_inventory(endpoint: String, inputs: Vec<String>, outputs: Vec<String>) -> Self {
        let device_names = crate::native_media::device_names(&inputs, &outputs);
        let selected_input = inputs.first().cloned();
        let selected_output = outputs.first().cloned();
        let recovery = if cfg!(target_os = "macos") {
            "Rio is unavailable. Start the separately configured native Rio service, then explicitly Start a new operation."
        } else {
            "Native client device media is unsupported on this platform. Use local-runtime mode."
        };
        Self {
            inner: Arc::new(Mutex::new(ClientSnapshot {
                endpoint,
                service_ready: false,
                authorized: false,
                provider_ready: false,
                input_ready: selected_input.is_some(),
                output_ready: selected_output.is_some(),
                core_ready: false,
                conversation_mode: None,
                core_applicable: None,
                operation_active: false,
                operation_generation: 0,
                ptt_pressed: false,
                selected_input,
                selected_output,
                available_inputs: inputs,
                available_outputs: outputs,
                device_names,
                transcript: vec![],
                observed_actions: vec![],
                recovery: recovery.into(),
                restart_required: false,
            })),
            #[cfg(target_os = "macos")]
            transport: None,
        }
    }
    pub fn snapshot(&self) -> ClientSnapshot {
        self.inner.lock().clone()
    }
    pub fn start(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        let mut s = self.inner.lock();
        if s.restart_required {
            return Err(denied("restart Kiki before starting a new operation"));
        }
        if s.operation_active {
            return Ok(s.clone());
        }
        if !s.service_ready
            || !s.authorized
            || !mode_is_bound(&s)
            || !s.provider_ready
            || !s.input_ready
            || !s.output_ready
        {
            return Err(denied(
                "cannot start: Rio service, authorization, provider and devices must be ready",
            ));
        }
        s.operation_generation += 1;
        s.operation_active = true;
        Ok(s.clone())
    }
    pub fn end(&self) -> ClientSnapshot {
        #[cfg(target_os = "macos")]
        if let Some(transport) = &self.transport {
            transport.end_now();
        }
        let mut s = self.inner.lock();
        s.operation_active = false;
        s.ptt_pressed = false;
        s.clone()
    }
    pub fn close_for_restart(&self) {
        #[cfg(target_os = "macos")]
        if let Some(transport) = &self.transport {
            transport.stop();
        }
        let mut s = self.inner.lock();
        s.operation_active = false;
        s.ptt_pressed = false;
        s.restart_required = true;
    }
    pub fn ptt(&self, pressed: bool) -> Result<ClientSnapshot, DesktopCommandError> {
        let mut s = self.inner.lock();
        if s.restart_required
            || !s.operation_active
            || !s.service_ready
            || !s.authorized
            || !mode_is_bound(&s)
            || !s.provider_ready
            || !s.input_ready
            || !s.output_ready
        {
            return Err(denied(
                "cannot use PTT without an active operation with Rio, provider and devices ready",
            ));
        }
        s.ptt_pressed = pressed;
        Ok(s.clone())
    }
    pub fn select_device(
        &self,
        kind: &str,
        name: &str,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        if name.len() > 256 {
            return Err(denied("cannot select device: name is too long"));
        }
        let mut s = self.inner.lock();
        if s.restart_required || s.operation_active {
            return Err(denied("end the operation and restart if a mode change is pending before selecting devices"));
        }
        match kind {
            "input" if s.available_inputs.iter().any(|v| v == name) => {
                s.selected_input = Some(name.into())
            }
            "output" if s.available_outputs.iter().any(|v| v == name) => {
                s.selected_output = Some(name.into())
            }
            _ => return Err(denied("cannot select device: device is unavailable")),
        }
        Ok(s.clone())
    }
    #[cfg(target_os = "macos")]
    async fn dispatch(
        &self,
        command: impl FnOnce(
            tokio::sync::oneshot::Sender<Result<ClientSnapshot, DesktopCommandError>>,
        ) -> Command,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        let transport = self
            .transport
            .as_ref()
            .ok_or_else(|| denied("client transport unavailable"))?;
        let (send, receive) = tokio::sync::oneshot::channel();
        transport.send(command(send))?;
        receive.await.map_err(|_| denied("client worker stopped"))?
    }
    #[cfg(target_os = "macos")]
    pub async fn start_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        if self.transport.is_none() {
            return self.start();
        }
        if self.snapshot().restart_required {
            return Err(denied("restart Kiki before starting a new operation"));
        }
        self.dispatch(Command::Start).await
    }
    #[cfg(target_os = "macos")]
    pub async fn end_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        if self.transport.is_none() {
            return Ok(self.end());
        }
        self.transport.as_ref().unwrap().mark_end();
        self.dispatch(|reply| Command::End(Some(reply))).await
    }
    #[cfg(target_os = "macos")]
    pub async fn ptt_attached(&self, pressed: bool) -> Result<ClientSnapshot, DesktopCommandError> {
        if self.transport.is_none() {
            return self.ptt(pressed);
        }
        if self.snapshot().restart_required {
            return Err(denied("restart Kiki before using PTT"));
        }
        self.dispatch(|reply| Command::Ptt(pressed, reply)).await
    }
    #[cfg(target_os = "macos")]
    pub async fn select_attached(
        &self,
        kind: String,
        name: String,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        if self.transport.is_none() {
            return self.select_device(&kind, &name);
        }
        if name.len() > 256 || self.snapshot().restart_required {
            return Err(denied(
                "cannot select device until restart or with a long name",
            ));
        }
        self.dispatch(|reply| Command::Select(kind, name, reply))
            .await
    }
    #[cfg(not(target_os = "macos"))]
    pub async fn start_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        self.start()
    }
    #[cfg(not(target_os = "macos"))]
    pub async fn end_attached(&self) -> Result<ClientSnapshot, DesktopCommandError> {
        Ok(self.end())
    }
    #[cfg(not(target_os = "macos"))]
    pub async fn ptt_attached(&self, pressed: bool) -> Result<ClientSnapshot, DesktopCommandError> {
        self.ptt(pressed)
    }
    #[cfg(not(target_os = "macos"))]
    pub async fn select_attached(
        &self,
        kind: String,
        name: String,
    ) -> Result<ClientSnapshot, DesktopCommandError> {
        self.select_device(&kind, &name)
    }
    #[cfg(test)]
    pub(crate) fn ready_fixture(endpoint: String, core_ready: bool) -> Self {
        let state = Self::unavailable(endpoint);
        {
            let mut s = state.inner.lock();
            s.service_ready = true;
            s.authorized = true;
            s.provider_ready = true;
            s.input_ready = true;
            s.output_ready = true;
            s.core_ready = core_ready;
            s.conversation_mode = Some(ConversationMode::Dcs);
            s.core_applicable = Some(true);
            s.available_inputs = vec!["fixture mic".into()];
            s.available_outputs = vec!["fixture speaker".into()];
            s.selected_input = Some("fixture mic".into());
            s.selected_output = Some("fixture speaker".into());
            s.transcript = vec![TranscriptEntry {
                id: "1".into(),
                role: TranscriptRole::Rio,
                text: "fixture transcript".into(),
            }];
            s.observed_actions = vec!["fixture observation".into()];
            s.recovery = "In-process test fixture; no live service or media".into();
        }
        state
    }
}

fn mode_is_bound(snapshot: &ClientSnapshot) -> bool {
    matches!(
        (snapshot.conversation_mode, snapshot.core_applicable),
        (Some(ConversationMode::Dcs), Some(true))
            | (
                Some(ConversationMode::General | ConversationMode::Training),
                Some(false)
            )
    )
}

fn denied(message: &str) -> DesktopCommandError {
    DesktopCommandError::state(DesktopErrorCode::ClientUnavailable, message)
}

pub fn endpoint(root: &std::path::Path) -> String {
    root.join("runtime/rio-client/control.sock")
        .display()
        .to_string()
}

#[tauri::command]
pub fn get_client_snapshot(state: State<'_, ClientState>) -> ClientSnapshot {
    state.snapshot()
}
#[tauri::command]
pub async fn client_start(
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    state.start_attached().await
}
#[tauri::command]
pub async fn client_end(
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    state.end_attached().await
}
#[tauri::command]
pub async fn client_ptt(
    pressed: bool,
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    state.ptt_attached(pressed).await
}
#[tauri::command]
pub async fn client_select_device(
    kind: String,
    name: String,
    state: State<'_, ClientState>,
) -> Result<ClientSnapshot, DesktopCommandError> {
    state.select_attached(kind, name).await
}

pub fn command_allowed(command: &str, has_client: bool) -> bool {
    match command {
        "get_bootstrap"
        | "save_deployment_mode"
        | "show_window"
        | "hide_window"
        | "log_frontend_error" => true,
        "get_client_snapshot"
        | "client_start"
        | "client_end"
        | "client_ptt"
        | "client_select_device" => has_client,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "macos")]
    #[test]
    fn malformed_endpoint_has_no_worker_device_inventory_or_socket_traffic() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let invalid = format!("tcp://{}/", listener.local_addr().unwrap());
        let state = ClientState::attached_configured(
            "/unused/private.sock".into(),
            Some(std::ffi::OsStr::new(&invalid)),
        );
        assert!(state.transport.is_none());
        let snapshot = state.snapshot();
        assert!(snapshot.available_inputs.is_empty());
        assert!(snapshot.available_outputs.is_empty());
        assert!(snapshot.recovery.contains("KIKI_RIO_CLIENT_ENDPOINT"));
        assert!(state.start().is_err());
        assert_eq!(snapshot.endpoint, "Invalid KIKI_RIO_CLIENT_ENDPOINT");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn general_uses_bound_mode_without_core_and_unknown_mode_denies_controls() {
        let state = ClientState::ready_fixture("remote".into(), false);
        {
            let mut s = state.inner.lock();
            s.conversation_mode = Some(ConversationMode::General);
            s.core_applicable = Some(false);
        }
        let first = state.start().unwrap();
        assert_eq!(first.conversation_mode, Some(ConversationMode::General));
        assert_eq!(first.core_applicable, Some(false));
        assert!(!first.core_ready);
        assert!(!first.ptt_pressed);
        assert!(state.ptt(true).unwrap().ptt_pressed);
        state.end();
        assert!(state.start().unwrap().operation_generation > first.operation_generation);
        state.end();
        for (mode, applicable) in [
            (None, None),
            (Some(ConversationMode::General), Some(true)),
            (Some(ConversationMode::Training), Some(true)),
            (Some(ConversationMode::Dcs), Some(false)),
        ] {
            let mut s = state.inner.lock();
            s.conversation_mode = mode;
            s.core_applicable = applicable;
            drop(s);
            assert!(state.start().is_err());
            assert!(state.ptt(true).is_err());
        }
    }

    #[test]
    fn training_uses_bound_mode_without_core() {
        let state = ClientState::ready_fixture("remote".into(), false);
        {
            let mut snapshot = state.inner.lock();
            snapshot.conversation_mode = Some(ConversationMode::Training);
            snapshot.core_applicable = Some(false);
        }
        let started = state.start().unwrap();
        assert_eq!(started.conversation_mode, Some(ConversationMode::Training));
        assert!(!started.core_ready);
        assert!(state.ptt(true).unwrap().ptt_pressed);
        state.end();
    }

    #[test]
    fn fixture_operation_is_idempotent_and_ptt_is_explicit() {
        let state = ClientState::ready_fixture("remote".into(), false);
        assert!(state.ptt(true).is_err());
        let first = state.start().unwrap();
        assert!(!first.core_ready);
        assert_eq!(first.transcript[0].text, "fixture transcript");
        assert!(!first.ptt_pressed);
        assert_eq!(
            state.start().unwrap().operation_generation,
            first.operation_generation
        );
        assert!(state.ptt(true).unwrap().ptt_pressed);
        state.end();
        state.end();
        assert!(!state.snapshot().operation_active);
        assert!(state.start().unwrap().operation_generation > first.operation_generation);
        state.close_for_restart();
        assert!(state.start().is_err());
        assert!(state.ptt(true).is_err());
    }
    #[test]
    fn each_readiness_requirement_independently_denies_start_and_ptt() {
        for missing in ["service", "authorization", "provider", "input", "output"] {
            let state = ClientState::ready_fixture("remote".into(), false);
            let clear_readiness = |s: &mut ClientSnapshot| match missing {
                "service" => s.service_ready = false,
                "authorization" => s.authorized = false,
                "provider" => s.provider_ready = false,
                "input" => s.input_ready = false,
                "output" => s.output_ready = false,
                _ => unreachable!(),
            };
            clear_readiness(&mut state.inner.lock());
            assert!(state.start().is_err(), "Start admitted missing {missing}");
            let denied = state.snapshot();
            assert!(!denied.operation_active);
            assert_eq!(denied.operation_generation, 0);

            let state = ClientState::ready_fixture("remote".into(), false);
            let started = state.start().unwrap();
            clear_readiness(&mut state.inner.lock());
            assert!(state.ptt(true).is_err(), "PTT admitted missing {missing}");
            let denied = state.snapshot();
            assert!(!denied.ptt_pressed);
            assert!(denied.operation_active);
            assert_eq!(denied.operation_generation, started.operation_generation);
        }
    }
    #[test]
    fn production_is_unavailable_and_runtime_commands_are_denied() {
        let state = ClientState::unavailable("local".into());
        assert!(state.start().is_err());
        for command in [
            "start_core",
            "restart_rio",
            "get_settings",
            "get_core_state",
            "start_audio_capture",
            "simulate_ptt",
            "launch_preview",
            "unknown_command",
        ] {
            assert!(!command_allowed(command, true));
        }
        assert!(!command_allowed("client_start", false));
    }
    #[test]
    fn production_device_inventory_does_not_authorize_service_or_start() {
        let state = ClientState::with_inventory(
            "local".into(),
            vec!["mic-id".into()],
            vec!["speaker-id".into()],
        );
        let snapshot = state.snapshot();
        assert_eq!(snapshot.input_ready, !snapshot.available_inputs.is_empty());
        assert_eq!(
            snapshot.output_ready,
            !snapshot.available_outputs.is_empty()
        );
        assert_eq!(
            snapshot.selected_input.as_ref(),
            snapshot.available_inputs.first()
        );
        assert_eq!(
            snapshot.selected_output.as_ref(),
            snapshot.available_outputs.first()
        );
        assert!(!snapshot.service_ready);
        assert!(snapshot.input_ready);
        assert!(snapshot.output_ready);
        assert!(!snapshot.operation_active);
        assert!(state.start().is_err());
    }
}
