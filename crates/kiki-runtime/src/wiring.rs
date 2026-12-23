//! RuntimeWiring — subsystem construction and lifecycle management for kiki-runtime callers.
//!
//! This module owns the multi-stage initialization sequence that builds every
//! runtime subsystem that does not require a Tauri `AppHandle`. The desktop
//! and headless application owners call the shared wiring stages on a blocking
//! startup worker and retain the resources through retirement.
//!

#[cfg(feature = "audio-hardware")]
use crate::audio::{
    resolve_sfx_dir, AudioAdmission, DesktopAdmission, DesktopAudioLifecycle, MixerHandle,
    RioWriteState,
};
use crate::audio::{AudioCapture, AudioLane, AudioMixer, AudioSource, SfxBank};
use crate::bridge::stream::BridgeClient;
use crate::configuration::{
    ConfigurationApplication, ConfigurationDocument, ConfigurationResource, FieldApplication,
};
use crate::error::ProcessError;
use crate::event_bus::{RuntimeEvent, RuntimeEventBus};
use crate::ptt::{ptt_bindings_to_config, ptt_config_to_bindings, AircraftPttStore, PttHandler};
use crate::rio_audio_sender::{RioAudioSender, DEFAULT_RIO_URL, TRACKED_SEND_TIMEOUT};
use crate::runtime::{CoreRuntime, CoreRuntimeConfig, CriticalListeners};
use crate::session_events::SessionEventCoordinator;
use crate::supervisor::ProcessManager;
use crate::ux_events::UxEventSink;
use crate::SessionOwner;
use crate::WiringError;
use kiki_api::world_model::{ActiveTx, WorldModel};
use kiki_core::config_registry::NetworkConfig;
#[cfg(windows)]
use kiki_core::context::FlightPhase;
use kiki_core::intents::catalog::IntentCatalog;
use kiki_speech::actor::SpeechHandle;
use kiki_speech::grammar::{GrammarManager, GrammarTokens};
use kiki_speech::orchestrator::{FallbackRequest, RecognitionOrchestrator};
use kiki_speech::recipient_resolver::RecipientResolver;
use kiki_speech::BackendHealthStatus;
use parking_lot::Mutex;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, watch, Mutex as TokioMutex, RwLock};
use tokio::task::{AbortHandle, JoinHandle};

#[cfg(test)]
const TEST_BOOTSTRAP_NETWORK_CHILD: &str = "KIKI_TEST_BOOTSTRAP_NETWORK_CHILD";

/// Apply configuration through the owned runtime consumers.
fn apply_configuration(
    ptt: &PttHandler,
    mixer: &Mutex<AudioMixer>,
    world: &RwLock<WorldModel>,
    resource: &crate::configuration::ConfigurationResource,
    document: &crate::configuration::ConfigurationDocument,
    keys: &[String],
) -> Vec<crate::configuration::FieldApplication> {
    use crate::configuration::{
        ConfigurationApplication as A, ConfigurationDocument as D, ConfigurationResource as R,
        FieldApplication,
    };
    let binding_source = match (resource, document) {
        (R::RuntimeSettings, D::RuntimeSettings(settings)) => {
            Some(("ptt.bindings", &settings.ptt.bindings))
        }
        (R::AircraftBindings { .. }, D::AircraftBindings(bindings)) => Some(("bindings", bindings)),
        _ => None,
    };
    let binding_application = binding_source.and_then(|(prefix, bindings)| {
        if !keys
            .iter()
            .any(|key| key == prefix || key.starts_with(&format!("{prefix}.")))
        {
            return None;
        }
        Some(match world.try_read() {
            Ok(wm) => {
                let applicable = match resource {
                    R::RuntimeSettings => wm.aircraft_definition.is_none(),
                    R::AircraftBindings { resource_key } => wm
                        .aircraft_definition
                        .as_ref()
                        .is_some_and(|d| d.id == *resource_key),
                    _ => false,
                };
                if !applicable {
                    A::NotApplicable
                } else if apply_admitted_bindings(ptt, bindings, keys, prefix) {
                    A::Applied
                } else {
                    A::ApplyFailed
                }
            }
            Err(_) => A::ApplyFailed,
        })
    });
    keys.iter()
        .map(|key| {
            let mut application = A::RestartRequired;
            match (resource, document) {
                (R::RuntimeSettings, D::RuntimeSettings(s)) => match key.as_str() {
                    "audio.rio_volume" => {
                        mixer.lock().set_volume(AudioLane::Rio, s.audio.rio_volume);
                        application = A::Applied;
                    }
                    "audio.sfx_volume" => {
                        mixer.lock().set_volume(AudioLane::Sfx, s.audio.sfx_volume);
                        application = A::Applied;
                    }
                    "audio.system_volume" => {
                        mixer
                            .lock()
                            .set_volume(AudioLane::System, s.audio.system_volume);
                        application = A::Applied;
                    }
                    k if k == "ptt.bindings" || k.starts_with("ptt.bindings.") => {
                        application = binding_application.unwrap_or(A::ApplyFailed);
                    }
                    "services.auto_start" | "services.start_on_boot" | "ptt.enabled" => {
                        application = A::NotApplicable
                    }
                    _ => (),
                },
                (R::AircraftBindings { .. }, D::AircraftBindings(_)) => {
                    application = binding_application.unwrap_or(A::ApplyFailed);
                }
                _ => (),
            }
            FieldApplication {
                applied_revision: None,
                key: key.clone(),
                application,
            }
        })
        .collect()
}

/// Preserve unadmitted runtime fields, including earlier failed persisted edits.
/// Owner admission/application ordering serializes every configuration caller.
fn apply_admitted_bindings(
    ptt: &PttHandler,
    desired: &std::collections::HashMap<crate::ptt::PttTxSlot, crate::settings::PttBindingConfig>,
    keys: &[String],
    prefix: &str,
) -> bool {
    if keys.iter().any(|key| key == prefix) {
        return ptt.try_apply_bindings(ptt_config_to_bindings(desired));
    }
    let mut current = ptt_bindings_to_config(&ptt.get_bindings());
    for slot in [
        crate::ptt::PttTxSlot::TX1,
        crate::ptt::PttTxSlot::TX2,
        crate::ptt::PttTxSlot::TX3,
        crate::ptt::PttTxSlot::TX4,
    ] {
        let slot_key = format!("{prefix}.{slot:?}");
        if keys.iter().any(|key| key == &slot_key) {
            match desired.get(&slot) {
                Some(binding) => {
                    current.insert(slot, binding.clone());
                }
                None => {
                    current.remove(&slot);
                }
            }
            continue;
        }
        for field in keys
            .iter()
            .filter_map(|key| key.strip_prefix(&format!("{slot_key}.")))
        {
            let (Some(target), Some(source)) = (current.get_mut(&slot), desired.get(&slot)) else {
                // A failed slot addition cannot be replayed by one leaf edit.
                return false;
            };
            match field {
                "device_uuid" => target.device_uuid = source.device_uuid.clone(),
                "device_name" => target.device_name = source.device_name.clone(),
                "button_code" => target.button_code = source.button_code,
                "display_name" => target.display_name = source.display_name.clone(),
                _ => return false,
            }
        }
    }
    ptt.try_apply_bindings(ptt_config_to_bindings(&current))
}

fn startup_ptt_application(
    ptt: Arc<PttHandler>,
) -> impl Fn(&ConfigurationResource, &ConfigurationDocument, &[String]) -> Vec<FieldApplication> {
    move |_, document, keys| {
        let bindings = match document {
            ConfigurationDocument::RuntimeSettings(settings) => &settings.ptt.bindings,
            ConfigurationDocument::AircraftBindings(bindings) => bindings,
            _ => unreachable!("startup PTT application requires a bindings document"),
        };
        let application = if ptt.try_apply_bindings(ptt_config_to_bindings(bindings)) {
            ConfigurationApplication::Applied
        } else {
            log::warn!("[PTT] Startup binding application remains blocked");
            ConfigurationApplication::ApplyFailed
        };
        keys.iter()
            .map(|key| FieldApplication {
                applied_revision: None,
                key: key.clone(),
                application,
            })
            .collect()
    }
}

async fn watch_aircraft_ptt(
    mut world_rx: broadcast::Receiver<kiki_api::UnifiedStateResponse>,
    world_model: Arc<RwLock<WorldModel>>,
    ptt_handler: Arc<PttHandler>,
    store: Arc<AircraftPttStore>,
    owner: Arc<crate::configuration::ConfigurationOwner>,
    mut startup_ptt_revision: Option<String>,
) {
    use ConfigurationResource as R;

    let mut last_aircraft_id: Option<String> = None;
    let mut first_aircraft = true;
    loop {
        if startup_ptt_revision.is_none() {
            match world_rx.recv().await {
                Ok(_) => {}
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    log::warn!("[PTT] Aircraft watcher lagged {n} messages, re-checking state");
                }
                Err(_) => break,
            }
        }
        let aircraft_id = {
            let wm = world_model.read().await;
            let id = wm.aircraft_definition.as_ref().map(|d| d.id.clone());
            let startup_revision = startup_ptt_revision.take();
            if first_aircraft {
                if let Some(id) = id {
                    first_aircraft = false;
                    let apply = startup_ptt_application(ptt_handler.clone());
                    if let Err(error) = owner.activate_startup_aircraft_ptt(&id, &apply) {
                        log::warn!("[PTT] Aircraft configuration unavailable: {error}");
                    }
                    last_aircraft_id = Some(id);
                    continue;
                }
            }
            if let Some(revision) = startup_revision.filter(|_| id.is_none()) {
                let apply = startup_ptt_application(ptt_handler.clone());
                if let Err(error) = owner.retry_startup_ptt(&revision, &apply) {
                    log::warn!("[PTT] Startup global configuration unavailable: {error}");
                }
            }
            id
        };
        if aircraft_id == last_aircraft_id {
            continue;
        }
        match &aircraft_id {
            Some(id) => {
                let current = ptt_bindings_to_config(&ptt_handler.get_bindings());
                store.load_or_seed(id, &current).await;
                if let Err(error) = owner.activate_ptt(R::AircraftBindings {
                    resource_key: id.clone(),
                }) {
                    log::warn!("[PTT] Aircraft configuration unavailable: {error}");
                }
            }
            None => {
                if let Err(error) = owner.activate_ptt(R::RuntimeSettings) {
                    log::warn!("[PTT] Global configuration unavailable: {error}");
                }
            }
        }
        last_aircraft_id = aircraft_id;
    }
}

/// Watches process status for changes and emits snapshots.
/// Polls at 2Hz (500ms) and only emits when state actually changes.
/// Extracted for testability — writes to broadcast::Sender instead of app.emit().
async fn watch_process_status(
    process_manager: Arc<ProcessManager>,
    tx: broadcast::Sender<Vec<crate::supervisor::process::ProcessStatus>>,
) {
    let mut last_status: Vec<crate::supervisor::process::ProcessStatus> = Vec::new();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let status = process_manager.get_status();
        if let Some(rio) = status.first() {
            process_manager.warm_managed_capture(rio).await;
        }
        if status != last_status {
            let _ = tx.send(status.clone());
            last_status = status;
        }
    }
}

/// Watches WorldModel.revision for changes and emits state snapshots.
/// Extracted for testability — writes to a broadcast::Sender instead of app.emit().
async fn watch_world_model(
    world_model: Arc<RwLock<WorldModel>>,
    rio_connected: Arc<AtomicBool>,
    audio_capture: Arc<AudioCapture>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    tx: broadcast::Sender<kiki_api::UnifiedStateResponse>,
) {
    let mut last_revision: u64 = 0;
    let mut last_reconciliation = tokio::time::Instant::now();
    let reconciliation_interval = Duration::from_secs(30);
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let wm = world_model.read().await;
        let current_revision = wm.revision;
        let should_reconcile = last_reconciliation.elapsed() >= reconciliation_interval;
        if current_revision == last_revision && !should_reconcile {
            drop(wm);
            continue;
        }
        last_revision = current_revision;
        let connected = rio_connected.load(std::sync::atomic::Ordering::SeqCst);
        let audio = Some(crate::audio::health_snapshot(&audio_capture, &audio_mixer));
        let state = kiki_api::build_unified_state_typed(&wm, connected, audio);
        drop(wm);
        let _ = tx.send(state);
        if should_reconcile {
            last_reconciliation = tokio::time::Instant::now();
        }
    }
}

/// Watches audio health at adaptive rate: 10Hz when capture active, 1Hz when idle.
/// Extracted for testability — writes to broadcast::Sender instead of app.emit().
async fn watch_audio_health(
    audio_capture: Arc<AudioCapture>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    ptt_handler: Arc<PttHandler>,
    tx: broadcast::Sender<crate::audio::AudioHealthPayload>,
) {
    let mut last_payload: Option<crate::audio::AudioHealthPayload> = None;
    loop {
        let health = crate::audio::health_snapshot(&audio_capture, &audio_mixer);
        let is_running = health.capture_active;
        let sleep_duration = if is_running {
            Duration::from_millis(100) // 10Hz when active
        } else {
            Duration::from_secs(1) // 1Hz when idle
        };

        let ptt_state = ptt_handler.get_state();

        let payload = crate::audio::AudioHealthPayload {
            is_running,
            is_ptt_active: ptt_state.active_channel.is_some(),
            device_name: health.device_name,
            rms_level: health.rms_level,
            capture_active: health.capture_active,
            dropped_drain_chunks: health.dropped_drain_chunks,
            dropped_drain_chunks_16k: health.dropped_drain_chunks_16k,
            error_flag: health.error_flag,
            last_error: health.last_error,
            mixer_error_flag: health.mixer_error_flag,
            mixer_last_error: health.mixer_last_error,
        };

        if last_payload.as_ref() != Some(&payload) {
            let _ = tx.send(payload.clone());
            last_payload = Some(payload);
        }
        tokio::time::sleep(sleep_duration).await;
    }
}

/// Watches connectivity at 2Hz; emits when any `connected` or `stale`
/// flips across the 5 sources. Ignores `epoch` (data-flow heartbeat).
async fn watch_connectivity(
    world_model: Arc<RwLock<WorldModel>>,
    rio_connected: Arc<AtomicBool>,
    tx: broadcast::Sender<crate::events::ConnectivitySnapshot>,
) {
    let mut last: Option<crate::events::ConnectivitySnapshot> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let current = {
            let wm = world_model.read().await;
            let rio = rio_connected.load(std::sync::atomic::Ordering::SeqCst);
            crate::events::build_connectivity_snapshot(&wm, rio)
        };
        if crate::events::connectivity_trigger_fires(last.as_ref(), &current) {
            let _ = tx.send(current.clone());
            last = Some(current);
        }
    }
}

/// Watches comms at 2Hz; emits on any change in CommsResponseData
/// (uses the derived PartialEq via `!=`).
///
/// Subscribers may observe the same snapshot twice in succession across
/// an `Option::None` gap (e.g. mission cleared then re-loaded with the
/// same comms): the baseline reset on `None` causes the next `Some(X)`
/// to re-fire even when `X` matches the value that was last emitted
/// before the gap. Consumers must be idempotent.
async fn watch_comms(
    world_model: Arc<RwLock<WorldModel>>,
    tx: broadcast::Sender<kiki_api::CommsResponseData>,
) {
    let mut last: Option<kiki_api::CommsResponseData> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let current = {
            let wm = world_model.read().await;
            crate::events::build_comms_snapshot(&wm)
        };
        let Some(current) = current else {
            // Reset baseline so a Some -> None -> Some(same) transition
            // re-emits instead of silently matching the stale Some.
            last = None;
            continue;
        };
        if last.as_ref() != Some(&current) {
            let _ = tx.send(current.clone());
            last = Some(current);
        }
    }
}

/// Watches flight context at 2Hz; emits when the NaN-safe equivalent()
/// returns false.
async fn watch_flight_context(
    world_model: Arc<RwLock<WorldModel>>,
    tx: broadcast::Sender<crate::events::FlightContextSnapshot>,
) {
    let mut last: Option<crate::events::FlightContextSnapshot> = None;
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let current = {
            let wm = world_model.read().await;
            crate::events::build_flight_context_snapshot(&wm)
        };
        let changed = match &last {
            None => true,
            Some(prev) => !prev.equivalent(&current),
        };
        if changed {
            let _ = tx.send(current.clone());
            last = Some(current);
        }
    }
}

// ── Internal stage output structs ───────────────────────────────────────────

struct BootstrapStageOutputs {
    runtime_instance_id: String,
    shutdown_tx: broadcast::Sender<()>,
    core_runtime: Arc<RwLock<CoreRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    rio_connected: Arc<AtomicBool>,
    overlay_tx: broadcast::Sender<kiki_core::contracts::OverlayPayload>,
    transcript_tx: broadcast::Sender<crate::runtime::TranscriptEvent>,
    rio_status_tx: broadcast::Sender<String>,
    ipc_token_dir: Option<PathBuf>,
    ipc_token: Option<Arc<str>>,
    network: NetworkConfig,
}

struct ContextStageOutputs {
    workspace_path: PathBuf,
    intent_dir: PathBuf,
    active_tx_tx: watch::Sender<ActiveTx>,
}

struct ServicesStageOutputs {
    #[cfg(feature = "audio-hardware")]
    desktop_audio_lifecycle: Option<DesktopAudioLifecycle>,
    process_manager: Arc<ProcessManager>,
    audio_capture: Arc<AudioCapture>,
    audio_mixer: Arc<Mutex<AudioMixer>>,
    sfx_bank: Arc<Mutex<SfxBank>>,
    ptt_handler: Arc<PttHandler>,
    #[cfg(feature = "audio-hardware")]
    mixer_handle: Arc<MixerHandle>,
}

struct SpeechPipelineStageOutputs {
    speech_handle: Arc<SpeechHandle>,
    intent_catalog: Arc<IntentCatalog>,
    grammar_manager: Arc<GrammarManager>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    local_start: Option<crate::ptt::event_loop::LocalStartRecognizer>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    direct_fallback: Option<mpsc::Receiver<FallbackRequest>>,
}

#[derive(Default)]
pub(crate) struct HeadlessResources {
    isolated_desktop: bool,
    integration: bool,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    direct_inputs: Option<crate::application::DirectInputs>,
    pub(crate) admitted_model: Option<String>,
    #[cfg(all(windows, feature = "audio-hardware"))]
    audio: Option<Arc<crate::audio::IntegrationAudio>>,
    core: Option<CoreResources>,
    services: Vec<JoinHandle<()>>,
    headless: bool,
    desktop: bool,
    admission: Option<crate::application::HeadlessAdmission>,
    acquired_speech: Option<Arc<SpeechHandle>>,
    #[cfg(feature = "audio-hardware")]
    audio_cleanup_failed: bool,
    #[cfg(feature = "audio-hardware")]
    mixer_stop: Option<JoinHandle<bool>>,
    ptt: Option<JoinHandle<bool>>,
    joystick: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>,
    wiring: Option<Arc<RuntimeWiring>>,
    #[cfg(feature = "audio-hardware")]
    desktop_mixer: Option<Arc<Mutex<AudioMixer>>>,
    #[cfg(windows)]
    vr: Option<VrRuntimeResources>,
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum VrForwarding {
    Pending,
    Active,
    Retiring,
}

/// Applied VR worker and its Runtime forwarding tasks.
#[cfg(windows)]
pub struct VrRuntimeResources {
    forwarding: watch::Sender<VrForwarding>,
    handle: Arc<kiki_vr::VrOverlayHandle>,
    tasks: Vec<JoinHandle<()>>,
}

#[cfg(windows)]
impl VrRuntimeResources {
    /// Borrow the overlay command and health interface.
    pub fn overlay(&self) -> &kiki_vr::VrOverlayHandle {
        &self.handle
    }

    /// Open forwarding after application registration. Retirement is permanent.
    pub fn activate(&self) {
        self.forwarding.send_if_modified(|state| {
            if *state != VrForwarding::Pending {
                return false;
            }
            *state = VrForwarding::Active;
            true
        });
    }

    /// Fence commands and request all VR service tasks to stop.
    pub fn request_stop(&self) {
        self.forwarding.send_replace(VrForwarding::Retiring);
        self.handle.request_stop();
        for task in &self.tasks {
            task.abort();
        }
    }

    /// Wait for the service tasks and the native worker to finish.
    /// The application owner runs this independently of its Quit observers.
    pub async fn retire(self) -> bool {
        self.request_stop();
        let Self { handle, tasks, .. } = self;
        let mut complete = true;
        for task in tasks {
            if let Err(error) = task.await {
                complete &= error.is_cancelled();
            }
        }

        let handle = Arc::into_inner(handle).expect("all VR forwarding tasks have exited");
        let joined = tokio::task::spawn_blocking(move || handle.join()).await;
        complete && matches!(joined, Ok(Ok(())))
    }
}

#[cfg(windows)]
async fn forward_overlays(
    mut overlay_rx: broadcast::Receiver<kiki_core::contracts::OverlayPayload>,
    mut overlay_forwarding: watch::Receiver<VrForwarding>,
    mut overlay_admission: Option<crate::application::HeadlessAdmission>,
    mut display: impl FnMut(kiki_core::contracts::OverlayPayload),
) {
    if let Some(admission) = &mut overlay_admission {
        if !admission.wait_until_ready().await {
            return;
        }
    }
    loop {
        let event = tokio::select! {
            result = overlay_forwarding.changed() => {
                if result.is_err() { break; }
                continue;
            }
            event = overlay_rx.recv() => event,
        };
        match event {
            Ok(payload) => {
                // Intentional: send() logs internally on Full/Disconnected.
                forward_vr_work(&overlay_forwarding, overlay_admission.as_ref(), || {
                    display(payload);
                });
            }
            Err(broadcast::error::RecvError::Lagged(n)) => {
                log::warn!("[VrOverlay] Lagged by {n} messages");
            }
            Err(broadcast::error::RecvError::Closed) => break,
        }
    }
}

#[cfg(windows)]
fn forward_vr_work(
    forwarding: &watch::Receiver<VrForwarding>,
    admission: Option<&crate::application::HeadlessAdmission>,
    work: impl FnOnce(),
) {
    let state = forwarding.borrow();
    if *state != VrForwarding::Active {
        return;
    }
    if let Some(admission) = admission {
        admission.forward_vr_work(work);
    } else {
        work();
    }
}

#[cfg(windows)]
fn admits_native_vr_work(
    registration: &watch::Receiver<VrForwarding>,
    admission: Option<&crate::application::HeadlessAdmission>,
) -> bool {
    let registration = registration.borrow();
    *registration == VrForwarding::Active && admission.is_none_or(|owner| owner.allows_work())
}

#[cfg(windows)]
fn forward_vr_phase(
    forwarding: &watch::Receiver<VrForwarding>,
    admission: Option<&crate::application::HeadlessAdmission>,
    phases: &watch::Sender<FlightPhase>,
    last_phase: &mut FlightPhase,
    phase: FlightPhase,
) {
    if phase != *last_phase {
        forward_vr_work(forwarding, admission, || {
            if phases.send(phase).is_ok() {
                *last_phase = phase;
            }
        });
    }
}

struct CoreResources {
    stop: broadcast::Sender<()>,
    tasks: Vec<JoinHandle<()>>,
    critical: [AbortHandle; 2],
    token_dir: Option<PathBuf>,
}

fn read_startup_settings(
    owner: &crate::configuration::ConfigurationOwner,
) -> Result<crate::settings::Settings, WiringError> {
    use crate::configuration::{ConfigurationDocument, ConfigurationResource};
    let snapshot = owner
        .read(ConfigurationResource::RuntimeSettings)
        .map_err(|error| crate::RuntimeError::Settings(crate::SettingsError::from(error)))?;
    match snapshot.document {
        ConfigurationDocument::RuntimeSettings(settings) => Ok(*settings),
        _ => unreachable!("runtime settings resource"),
    }
}

impl HeadlessResources {
    fn uses_legacy_rio_audio(&self) -> bool {
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        {
            !self
                .direct_inputs
                .as_ref()
                .is_some_and(|inputs| inputs.selected())
        }
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        {
            true
        }
    }

    #[cfg(feature = "audio-hardware")]
    async fn attach_legacy_rio_playback(
        &self,
        core: &RwLock<CoreRuntime>,
        mixer: &Arc<MixerHandle>,
    ) {
        if self.uses_legacy_rio_audio() {
            core.write().await.set_audio_playback(Some(mixer.clone()));
        }
    }

    pub(crate) fn start(
        &mut self,
        rt: tokio::runtime::Handle,
        network: NetworkConfig,
        configuration: Arc<crate::configuration::ConfigurationOwner>,
        listeners: CriticalListeners,
        desktop: Option<crate::application::DesktopAdapters>,
        integration: bool,
    ) -> Result<(), WiringError> {
        self.headless = desktop.is_none();
        self.desktop = desktop.is_some();
        #[cfg(all(windows, feature = "audio-hardware"))]
        {
            self.audio = desktop.as_ref().and_then(|desktop| desktop.audio.clone());
        }
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        {
            self.direct_inputs = desktop
                .as_ref()
                .and_then(|desktop| desktop.direct_inputs.clone());
        }
        let admission = listeners.admission.clone();
        self.isolated_desktop = listeners.isolated_desktop;
        self.admission = Some(admission.clone());
        self.integration = integration;
        let wiring = RuntimeWiring::build(rt, network, configuration, Some(listeners), self)?;
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        admission.record_fixture_startup_stage("runtime wiring built");
        self.wiring = Some(Arc::new(wiring));
        let wiring = self.wiring.as_ref().expect("wiring just acquired");
        wiring.rt.block_on(async {
            wiring
                .bridge_client
                .lock()
                .await
                .set_headless_admission(admission.clone());
        });
        if integration {
            wiring.restore_settings_result().map_err(|error| {
                crate::RuntimeError::Settings(crate::SettingsError::from(error))
            })?;
        } else {
            wiring.restore_settings();
        }
        #[cfg(windows)]
        if !self.isolated_desktop && admission.allows_startup_acquisition() {
            let vr = if integration {
                let settings = read_startup_settings(&wiring.configuration_owner)?;
                wiring.wire_vr_with_settings(
                    &settings.vr.into(),
                    Some(admission.clone()),
                    VrForwarding::Pending,
                )
            } else {
                wiring.wire_vr_with_admission(Some(admission.clone()), VrForwarding::Pending)
            };
            vr.activate();
            if self.desktop {
                *wiring.application_vr.lock() = Some(vr);
            } else {
                self.vr = Some(vr);
            }
        }
        let (sink, bus): (Arc<dyn UxEventSink>, Arc<dyn RuntimeEventBus>) = match desktop {
            Some(desktop) => (desktop.sink, desktop.bus),
            None => (
                Arc::new(crate::headless::NullUxEventSink),
                Arc::new(crate::event_bus::LoggingEventBus),
            ),
        };
        #[cfg(any(target_os = "macos", windows))]
        let (sink, bus) = if integration {
            wiring.observation.adapters(sink, bus)
        } else {
            (sink, bus)
        };
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        admission.record_fixture_startup_stage("settings and VR initialized");
        wiring.start_services_tracked(
            sink,
            bus,
            &mut self.services,
            &mut self.joystick,
            self.headless.then_some((admission, &mut self.ptt)),
            !self.isolated_desktop,
        );
        if let Some(message) = wiring.startup_speech_error_for_ui() {
            log::warn!("Speech pipeline warning: {message}");
        }
        Ok(())
    }

    pub(crate) fn desktop_wiring(&self) -> Option<Arc<RuntimeWiring>> {
        self.wiring.as_ref().filter(|_| self.desktop).cloned()
    }

    pub(crate) fn critical_tasks(&self) -> Option<[AbortHandle; 2]> {
        self.core.as_ref().map(|core| core.critical.clone())
    }

    pub(crate) fn rio_supervisor(&self) -> Option<&Arc<ProcessManager>> {
        self.wiring.as_ref().map(|wiring| &wiring.process_manager)
    }

    #[cfg(feature = "audio-hardware")]
    fn track_mixer(&mut self, rt: &tokio::runtime::Handle, mixer: Arc<Mutex<AudioMixer>>) {
        if self.desktop {
            self.desktop_mixer = Some(mixer);
        } else if let Some(mut admission) = self.admission.clone() {
            self.mixer_stop = Some(rt.spawn(async move {
                admission.wait_for_device_retirement().await;
                matches!(
                    tokio::task::spawn_blocking(move || {
                        let stop = mixer.lock().take_stop();
                        stop.finish()
                    })
                    .await,
                    Ok(true)
                )
            }));
        }
    }

    pub(crate) async fn retire(self) -> bool {
        let Self {
            core,
            services,
            ptt,
            joystick,
            wiring,
            acquired_speech,
            #[cfg(feature = "audio-hardware")]
            audio_cleanup_failed,
            #[cfg(feature = "audio-hardware")]
            mixer_stop,
            #[cfg(feature = "audio-hardware")]
            desktop_mixer,
            #[cfg(windows)]
            vr,
            ..
        } = self;
        #[cfg(windows)]
        let vr_retirement = vr
            .or_else(|| wiring.as_ref()?.application_vr.lock().take())
            .map(|vr| {
                vr.request_stop();
                tokio::spawn(vr.retire())
            });
        if let Some(wiring) = &wiring {
            wiring.configuration_owner.clear_application_handler();
        }
        if let Some(core) = &core {
            let _ = core.stop.send(());
        } else if let Some(wiring) = &wiring {
            let _ = wiring.shutdown_tx.send(());
        }
        for task in &services {
            task.abort();
        }
        if let Some((stop, _)) = &joystick {
            stop.store(true, std::sync::atomic::Ordering::Release);
        }

        let speech = acquired_speech
            .or_else(|| wiring.as_ref().map(|wiring| wiring.speech_handle.clone()))
            .map(|speech| tokio::spawn(async move { speech.shutdown_confirmed().await }));
        #[cfg(feature = "audio-hardware")]
        let desktop_audio = wiring
            .as_ref()
            .and_then(|wiring| wiring.desktop_audio_lifecycle.clone());
        #[cfg(feature = "audio-hardware")]
        if let Some(audio) = &desktop_audio {
            audio.begin_retirement();
        }
        #[cfg(feature = "audio-hardware")]
        let capture_stop = wiring
            .as_ref()
            .filter(|_| desktop_audio.is_none())
            .map(|wiring| {
                let capture = wiring.audio_capture.clone();
                tokio::task::spawn_blocking(move || capture.stop_confirmed())
            });
        let mut complete = match ptt {
            Some(task) => matches!(task.await, Ok(true)),
            None => true,
        };
        for task in services {
            if let Err(error) = task.await {
                complete &= error.is_cancelled();
            }
        }
        if let Some(wiring) = &wiring {
            let bridge_tasks = wiring.bridge_client.lock().await.begin_shutdown();
            for task in bridge_tasks {
                if let Err(error) = task.await {
                    complete &= error.is_cancelled();
                }
            }
        }
        if let Some(core) = core {
            for task in core.tasks {
                complete &= task.await.is_ok();
            }
            if let Some(path) = core.token_dir {
                if let Err(error) = kiki_core::ipc_token::remove_token_file(&path) {
                    log::warn!("Failed to remove IPC token file: {error}");
                    complete = false;
                }
            }
        }
        #[cfg(feature = "audio-hardware")]
        {
            complete &= !audio_cleanup_failed;
            if let Some(audio) = desktop_audio {
                complete &= audio.wait_for_retirement().await;
            } else if let Some(mixer) = desktop_mixer {
                complete &= matches!(
                    tokio::task::spawn_blocking(move || {
                        let stop = mixer.lock().take_stop();
                        stop.finish()
                    })
                    .await,
                    Ok(true)
                );
            }
            if let Some(stop) = capture_stop {
                complete &= matches!(stop.await, Ok(true));
            }
            if let Some(stop) = mixer_stop {
                complete &= matches!(stop.await, Ok(true));
            }
        }
        let released = tokio::task::spawn_blocking(move || {
            drop(wiring);
            joystick.is_none_or(|(_, thread)| thread.join().is_ok())
        })
        .await;
        if let Some(speech) = speech {
            complete &= matches!(speech.await, Ok(true));
        }
        #[cfg(windows)]
        if let Some(retirement) = vr_retirement {
            complete &= matches!(retirement.await, Ok(true));
        }
        complete && matches!(released, Ok(true))
    }
}

// ── RuntimeWiring ────────────────────────────────────────────────────────────

/// Holds every subsystem handle that can be constructed without Tauri.
///
/// `RuntimeWiring::new(rt, network)` is callable in a unit test — no
/// `AppHandle` required — as long as the caller supplies a resolved
/// `NetworkConfig`. After construction, call `restore_settings()`, then
/// optionally `wire_vr()`, then `start_services()` to connect the
/// remaining UI-dependent pieces.
pub struct RuntimeWiring {
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    direct_inputs: Option<crate::application::DirectInputs>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    committed_radio: kiki_api::world_model::CommittedRadioReader,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    local_start: Mutex<Option<crate::ptt::event_loop::LocalStartRecognizer>>,
    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    direct_fallback: Mutex<Option<mpsc::Receiver<FallbackRequest>>>,
    pub(crate) runtime_instance_id: String,
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) observation: Arc<crate::application::integration::observation::Activity>,
    #[cfg(windows)]
    application_vr: Mutex<Option<VrRuntimeResources>>,
    #[cfg(feature = "audio-hardware")]
    pub desktop_audio_lifecycle: Option<DesktopAudioLifecycle>,
    pub configuration_owner: Arc<crate::configuration::ConfigurationOwner>,
    startup_ptt_revision: Mutex<Option<String>>,
    pub(crate) rt: tokio::runtime::Handle,
    pub process_manager: Arc<ProcessManager>,
    pub shutdown_tx: broadcast::Sender<()>,
    pub audio_capture: Arc<AudioCapture>,
    pub audio_mixer: Arc<Mutex<AudioMixer>>,
    #[cfg(feature = "audio-hardware")]
    pub mixer_handle: Arc<MixerHandle>,
    pub sfx_bank: Arc<Mutex<SfxBank>>,
    pub ptt_handler: Arc<PttHandler>,
    #[cfg(feature = "gamepad")]
    pub(crate) gamepad_source: crate::ptt::gamepad_source::GamepadSource,
    pub bridge_client: Arc<TokioMutex<BridgeClient>>,
    pub core_runtime: Arc<RwLock<CoreRuntime>>,
    pub world_model: Arc<RwLock<WorldModel>>,
    pub rio_connected: Arc<AtomicBool>,
    pub speech_handle: Arc<SpeechHandle>,
    pub intent_catalog: Arc<IntentCatalog>,
    pub session_owner: Arc<Mutex<SessionOwner>>,
    /// The `AppPaths.sessions` value captured at startup for the logger and
    /// desktop historical-query adapter. `None` means path resolution failed.
    pub session_dir: Option<PathBuf>,
    pub workspace_path: PathBuf,
    pub overlay_tx: broadcast::Sender<kiki_core::contracts::OverlayPayload>,
    pub(crate) transcript_tx: broadcast::Sender<crate::runtime::TranscriptEvent>,
    pub(crate) rio_status_tx: broadcast::Sender<String>,
    /// Takes the sender once in `start_services` — wrapped in Option so it can be consumed.
    pub(crate) active_tx_tx: Mutex<Option<watch::Sender<ActiveTx>>>,
    /// Startup speech-engine error detected during `new()`. Read by
    /// `start_services()` to emit user-visible feedback once the event sink is wired.
    pub(crate) startup_speech_error: Option<String>,
    pub(crate) feedback_tx: broadcast::Sender<crate::ptt::feedback_event::PttFeedbackEvent>,
    /// Path to the data directory where the IPC token file was written.
    /// Used by `shutdown()` to remove the token file without re-resolving AppPaths.
    ipc_token_dir: Option<PathBuf>,
    // Ownership anchor — the GrammarManager is shared via Arc into the
    // SpeechHandle; keeping it here ensures the allocation survives.
    #[allow(dead_code)]
    grammar_manager: Arc<GrammarManager>,
    /// Per-aircraft PTT binding store — shared with the aircraft watcher task
    /// and with Tauri desktop commands via AppState.
    pub aircraft_ptt_store: Arc<AircraftPttStore>,
    /// World-model broadcast sender hoisted from spawn_event_bus_consumers so
    /// the aircraft PTT watcher can subscribe via `.subscribe()`.
    pub(crate) world_state_tx: broadcast::Sender<kiki_api::UnifiedStateResponse>,
}

#[cfg(test)]
mod test_stage_metadata {
    pub(super) const STAGE_BOOTSTRAP: &str = "BOOTSTRAP";
    pub(super) const STAGE_CONTEXT: &str = "CONTEXT";
    pub(super) const STAGE_SERVICES: &str = "SERVICES";
    pub(super) const STAGE_SPEECH_PIPELINE: &str = "SPEECH_PIPELINE";
    pub(super) const STAGE_SPEECH_HEALTH: &str = "SPEECH_HEALTH";
    pub(super) const STAGE_INTEGRATION: &str = "INTEGRATION";

    pub(super) const STAGE_OWNER_NEW: &str = "new";

    pub(super) const NEW_STAGE_SEQUENCE: [&str; 6] = [
        STAGE_BOOTSTRAP,
        STAGE_CONTEXT,
        STAGE_SERVICES,
        STAGE_SPEECH_PIPELINE,
        STAGE_SPEECH_HEALTH,
        STAGE_INTEGRATION,
    ];

    pub(super) const STAGE_OWNER_BOUNDARY: [(&str, &str); 6] = [
        (STAGE_BOOTSTRAP, STAGE_OWNER_NEW),
        (STAGE_CONTEXT, STAGE_OWNER_NEW),
        (STAGE_SERVICES, STAGE_OWNER_NEW),
        (STAGE_SPEECH_PIPELINE, STAGE_OWNER_NEW),
        (STAGE_SPEECH_HEALTH, STAGE_OWNER_NEW),
        (STAGE_INTEGRATION, STAGE_OWNER_NEW),
    ];

    pub(super) const CRITICAL_OPERATION_ORDER: [&str; 4] = [
        "active_tx_receiver_wiring",
        "take_chunk_receiver_16k",
        "chunk_observer_wiring",
        "playback_sink_wiring",
    ];
}

impl RuntimeWiring {
    /// Build every subsystem that does **not** require a Tauri `AppHandle`.
    ///
    /// # Runtime Wiring Stages (Canonical)
    ///
    /// | Stage Label | Owner Boundary |
    /// |---|---|
    /// | Stage BOOTSTRAP — Runtime Bootstrap | `RuntimeWiring::new` |
    /// | Stage CONTEXT — Workspace and Model Context | `RuntimeWiring::new` |
    /// | Stage SERVICES — Independent Device and Process Services | `RuntimeWiring::new` |
    /// | Stage SPEECH_PIPELINE — Speech Recognition Pipeline | `RuntimeWiring::new` |
    /// | Stage SPEECH_HEALTH — Speech Health Gate | `RuntimeWiring::new` |
    /// | Stage INTEGRATION — Cross-Service Integration | `RuntimeWiring::new` |
    ///
    /// # Parameters
    /// * `rt` — a Tokio runtime handle used for async initialisation.
    /// * `network` — the process-scoped `NetworkConfig` snapshot. Caller
    ///   resolves this via `kiki_core::bootstrap::resolve_network_config()`
    ///   at the process edge (desktop preflight) so every listener and
    ///   handshake in this process observes the same bind address and
    ///   ports. `NetworkConfig` is not re-resolved below this call and
    ///   network env vars (`CORE_BIND_ADDR`, `CORE_HTTP_PORT`, …) are not
    ///   re-read past the process edge. Other env-driven subsystems
    ///   below — speech model path, IPC token, DCS-BIOS dir — still read
    ///   their own env vars legitimately.
    pub fn new(rt: tokio::runtime::Handle, network: NetworkConfig) -> Result<Self, WiringError> {
        let configuration_owner = crate::configuration::ConfigurationOwner::current()
            .map_err(|e| crate::RuntimeError::from(crate::SettingsError::from(e)))?;
        Self::build(
            rt,
            network,
            configuration_owner,
            None,
            &mut HeadlessResources::default(),
        )
    }

    fn build(
        rt: tokio::runtime::Handle,
        network: NetworkConfig,
        configuration_owner: Arc<crate::configuration::ConfigurationOwner>,
        listeners: Option<CriticalListeners>,
        resources: &mut HeadlessResources,
    ) -> Result<Self, WiringError> {
        // ── Stage BOOTSTRAP — Runtime Bootstrap ─────────────────────
        // `AppPaths::resolve` here is scoped to the speech pipeline's
        // `env_file` input; `NetworkConfig` has already been threaded
        // in via the `network` parameter and is NOT re-resolved here.
        let app_paths = match kiki_core::paths::AppPaths::resolve() {
            Ok(paths) => Some(paths),
            Err(err) => {
                log::warn!(
                    "[startup] AppPaths resolution failed; using relative .env fallback: {err}"
                );
                None
            }
        };
        let env_file = app_paths
            .as_ref()
            .map(|p| p.env_file())
            .unwrap_or_else(|| std::path::PathBuf::from(".env"));
        let session_dir = app_paths.as_ref().map(|p| p.sessions.clone());
        let data_dir = app_paths.as_ref().map(|p| p.root.clone());
        let settings = resources
            .integration
            .then(|| read_startup_settings(&configuration_owner))
            .transpose()?;
        let bootstrap = Self::build_stage_bootstrap(
            &rt,
            session_dir.clone(),
            data_dir,
            network,
            listeners,
            &mut resources.core,
            settings.as_ref(),
        );

        // ── Stage CONTEXT — Workspace and Model Context ─────────────
        let context = Self::build_stage_context(&rt, &bootstrap.world_model);

        // ── Stage SERVICES — Independent Device and Process Services ─
        #[cfg(feature = "audio-hardware")]
        let acquire_mixer = Self::acquire_startup_mixer;
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        let acquire_mixer = if resources
            .direct_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.controls.is_some())
        {
            // Direct voice fixtures own their playback observations and have no hardware endpoint.
            |_: Option<&kiki_desktop_contracts::settings::AudioDeviceSelection>,
             _: Option<&AudioAdmission>,
             _: &mut bool| Ok(AudioMixer::new_test(48_000))
        } else {
            acquire_mixer
        };
        let services = Self::build_stage_services(
            &context.workspace_path,
            bootstrap.network,
            #[cfg(feature = "audio-hardware")]
            &rt,
            resources,
            #[cfg(all(windows, feature = "audio-hardware"))]
            settings.as_ref().map(|settings| &settings.audio),
            #[cfg(feature = "audio-hardware")]
            acquire_mixer,
        )?;
        if let Some(token) = bootstrap.ipc_token.clone() {
            services.process_manager.set_core_ipc_token(token);
        }
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        if resources.integration {
            let issuer =
                rt.block_on(async { bootstrap.core_runtime.read().await.dcs_attachments.clone() });
            services.process_manager.set_integration_dcs_issuer(issuer);
        }
        #[cfg(all(windows, feature = "audio-hardware"))]
        if let Some(path) = resources
            .direct_inputs
            .as_ref()
            .and_then(crate::application::DirectInputs::integration_rio_path)
        {
            services.process_manager.select_integration_rio_path(path);
        }

        // ── Stage SPEECH_PIPELINE — Speech Recognition Pipeline ─────
        let model = resources.admitted_model.take().map_or_else(
            || kiki_speech::resolve_model_path(&context.workspace_path, &env_file),
            |model| kiki_speech::resolve_model_location(&context.workspace_path, model),
        );
        let speech_pipeline = Self::build_stage_speech_pipeline(
            &rt,
            &context.intent_dir,
            &services.audio_capture,
            bootstrap.ipc_token.clone(),
            (&model, settings.as_ref()),
            resources,
        )?;

        // ── Stage SPEECH_HEALTH — Speech Health Gate ────────────────
        let startup_speech_error =
            Self::build_stage_speech_health(&rt, &speech_pipeline.speech_handle, &model);

        // ── Stage INTEGRATION — Cross-Service Integration ───────────
        let bridge_client = Self::build_stage_integration(
            &rt,
            &services.audio_capture,
            &speech_pipeline.speech_handle,
            bootstrap.ipc_token.as_deref(),
        );
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        if let Some(url) = resources
            .direct_inputs
            .as_ref()
            .and_then(|inputs| inputs.controls.as_ref())
            .and_then(|controls| controls.bridge_url.as_ref())
        {
            rt.block_on(async { bridge_client.lock().await.set_test_connect_url(url.clone()) });
        }
        if !resources.headless && resources.uses_legacy_rio_audio() && !resources.isolated_desktop {
            services
                .process_manager
                .attach_managed_capture(&bridge_client);
        }
        #[cfg(feature = "audio-hardware")]
        if let Some(audio) = &services.desktop_audio_lifecycle {
            rt.block_on(async {
                bridge_client
                    .lock()
                    .await
                    .set_desktop_audio_admission(audio.admission());
            });
        }

        #[cfg(feature = "audio-hardware")]
        rt.block_on(
            resources.attach_legacy_rio_playback(&bootstrap.core_runtime, &services.mixer_handle),
        );

        let (feedback_tx, _feedback_rx) =
            broadcast::channel::<crate::ptt::feedback_event::PttFeedbackEvent>(64);
        let (world_state_tx, _) = broadcast::channel::<kiki_api::UnifiedStateResponse>(16);

        let aircraft_ptt_root = kiki_core::paths::AppPaths::resolve()
            .map(|p| p.root.clone())
            .map_err(|source| {
                crate::RuntimeError::from(ProcessError::AppPaths {
                    context: Some("aircraft PTT store"),
                    source,
                })
            })?;
        let aircraft_ptt_store = Arc::new(AircraftPttStore::new(aircraft_ptt_root));

        {
            let mixer = services.audio_mixer.clone();
            let ptt = services.ptt_handler.clone();
            let world = bootstrap.world_model.clone();
            configuration_owner.set_application_handler(Arc::new(
                move |resource, document, keys| {
                    apply_configuration(&ptt, &mixer, &world, resource, document, keys)
                },
            ));
        }

        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let committed_radio =
            rt.block_on(async { bootstrap.world_model.read().await.committed_radio_reader() });
        Ok(RuntimeWiring {
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            direct_inputs: resources.direct_inputs.clone(),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            committed_radio,
            runtime_instance_id: bootstrap.runtime_instance_id,
            #[cfg(any(target_os = "macos", windows))]
            observation: Arc::new(Default::default()),
            #[cfg(windows)]
            application_vr: Mutex::new(None),
            #[cfg(feature = "audio-hardware")]
            desktop_audio_lifecycle: services.desktop_audio_lifecycle,
            configuration_owner,
            startup_ptt_revision: Mutex::new(None),
            rt,
            process_manager: services.process_manager,
            shutdown_tx: bootstrap.shutdown_tx,
            audio_capture: services.audio_capture,
            audio_mixer: services.audio_mixer,
            #[cfg(feature = "audio-hardware")]
            mixer_handle: services.mixer_handle,
            sfx_bank: services.sfx_bank,
            ptt_handler: services.ptt_handler,
            #[cfg(feature = "gamepad")]
            gamepad_source: Default::default(),
            bridge_client,
            core_runtime: bootstrap.core_runtime,
            world_model: bootstrap.world_model,
            rio_connected: bootstrap.rio_connected,
            speech_handle: speech_pipeline.speech_handle,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            local_start: Mutex::new(speech_pipeline.local_start),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            direct_fallback: Mutex::new(speech_pipeline.direct_fallback),
            intent_catalog: speech_pipeline.intent_catalog,
            session_owner: Arc::new(Mutex::new(SessionOwner::Idle)),
            session_dir,
            workspace_path: context.workspace_path,
            overlay_tx: bootstrap.overlay_tx,
            transcript_tx: bootstrap.transcript_tx,
            rio_status_tx: bootstrap.rio_status_tx,
            active_tx_tx: Mutex::new(Some(context.active_tx_tx)),
            grammar_manager: speech_pipeline.grammar_manager,
            startup_speech_error,
            feedback_tx,
            aircraft_ptt_store,
            world_state_tx,
            ipc_token_dir: bootstrap.ipc_token_dir,
        })
    }

    fn build_stage_bootstrap(
        rt: &tokio::runtime::Handle,
        session_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        network: NetworkConfig,
        listeners: Option<CriticalListeners>,
        resources: &mut Option<CoreResources>,
        settings: Option<&crate::settings::Settings>,
    ) -> BootstrapStageOutputs {
        // The Windows child supplies the guarded fake through its listeners.
        // On other platforms this network-only child needs no VAICOM transport.
        #[cfg(all(test, not(windows)))]
        let vaicom_mode = std::env::var_os(TEST_BOOTSTRAP_NETWORK_CHILD).is_none();
        #[cfg(not(all(test, not(windows))))]
        let vaicom_mode = true;
        let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let isolated_desktop = listeners
            .as_ref()
            .is_some_and(|listeners| listeners.isolated_desktop);
        let (dcs_bios_dir, dcs_install_dir) = if isolated_desktop {
            (None, None)
        } else {
            let compatibility_settings;
            let settings = match settings {
                Some(settings) => Some(settings),
                None => {
                    compatibility_settings = crate::settings::get_settings()
                        .inspect_err(|error| {
                            log::warn!("Failed to load settings for DCS-BIOS resolution: {error}")
                        })
                        .ok();
                    compatibility_settings.as_ref()
                }
            };
            let (saved_games_path, auto_detect) = settings
                .as_ref()
                .map(|s| (s.dcs.saved_games_path.clone(), s.dcs.auto_detect))
                .unwrap_or((None, true));
            let bios = kiki_dcs::resolve_dcs_bios_dir(saved_games_path.as_deref(), auto_detect);
            let install = settings
                .and_then(|s| s.dcs.install_path.as_ref())
                .map(Into::into);
            (bios, install)
        };
        let (runtime_handles, critical) = rt.block_on(async {
            CoreRuntime::start_with_listeners(
                CoreRuntimeConfig {
                    vaicom_mode,
                    session_dir,
                    data_dir,
                    dcs_bios_dir,
                    dcs_install_dir,
                    network: network.clone(),
                },
                shutdown_rx,
                listeners,
            )
            .await
        });
        *resources = Some(CoreResources {
            stop: shutdown_tx.clone(),
            tasks: runtime_handles.task_handles,
            critical,
            token_dir: runtime_handles.ipc_token_dir.clone(),
        });

        BootstrapStageOutputs {
            runtime_instance_id: runtime_handles.runtime_instance_id,
            shutdown_tx,
            core_runtime: runtime_handles.core_runtime,
            world_model: runtime_handles.world_model,
            rio_connected: runtime_handles.rio_connected,
            overlay_tx: runtime_handles.overlay_tx,
            transcript_tx: runtime_handles.transcript_tx,
            rio_status_tx: runtime_handles.rio_status_tx,
            ipc_token_dir: runtime_handles.ipc_token_dir,
            ipc_token: runtime_handles.ipc_token,
            network,
        }
    }

    fn build_stage_context(
        rt: &tokio::runtime::Handle,
        world_model: &Arc<RwLock<WorldModel>>,
    ) -> ContextStageOutputs {
        let workspace_path = {
            let cwd = match std::env::current_dir() {
                Ok(path) => path,
                Err(error) => {
                    log::warn!(
                        "Failed to resolve current working directory: {error}. Falling back to current directory marker '.'"
                    );
                    std::path::PathBuf::from(".")
                }
            };
            find_workspace_root(&cwd)
                .unwrap_or_else(|| {
                    let fallback = cwd.parent().unwrap_or(&cwd);
                    log::warn!("Could not find workspace root. Falling back to {fallback:?}");
                    fallback
                })
                .to_path_buf()
        };

        let (active_tx_tx, active_tx_rx) = watch::channel(ActiveTx::None);
        rt.block_on(async {
            let mut model: tokio::sync::RwLockWriteGuard<'_, WorldModel> =
                world_model.write().await;
            model.set_active_tx_receiver(active_tx_rx);
        });

        ContextStageOutputs {
            intent_dir: workspace_path.join("contracts").join("intents"),
            workspace_path,
            active_tx_tx,
        }
    }

    #[cfg(feature = "audio-hardware")]
    fn acquire_startup_mixer(
        selection: Option<&kiki_desktop_contracts::settings::AudioDeviceSelection>,
        admission: Option<&AudioAdmission>,
        cleanup_failed: &mut bool,
    ) -> Result<(AudioMixer, RioWriteState), crate::RuntimeError> {
        #[cfg(windows)]
        if let Some(selection) = selection {
            return AudioMixer::new_with_configured_output(
                Some(selection),
                admission,
                cleanup_failed,
            );
        }
        #[cfg(not(windows))]
        let _ = selection;
        AudioMixer::new_with_admission(None, admission, cleanup_failed)
    }

    fn build_stage_services(
        workspace_path: &Path,
        network: NetworkConfig,
        #[cfg(feature = "audio-hardware")] rt: &tokio::runtime::Handle,
        resources: &mut HeadlessResources,
        #[cfg(all(windows, feature = "audio-hardware"))] audio_settings: Option<
            &kiki_desktop_contracts::settings::AudioSettings,
        >,
        #[cfg(feature = "audio-hardware")] acquire_mixer: impl FnOnce(
            Option<&kiki_desktop_contracts::settings::AudioDeviceSelection>,
            Option<&AudioAdmission>,
            &mut bool,
        ) -> Result<
            (AudioMixer, RioWriteState),
            crate::RuntimeError,
        >,
    ) -> Result<ServicesStageOutputs, WiringError> {
        #[cfg(feature = "audio-hardware")]
        let desktop_gate = (!resources.headless).then(|| {
            Arc::new(DesktopAdmission::new(
                resources.admission.clone(),
                #[cfg(windows)]
                resources.audio.clone(),
            ))
        });
        #[cfg(feature = "audio-hardware")]
        let admission = desktop_gate
            .clone()
            .map(AudioAdmission::Desktop)
            .or_else(|| resources.admission.clone().map(AudioAdmission::Headless));
        let mut process_manager = ProcessManager::new(workspace_path.to_path_buf(), network)?;
        if let Some(admission) = resources.admission.clone() {
            process_manager.set_application_admission(admission);
        }
        let process_manager = Arc::new(process_manager);
        #[cfg(feature = "audio-hardware")]
        let audio_capture = {
            let capture = admission
                .clone()
                .map_or_else(AudioCapture::new, AudioCapture::with_admission);
            #[cfg(windows)]
            let capture = capture.with_configured_input(
                audio_settings.and_then(|settings| settings.input_device.clone()),
            );
            Arc::new(capture)
        };
        #[cfg(not(feature = "audio-hardware"))]
        let audio_capture = Arc::new(AudioCapture::new());
        #[cfg(feature = "audio-hardware")]
        let (initial_mixer, rio_write_state) = acquire_mixer(
            #[cfg(windows)]
            audio_settings.and_then(|settings| settings.output_device.as_ref()),
            #[cfg(not(windows))]
            None,
            admission.as_ref(),
            &mut resources.audio_cleanup_failed,
        )?;
        #[cfg(not(feature = "audio-hardware"))]
        let initial_mixer = AudioMixer::new(None)?;
        #[cfg(feature = "audio-hardware")]
        let sample_rate = initial_mixer.device_sample_rate();
        let audio_mixer = Arc::new(Mutex::new(initial_mixer));
        #[cfg(feature = "audio-hardware")]
        resources.track_mixer(rt, audio_mixer.clone());
        #[cfg(feature = "audio-hardware")]
        let initial_sfx_bank =
            SfxBank::load(&resolve_sfx_dir(), sample_rate).map_err(crate::RuntimeError::from)?;
        #[cfg(not(feature = "audio-hardware"))]
        let initial_sfx_bank = SfxBank;
        #[cfg(feature = "audio-hardware")]
        let mixer_handle = Arc::new(MixerHandle::new(rio_write_state));

        let sfx_bank = Arc::new(Mutex::new(initial_sfx_bank));
        #[cfg(feature = "audio-hardware")]
        let desktop_audio_lifecycle = desktop_gate.map(|gate| {
            DesktopAudioLifecycle::new(
                rt.clone(),
                gate,
                audio_capture.clone(),
                audio_mixer.clone(),
                mixer_handle.clone(),
                sfx_bank.clone(),
            )
        });
        Ok(ServicesStageOutputs {
            #[cfg(feature = "audio-hardware")]
            desktop_audio_lifecycle,
            process_manager,
            audio_capture,
            audio_mixer,
            sfx_bank,
            ptt_handler: Arc::new(PttHandler::new()),
            #[cfg(feature = "audio-hardware")]
            mixer_handle,
        })
    }

    fn build_stage_speech_pipeline(
        rt: &tokio::runtime::Handle,
        intent_dir: &Path,
        audio_capture: &Arc<AudioCapture>,
        ipc_token: Option<Arc<str>>,
        configuration: (&str, Option<&crate::settings::Settings>),
        resources: &mut HeadlessResources,
    ) -> Result<SpeechPipelineStageOutputs, WiringError> {
        let (model_path, settings) = configuration;
        let catalog = Arc::new(IntentCatalog::load(intent_dir)?);
        let intent_catalog = Arc::clone(&catalog);
        let tokens = GrammarTokens::load(intent_dir)?;
        let recipient_resolver = RecipientResolver::load(intent_dir)?;
        let grammar_manager = Arc::new(GrammarManager::from_catalog_with_tokens(&catalog, tokens));
        let (fallback_tx, fallback_rx) = mpsc::channel::<FallbackRequest>(32);
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        let test_controls = resources
            .direct_inputs
            .as_ref()
            .and_then(|inputs| inputs.controls.clone());
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        let cancel_fixture = test_controls
            .as_ref()
            .and_then(|controls| controls.local_cancel.clone());
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        let fallback_url = if let Some(controls) = &test_controls {
            controls
                .fallback_requests
                .lock()
                .replace(fallback_tx.clone());
            controls.fallback_url.clone()
        } else {
            DEFAULT_RIO_URL.to_string()
        };
        #[cfg(not(all(test, windows, feature = "audio-hardware")))]
        let fallback_url = DEFAULT_RIO_URL.to_string();
        let fallback_sender = RioAudioSender::new(fallback_url, ipc_token);

        let headless = resources.admission.is_some() || resources.headless;
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let direct_selected = resources
            .direct_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.selected());
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let direct_fallback = if direct_selected {
            Some(fallback_rx)
        } else {
            spawn_service(
                rt,
                &mut resources.services,
                run_fallback_requests(fallback_rx, fallback_sender, headless),
            );
            None
        };
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        spawn_service(
            rt,
            &mut resources.services,
            run_fallback_requests(fallback_rx, fallback_sender, headless),
        );

        let compatibility_settings;
        let saved_settings = match settings {
            Some(settings) => settings,
            None => {
                compatibility_settings = crate::settings::get_settings()
                    .inspect_err(|error| {
                        log::warn!("[settings] failed to load settings; using defaults: {error}")
                    })
                    .unwrap_or_default();
                &compatibility_settings
            }
        };
        let confidence_threshold =
            crate::settings::resolve_speech_confidence_threshold(saved_settings);

        let speech_admission = resources.admission.clone().map(|admission| {
            Arc::new(move || admission.allows_speech_acquisition())
                as Arc<dyn Fn() -> bool + Send + Sync>
        });
        let create_native_backend = || match &speech_admission {
            Some(allows) => kiki_speech::create_backend_for_model_with_admission(
                model_path.to_owned(),
                allows.clone(),
            ),
            None => Box::new(kiki_speech::worker::VoskInProcess::new(
                model_path.to_owned(),
            )),
        };
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        // Select the fixture backend before spawning any Vosk worker. The
        // constructor starts loading the model even if we immediately drop it.
        let backend = test_controls
            .as_ref()
            .map(|_| {
                cancel_fixture
                    .as_ref()
                    .and_then(|fixture| fixture.backend.lock().take())
                    .unwrap_or_else(|| Box::new(crate::ptt::event_loop::StubRecognizerBackend))
            })
            .unwrap_or_else(create_native_backend);
        #[cfg(not(all(test, windows, feature = "audio-hardware")))]
        let backend = create_native_backend();
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let (backend, local_start) = if direct_selected {
            let (backend, start) =
                crate::ptt::event_loop::LocalStartRecognizer::share(backend, confidence_threshold);
            (backend, Some(start))
        } else {
            (backend, None)
        };
        let orchestrator = RecognitionOrchestrator::with_resolver(
            catalog,
            backend,
            fallback_tx,
            Arc::clone(&grammar_manager),
            recipient_resolver,
            confidence_threshold,
        );

        let session_timeout_secs =
            crate::settings::resolve_speech_session_timeout_secs(saved_settings);
        #[cfg(feature = "audio-hardware")]
        let audio_rx_16k = audio_capture
            .take_chunk_receiver_16k()
            .expect("AudioCapture must provide a 16 kHz chunk receiver");
        // NullAudioCapture intentionally has no stream. A closed receiver lets
        // the actor disable its local-audio select branch while preserving its
        // control/remote-audio channels and explicit shutdown.
        #[cfg(not(feature = "audio-hardware"))]
        let audio_rx_16k = audio_capture.take_chunk_receiver_16k().unwrap_or_else(|| {
            let (_tx, rx) = mpsc::channel(1);
            rx
        });
        let timeout = Duration::from_secs(session_timeout_secs);
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        let timeout = cancel_fixture
            .as_ref()
            .map_or(timeout, |fixture| fixture.session_timeout);
        let speech_handle = Arc::new(match speech_admission {
            Some(allows) => SpeechHandle::new_with_admission(
                orchestrator,
                Arc::clone(&grammar_manager),
                timeout,
                audio_rx_16k,
                allows,
            ),
            None => SpeechHandle::new(
                orchestrator,
                Arc::clone(&grammar_manager),
                timeout,
                audio_rx_16k,
            ),
        });
        if resources.admission.is_some() || resources.headless {
            resources.acquired_speech = Some(speech_handle.clone());
        }

        Ok(SpeechPipelineStageOutputs {
            speech_handle,
            intent_catalog,
            grammar_manager,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            local_start,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            direct_fallback,
        })
    }

    fn build_stage_speech_health(
        rt: &tokio::runtime::Handle,
        speech_handle: &Arc<SpeechHandle>,
        model_path: &str,
    ) -> Option<String> {
        let preflight_error = kiki_speech::vosk_preflight::validate_vosk_prerequisites(model_path)
            .err()
            .map(|e| e.to_string());
        if let Some(ref error) = preflight_error {
            log::warn!("[startup] Vosk pre-flight: {error}");
        }

        let health_result = rt.block_on(async {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                speech_handle.health_check(),
            )
            .await
        });
        let startup_speech_error = Self::derive_startup_speech_error(
            preflight_error,
            health_result.map(|r| r.map_err(|e| e.to_string())),
        );

        if let Some(ref error) = startup_speech_error {
            log::error!("[startup] Speech engine unhealthy: {error}");
        }
        startup_speech_error
    }

    fn build_stage_integration(
        rt: &tokio::runtime::Handle,
        audio_capture: &Arc<AudioCapture>,
        speech_handle: &Arc<SpeechHandle>,
        ipc_token: Option<&str>,
    ) -> Arc<TokioMutex<BridgeClient>> {
        let bridge_client = Arc::new(TokioMutex::new(BridgeClient::new(
            Arc::clone(audio_capture) as Arc<dyn AudioSource>,
            ipc_token,
        )));

        {
            let speech_handle_for_observer = Arc::clone(speech_handle);
            rt.block_on(async {
                let mut client = bridge_client.lock().await;
                client.set_chunk_observer(Some(Arc::new(move |samples: &[i16]| {
                    use kiki_speech::actor::Dropped as SpeechDropped;
                    match speech_handle_for_observer.push_audio_chunk_24k(samples) {
                        Ok(()) => {}
                        Err(SpeechDropped::NoSession) => {}
                        Err(SpeechDropped::Overloaded) => {
                            log::warn!("[speech] actor audio queue overloaded; dropping chunk");
                        }
                        Err(SpeechDropped::Closed) => {
                            log::warn!("[speech] actor offline; dropping chunk");
                        }
                    }
                })));
            });
        }

        bridge_client
    }

    fn derive_startup_speech_error(
        preflight_error: Option<String>,
        health: Result<Result<BackendHealthStatus, String>, tokio::time::error::Elapsed>,
    ) -> Option<String> {
        match health {
            Ok(Ok(BackendHealthStatus::Healthy)) => None,
            Ok(Ok(BackendHealthStatus::Unavailable { reason })) => {
                if let Some(detail) = preflight_error {
                    Some(format!("{reason} ({detail}). Restart the app to retry."))
                } else {
                    Some(format!("{reason}. Restart the app to retry."))
                }
            }
            Ok(Err(error)) => Some(format!("Speech actor failed to start: {error}")),
            Err(_timeout) => {
                if let Some(detail) = preflight_error {
                    Some(format!(
                        "Speech engine startup timed out (>5 s). Pre-flight: {detail}."
                    ))
                } else {
                    Some(
                        "Speech engine startup timed out (>5 s). It may still be loading."
                            .to_string(),
                    )
                }
            }
        }
    }

    /// Returns the startup speech error formatted for display in the UI overlay.
    pub fn startup_speech_error_for_ui(&self) -> Option<String> {
        self.startup_speech_error
            .as_ref()
            .map(|error| format!("[Speech Offline] {error}"))
    }

    /// Restores live settings from the configuration owner's current revision.
    pub fn restore_settings(&self) {
        if let Err(error) = self.restore_settings_result() {
            log::warn!("[Runtime] Could not read current startup settings: {error}");
        }
    }

    fn restore_settings_result(&self) -> Result<(), crate::configuration::ConfigurationError> {
        use crate::configuration::ConfigurationApplication;

        let mut startup_ptt_revision = self.startup_ptt_revision.lock();
        *startup_ptt_revision = None;
        let result = self.configuration_owner.restore_runtime_settings()?;
        for field in result.fields {
            if crate::configuration::is_pending_startup_ptt(&field) {
                startup_ptt_revision.clone_from(&result.revision);
            }
            if field.application == ConfigurationApplication::ApplyFailed {
                log::warn!(
                    "[Runtime] Startup settings application failed for {}",
                    field.key
                );
            }
        }
        Ok(())
    }

    #[cfg(windows)]
    pub fn with_application_vr<T>(
        &self,
        use_overlay: impl FnOnce(&kiki_vr::VrOverlayHandle) -> T,
    ) -> Option<T> {
        self.application_vr
            .lock()
            .as_ref()
            .map(|vr| use_overlay(vr.overlay()))
    }

    /// Wire the VR overlay (Windows only).
    ///
    /// Reads VR settings, creates the `VrOverlayHandle`, spawns a phase-monitor
    /// task and a visual forwarding task.  Returns the handle so the
    /// caller can store it in Tauri managed state.
    #[cfg(windows)]
    pub fn wire_vr(&self) -> Arc<kiki_vr::VrOverlayHandle> {
        self.wire_vr_with_admission(None, VrForwarding::Active)
            .handle
    }

    /// Acquire the applied VR worker and its tasks for application ownership.
    #[cfg(windows)]
    pub fn wire_vr_owned(&self) -> VrRuntimeResources {
        self.wire_vr_with_admission(None, VrForwarding::Pending)
    }

    #[cfg(windows)]
    fn wire_vr_with_admission(
        &self,
        admission: Option<crate::application::HeadlessAdmission>,
        initial_forwarding: VrForwarding,
    ) -> VrRuntimeResources {
        let vr_settings = crate::settings::get_settings()
            .map(|s| kiki_vr::VrSettings::from(s.vr))
            .unwrap_or_default();
        self.wire_vr_with_settings(&vr_settings, admission, initial_forwarding)
    }

    #[cfg(windows)]
    fn wire_vr_with_settings(
        &self,
        vr_settings: &kiki_vr::VrSettings,
        admission: Option<crate::application::HeadlessAdmission>,
        initial_forwarding: VrForwarding,
    ) -> VrRuntimeResources {
        self.wire_vr_with_worker(
            vr_settings,
            admission,
            initial_forwarding,
            |settings, phase, start, admits| {
                kiki_vr::VrOverlayHandle::new_gated(settings, Some(phase), start, admits)
            },
        )
    }

    #[cfg(windows)]
    fn wire_vr_with_worker(
        &self,
        vr_settings: &kiki_vr::VrSettings,
        admission: Option<crate::application::HeadlessAdmission>,
        initial_forwarding: VrForwarding,
        gated_worker: impl FnOnce(
            &kiki_vr::VrSettings,
            watch::Receiver<FlightPhase>,
            std::sync::mpsc::Receiver<()>,
            Box<dyn Fn() -> bool + Send>,
        ) -> kiki_vr::VrOverlayHandle,
    ) -> VrRuntimeResources {
        let mut tasks = Vec::new();
        let (forwarding, mut phase_forwarding) = watch::channel(initial_forwarding);
        let overlay_forwarding = phase_forwarding.clone();
        // Create a watch channel for flight-phase updates.
        // The receiver is polled lock-free by the VrOverlay thread.
        let initial_phase = {
            let wm = self.rt.block_on(self.world_model.read());
            wm.snapshot_v2.derived.phase
        };
        let (phase_tx, phase_rx) = watch::channel(initial_phase);

        let vr_handle = if initial_forwarding == VrForwarding::Active {
            kiki_vr::VrOverlayHandle::new(vr_settings, Some(phase_rx))
        } else {
            let (start, startup) = std::sync::mpsc::channel();
            let mut registration = forwarding.subscribe();
            let mut startup_admission = admission.clone();
            spawn_service(&self.rt, &mut tasks, async move {
                if let Some(admission) = &mut startup_admission {
                    if !admission.wait_until_ready().await {
                        return;
                    }
                }
                if registration
                    .wait_for(|state| *state != VrForwarding::Pending)
                    .await
                    .is_err()
                {
                    return;
                }
                forward_vr_work(&registration, startup_admission.as_ref(), || {
                    let _ = start.send(());
                });
            });
            let native_registration = forwarding.subscribe();
            let native_admission = admission.clone();
            gated_worker(
                vr_settings,
                phase_rx,
                startup,
                Box::new(move || {
                    admits_native_vr_work(&native_registration, native_admission.as_ref())
                }),
            )
        };
        let vr_handle = Arc::new(vr_handle);

        // Spawn a task to feed phase changes from the world model into the watch channel.
        let world_model_for_phase = self.world_model.clone();
        let mut phase_admission = admission.clone();
        spawn_service(&self.rt, &mut tasks, async move {
            if let Some(admission) = &mut phase_admission {
                if !admission.wait_until_ready().await {
                    return;
                }
            }
            let mut last_phase = initial_phase;
            loop {
                tokio::select! {
                    result = phase_forwarding.changed() => {
                        if result.is_err() { break; }
                        continue;
                    }
                    () = tokio::time::sleep(Duration::from_millis(200)) => {}
                }
                let phase = {
                    let wm = world_model_for_phase.read().await;
                    wm.snapshot_v2.derived.phase
                };
                forward_vr_phase(
                    &phase_forwarding,
                    phase_admission.as_ref(),
                    &phase_tx,
                    &mut last_phase,
                    phase,
                );
            }
        });

        // Spawn VR overlay forwarding task.
        let overlay_rx = self.overlay_tx.subscribe();
        let vr_handle_for_task = vr_handle.clone();
        let legacy_sender =
            (initial_forwarding == VrForwarding::Active).then(|| forwarding.clone());
        let overlay_admission = admission;
        spawn_service(&self.rt, &mut tasks, async move {
            let _legacy_sender = legacy_sender;
            forward_overlays(
                overlay_rx,
                overlay_forwarding,
                overlay_admission,
                |payload| {
                    let _ = vr_handle_for_task.send(kiki_vr::handle::VrCommand::Payload(payload));
                },
            )
            .await;
        });

        VrRuntimeResources {
            forwarding,
            handle: vr_handle,
            tasks,
        }
    }

    /// Spawn the PTT event loop, joystick listener, background WS connect,
    /// and runtime event-bus watcher/consumer tasks.
    ///
    /// Must be called exactly once.
    pub fn start_services(
        &self,
        event_sink: Arc<dyn UxEventSink>,
        event_bus: Arc<dyn RuntimeEventBus>,
    ) {
        self.start_services_tracked(
            event_sink,
            event_bus,
            &mut Vec::new(),
            &mut None,
            None,
            true,
        );
    }

    fn start_launcher_ptt(
        &self,
        context: crate::ptt::event_loop::PttEventLoopContext,
        tasks: &mut Vec<JoinHandle<()>>,
    ) {
        #[cfg(feature = "audio-hardware")]
        if let Some(audio) = &self.desktop_audio_lifecycle {
            let retiring = audio.retirement_signal();
            #[cfg(any(windows, target_os = "macos"))]
            if let Some(inputs) = self
                .direct_inputs
                .as_ref()
                .filter(|inputs| inputs.selected())
            {
                let local_start = self.local_start.lock().take();
                let fallback = self.direct_fallback.lock().take();
                let direct =
                    self.audio_capture
                        .install_direct_input()
                        .and_then(|(epochs, packets)| {
                            let committed_radio = self.committed_radio.clone();
                            let edges = self.ptt_handler.install_direct_admission(
                                epochs.clone(),
                                Some(Box::new(move |slot| {
                                    crate::ptt::event_loop::resolve_committed_press(
                                        slot,
                                        &committed_radio,
                                    )
                                })),
                            )?;
                            let sink = self.mixer_handle.estimated_sink();
                            let voice_mixer = Some(self.mixer_handle.clone());
                            let mixer = self.mixer_handle.clone();
                            let qualified_drain: Option<
                                Arc<crate::ptt::event_loop::QualifiedDrain>,
                            > = Some(Arc::new(move |owner, route| {
                                mixer.take_estimated_completion(owner, route)
                            }));
                            #[cfg(test)]
                            let (sink, qualified_drain, voice_mixer) = inputs
                                .controls
                                .as_ref()
                                .and_then(|controls| controls.playback_sink.as_ref())
                                .map(|playback| {
                                    (
                                        playback.sink.clone(),
                                        playback.qualified_drain.clone(),
                                        None,
                                    )
                                })
                                .unwrap_or((sink, qualified_drain, voice_mixer));
                            Some(crate::ptt::event_loop::DirectDesktopInput {
                                endpoint: inputs.loopback_endpoint(),
                                attachment_owner: inputs.attachment_owner.clone(),
                                managed: inputs.managed.clone(),
                                protected: inputs
                                    .protected
                                    .as_ref()
                                    .map(|(connector, _)| connector.clone()),
                                core_relay: (inputs.protected.is_some() || inputs.uses_owned_foreground()).then(|| {
                                    let instance = self.runtime_instance_id.clone();
                                    let runtime = self.core_runtime.clone();
                                    let world = self.world_model.clone();
                                    let configuration = self.configuration_owner.clone();
                                    let source: crate::ptt::event_loop::CoreRelaySource = Arc::new(move || {
                                        crate::protected_rio_transport::VerifiedCoreRelay::from_local_runtime(
                                            instance.clone(), &world, &runtime,
                                        ).with_preferences(configuration.conversation_prompts(None).unwrap_or_default().dcs)
                                    });
                                    source
                                }),
                                shared_restart: inputs
                                    .protected
                                    .as_ref()
                                    .map(|(_, restart)| restart.clone()),
                                owned_foreground: inputs
                                    .uses_owned_foreground()
                                    .then(|| self.process_manager.clone()),
                                epochs,
                                packets,
                                edges,
                                sink,
                                voice_mixer,
                                qualified_drain,
                                admission: audio.admission(),
                                capture: self.audio_capture.clone(),
                                local_start,
                                configuration: self.configuration_owner.clone(),
                                fallback,
                                #[cfg(test)]
                                lifecycle: inputs
                                    .controls
                                    .as_ref()
                                    .map(|controls| controls.commands.clone()),
                                #[cfg(not(test))]
                                lifecycle: None,
                                #[cfg(test)]
                                controls: inputs.controls.clone(),
                            })
                        });
                audio.track_ptt_retirement(self.rt.spawn(
                    crate::ptt::event_loop::run_selected_desktop_ptt_event_loop(
                        context, retiring, direct,
                    ),
                ));
                return;
            }
            audio.track_ptt_retirement(self.rt.spawn(
                crate::ptt::event_loop::run_desktop_ptt_event_loop(context, retiring),
            ));
            return;
        }
        spawn_service(
            &self.rt,
            tasks,
            crate::ptt::event_loop::run_ptt_event_loop(context),
        );
    }

    fn start_services_tracked(
        &self,
        event_sink: Arc<dyn UxEventSink>,
        event_bus: Arc<dyn RuntimeEventBus>,
        tasks: &mut Vec<JoinHandle<()>>,
        joystick: &mut Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>,
        headless_ptt: Option<(
            crate::application::HeadlessAdmission,
            &mut Option<JoinHandle<bool>>,
        )>,
        enable_voice: bool,
    ) {
        // 1. PTT event loop — take active_tx_tx from Option (panics if called twice)
        let active_tx_tx = self
            .active_tx_tx
            .lock()
            .take()
            .expect("start_services must be called exactly once");
        let session_event_coordinator = Arc::new(SessionEventCoordinator::new(event_sink.clone()));
        // The callback runs inside Core and sometimes under a relay admission
        // guard. Keep configuration reads and mixer work off that call stack.
        let (results, mut received) = mpsc::unbounded_channel();
        let listener = move |fact| {
            let _ = results.send(fact);
        };
        self.rt.block_on(async {
            let mut core = self.core_runtime.write().await;
            core.live_feedback.listen(listener);
            core.set_session_event_coordinator(Some(session_event_coordinator.clone()));
        });
        let gate = headless_ptt.as_ref().map(|(gate, _)| gate.clone());
        let output = self.audio_mixer.clone();
        let samples = self.sfx_bank.clone();
        spawn_service(&self.rt, tasks, async move {
            while let Some(fact) = received.recv().await {
                if gate.as_ref().is_none_or(|gate| gate.allows_work()) {
                    crate::live_feedback::play(&output, &samples, fact);
                }
            }
        });

        // Recognition warnings belong to input services even with no VR worker.
        let admission = headless_ptt.as_ref().map(|(gate, _)| gate.clone());
        let mixer = self.audio_mixer.clone();
        let bank = self.sfx_bank.clone();
        spawn_service(
            &self.rt,
            tasks,
            crate::live_feedback::subscribe(self.feedback_tx.subscribe(), admission, move |id| {
                crate::live_feedback::play_warning(&mixer, &bank, id);
            }),
        );
        let ptt_ctx = crate::ptt::event_loop::PttEventLoopContext {
            ptt_handler: self.ptt_handler.clone(),
            bridge_client: self.bridge_client.clone(),
            audio_capture: self.audio_capture.clone() as Arc<dyn AudioSource>,
            audio_mixer: self.audio_mixer.clone(),
            sfx_bank: self.sfx_bank.clone(),
            event_sink,
            session_event_coordinator,
            world_model: self.world_model.clone(),
            core_runtime: self.core_runtime.clone(),
            active_tx_tx,
            speech_handle: self.speech_handle.clone(),
            session_owner: self.session_owner.clone(),
            overlay_tx: self.overlay_tx.clone(),
            feedback_tx: self.feedback_tx.clone(),
        };
        if let Some((admission, task)) = headless_ptt {
            *task = Some(
                self.rt
                    .spawn(crate::ptt::event_loop::run_headless_ptt_event_loop(
                        ptt_ctx,
                        admission,
                        self.shutdown_tx.subscribe(),
                    )),
            );
        } else if enable_voice {
            self.start_launcher_ptt(ptt_ctx, tasks);
        }

        // 2. Joystick listener
        // Direct voice fixtures drive PTT through synthetic input. Native
        // polling would also make their retirement depend on host gamepads.
        #[cfg(all(test, windows, feature = "audio-hardware"))]
        let synthetic_input = self
            .direct_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.controls.is_some());
        #[cfg(not(all(test, windows, feature = "audio-hardware")))]
        let synthetic_input = false;
        if enable_voice
            && !synthetic_input
            && std::env::var("KIKI_DISABLE_JOYSTICK_LISTENER").is_err()
        {
            let joystick_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
            #[cfg(feature = "gamepad")]
            let thread = crate::ptt::start_source_listener(
                self.ptt_handler.clone(),
                joystick_stop.clone(),
                self.gamepad_source.clone(),
            );
            #[cfg(not(feature = "gamepad"))]
            let thread = crate::ptt::start_joystick_listener(
                self.ptt_handler.clone(),
                joystick_stop.clone(),
            );
            *joystick = Some((joystick_stop, thread));
        } else if enable_voice && !synthetic_input {
            log::info!("KIKI_DISABLE_JOYSTICK_LISTENER set — joystick listener skipped");
        }

        // 3. Background WS connect
        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let direct_selected = self
            .direct_inputs
            .as_ref()
            .is_some_and(|inputs| inputs.selected());
        #[cfg(not(all(any(windows, target_os = "macos"), feature = "audio-hardware")))]
        let direct_selected = false;
        if enable_voice && !direct_selected {
            let bridge_connect = self.bridge_client.clone();
            spawn_service(&self.rt, tasks, async move {
                BridgeClient::connect_in_background(&bridge_connect).await;
            });
        }

        // 4. Periodic speech health check
        {
            let speech = self.speech_handle.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    match tokio::time::timeout(Duration::from_secs(5), speech.health_check()).await
                    {
                        Ok(Ok(BackendHealthStatus::Healthy)) => {}
                        Ok(Ok(BackendHealthStatus::Unavailable { reason })) => {
                            log::warn!("[speech-health] backend unavailable: {reason}");
                        }
                        Ok(Err(e)) => {
                            log::warn!("[speech-health] actor offline: {e}");
                            break;
                        }
                        Err(_) => {
                            log::warn!("[speech-health] health check timed out");
                        }
                    }
                }
            });
        }

        // 5. Spawn event bus consumers
        self.spawn_event_bus_consumers(event_bus, tasks);

        // 6. Aircraft PTT watcher
        spawn_service(
            &self.rt,
            tasks,
            watch_aircraft_ptt(
                self.world_state_tx.subscribe(),
                self.world_model.clone(),
                self.ptt_handler.clone(),
                self.aircraft_ptt_store.clone(),
                self.configuration_owner.clone(),
                self.startup_ptt_revision.lock().take(),
            ),
        );
    }

    fn spawn_event_bus_consumers(
        &self,
        event_bus: Arc<dyn RuntimeEventBus>,
        tasks: &mut Vec<JoinHandle<()>>,
    ) {
        // ── World model ──────────────────────────────────────────────
        {
            let world_tx = self.world_state_tx.clone();
            let mut world_rx = self.world_state_tx.subscribe();
            let world_model = self.world_model.clone();
            let rio_connected = self.rio_connected.clone();
            let audio_capture = self.audio_capture.clone();
            let audio_mixer = self.audio_mixer.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            spawn_service(&self.rt, tasks, async move {
                tokio::select! {
                    _ = watch_world_model(world_model, rio_connected, audio_capture, audio_mixer, world_tx) => {}
                    _ = shutdown_rx.recv() => {}
                }
            });
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match world_rx.recv().await {
                        Ok(state) => bus.on_event(RuntimeEvent::WorldModelChanged(&state)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] world-model consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── Process status ───────────────────────────────────────────
        {
            let (process_tx, mut process_rx) =
                broadcast::channel::<Vec<crate::supervisor::process::ProcessStatus>>(16);
            let process_manager = self.process_manager.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            spawn_service(&self.rt, tasks, async move {
                tokio::select! {
                    _ = watch_process_status(process_manager, process_tx) => {}
                    _ = shutdown_rx.recv() => {}
                }
            });
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match process_rx.recv().await {
                        Ok(status) => bus.on_event(RuntimeEvent::ProcessStatusChanged(&status)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] process-status consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── Audio health ─────────────────────────────────────────────
        {
            let (audio_health_tx, mut audio_health_rx) =
                broadcast::channel::<crate::audio::AudioHealthPayload>(16);
            let audio_capture = self.audio_capture.clone();
            let audio_mixer = self.audio_mixer.clone();
            let ptt_handler = self.ptt_handler.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            spawn_service(&self.rt, tasks, async move {
                tokio::select! {
                    _ = watch_audio_health(audio_capture, audio_mixer, ptt_handler, audio_health_tx) => {}
                    _ = shutdown_rx.recv() => {}
                }
            });
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match audio_health_rx.recv().await {
                        Ok(payload) => bus.on_event(RuntimeEvent::AudioHealth(&payload)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] audio-health consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── Transcript ───────────────────────────────────────────────
        {
            let mut transcript_rx = self.transcript_tx.subscribe();
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match transcript_rx.recv().await {
                        Ok(event) => bus.on_event(RuntimeEvent::TranscriptEvent(&event)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] transcript consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── Agent status ─────────────────────────────────────────────
        {
            let mut rio_status_rx = self.rio_status_tx.subscribe();
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match rio_status_rx.recv().await {
                        Ok(state) => bus.on_event(RuntimeEvent::RioStatus(&state)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] rio-status consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── PTT state ────────────────────────────────────────────────
        {
            let mut ptt_state_rx = self.ptt_handler.subscribe_state();
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match ptt_state_rx.recv().await {
                        Ok(state) => bus.on_event(RuntimeEvent::PttStateChanged(&state)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] ptt-state consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── Connectivity ──────────────────────────────────────────
        {
            let (connectivity_tx, mut connectivity_rx) =
                broadcast::channel::<crate::events::ConnectivitySnapshot>(16);
            let world_model = self.world_model.clone();
            let rio_connected = self.rio_connected.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            spawn_service(&self.rt, tasks, async move {
                tokio::select! {
                    _ = watch_connectivity(world_model, rio_connected, connectivity_tx) => {}
                    _ = shutdown_rx.recv() => {}
                }
            });
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match connectivity_rx.recv().await {
                        Ok(snap) => bus.on_event(RuntimeEvent::ConnectivityChanged(&snap)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] connectivity consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── Comms ─────────────────────────────────────────────────
        {
            let (comms_tx, mut comms_rx) = broadcast::channel::<kiki_api::CommsResponseData>(16);
            let world_model = self.world_model.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            spawn_service(&self.rt, tasks, async move {
                tokio::select! {
                    _ = watch_comms(world_model, comms_tx) => {}
                    _ = shutdown_rx.recv() => {}
                }
            });
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match comms_rx.recv().await {
                        Ok(data) => bus.on_event(RuntimeEvent::CommsChanged(&data)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] comms consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }

        // ── Flight context ────────────────────────────────────────
        {
            let (flight_tx, mut flight_rx) =
                broadcast::channel::<crate::events::FlightContextSnapshot>(16);
            let world_model = self.world_model.clone();
            let mut shutdown_rx = self.shutdown_tx.subscribe();
            spawn_service(&self.rt, tasks, async move {
                tokio::select! {
                    _ = watch_flight_context(world_model, flight_tx) => {}
                    _ = shutdown_rx.recv() => {}
                }
            });
            let bus = event_bus.clone();
            spawn_service(&self.rt, tasks, async move {
                loop {
                    match flight_rx.recv().await {
                        Ok(snap) => bus.on_event(RuntimeEvent::FlightContextChanged(&snap)),
                        Err(broadcast::error::RecvError::Lagged(n)) => {
                            log::warn!("[event-bus] flight-context consumer lagged {n} messages");
                        }
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            });
        }
    }

    /// Sends the shutdown signal to all subsystems.
    pub fn shutdown(&self) {
        let _ = self.shutdown_tx.send(());
        // Clean up the IPC token file so stale tokens are not left on disk.
        // Use the path captured at bootstrap rather than re-resolving AppPaths.
        if let Some(data_dir) = &self.ipc_token_dir {
            if let Err(e) = kiki_core::ipc_token::remove_token_file(data_dir) {
                log::warn!("Failed to remove IPC token file: {}", e);
            }
        }
    }
}

async fn run_fallback_requests(
    requests: mpsc::Receiver<FallbackRequest>,
    sender: RioAudioSender,
    headless: bool,
) {
    run_fallback_requests_gated(requests, sender, headless, None).await;
}

pub(crate) async fn run_fallback_requests_gated(
    mut requests: mpsc::Receiver<FallbackRequest>,
    sender: RioAudioSender,
    headless: bool,
    redirect: Option<mpsc::Sender<FallbackRequest>>,
) {
    if let Some(redirect) = redirect {
        while let Some(request) = requests.recv().await {
            let _ = redirect.try_send(request);
        }
        return;
    }
    if headless {
        return run_tracked_fallback_requests(requests, |request| {
            let sender = &sender;
            async move {
                sender
                    .send_tracked(request.audio_samples, &request.context)
                    .await
            }
        })
        .await;
    }
    while let Some(request) = requests.recv().await {
        if let Err(error) =
            sender.send_audio_for_recognition(request.audio_samples, request.context)
        {
            log::warn!("[speech] fallback send failed: {error}");
        }
    }
}

async fn run_tracked_fallback_requests<F>(
    requests: mpsc::Receiver<FallbackRequest>,
    send: impl Fn(FallbackRequest) -> F,
) where
    F: std::future::Future<Output = Result<(), crate::RuntimeError>>,
{
    use futures_util::{stream, StreamExt};

    let limit = requests.max_capacity();
    // Keep all sends as futures of this service. Its cancellation drops
    // the receiver and every in-flight socket, without detaching children.
    stream::unfold(requests, |mut requests| async {
        requests.recv().await.map(|request| (request, requests))
    })
    .for_each_concurrent(limit, |request| {
        let send = send(request);
        async move {
            match tokio::time::timeout(TRACKED_SEND_TIMEOUT, send).await {
                Ok(Ok(())) => {}
                Ok(Err(error)) => log::warn!("[speech] fallback send failed: {error}"),
                Err(_) => log::warn!("[speech] fallback send exceeded its time budget"),
            }
        }
    })
    .await;
}

fn spawn_service(
    rt: &tokio::runtime::Handle,
    tasks: &mut Vec<JoinHandle<()>>,
    future: impl std::future::Future<Output = ()> + Send + 'static,
) {
    tasks.push(rt.spawn(future));
}

#[cfg(all(test, windows))]
pub(crate) use tests::{event_bus_test_wiring, wired_vr_retirement_fixture};

fn find_workspace_root(start: &Path) -> Option<&Path> {
    start
        .ancestors()
        .find(|dir| dir.join("Cargo.toml").is_file() && dir.join("kiki-rio/go.mod").is_file())
}

#[cfg(test)]
mod tests {
    use super::test_stage_metadata::{
        CRITICAL_OPERATION_ORDER, NEW_STAGE_SEQUENCE, STAGE_OWNER_BOUNDARY,
    };
    use super::*;
    use crate::ptt::PttTxSlot;
    use kiki_speech::{
        AudioChunk, RecognitionOutcome, RecognizerBackend, SessionConfig, SessionHandle,
        SpeechError,
    };
    use std::sync::mpsc as std_mpsc;
    use std::sync::Mutex as StdMutex;

    #[test]
    fn startup_restore_and_settings_save_share_revision_admission() {
        use crate::configuration::{
            ConfigurationApplication as A, ConfigurationDocument as D, ConfigurationResource as R,
            ConfigurationUpdate,
        };

        let rt = test_runtime();
        let wiring = event_bus_test_wiring(&rt);
        let owner = wiring.configuration_owner.clone();
        let ptt = wiring.ptt_handler.clone();
        let initial = owner.read(R::RuntimeSettings).unwrap();
        let D::RuntimeSettings(mut settings) = initial.document else {
            panic!("expected runtime settings");
        };
        settings.ptt.bindings.insert(
            PttTxSlot::TX1,
            crate::settings::PttBindingConfig {
                device_uuid: None,
                device_name: "HOTAS".into(),
                button_code: 1,
                display_name: "PTT".into(),
            },
        );
        let seed = owner.update(ConfigurationUpdate {
            resource: R::RuntimeSettings,
            expected_revision: initial.revision,
            document: D::RuntimeSettings(settings.clone()),
        });
        let seed_revision = seed.revision.unwrap();

        let (restore_entered_tx, restore_entered_rx) = std_mpsc::channel();
        let (release_restore_tx, release_restore_rx) = std_mpsc::channel();
        let release_restore_rx = StdMutex::new(release_restore_rx);
        let mixer = wiring.audio_mixer.clone();
        let world = wiring.world_model.clone();
        let applied_ptt = ptt.clone();
        owner.set_application_handler(Arc::new(move |resource, document, keys| {
            if keys.iter().any(|key| key == "ptt.bindings") {
                restore_entered_tx.send(()).unwrap();
                release_restore_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .unwrap();
            }
            apply_configuration(&applied_ptt, &mixer, &world, resource, document, keys)
        }));
        let changed = settings.ptt.bindings.get_mut(&PttTxSlot::TX1).unwrap();
        changed.button_code = 2;
        settings.audio.rio_volume = 0.25;
        let update = ConfigurationUpdate {
            resource: R::RuntimeSettings,
            expected_revision: seed_revision.clone(),
            document: D::RuntimeSettings(settings),
        };
        let committed = std::thread::scope(|scope| {
            let restoring = scope.spawn(move || wiring.restore_settings());
            restore_entered_rx
                .recv_timeout(Duration::from_secs(5))
                .unwrap();
            let (admission_tx, admission_rx) = std_mpsc::channel();
            let owner = &owner;
            let update = &update;
            let saving = scope.spawn(move || {
                admission_tx.send(owner.admission_is_locked()).unwrap();
                owner.update(update.clone())
            });
            let admission_held = admission_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            let during_restore = owner.read(R::RuntimeSettings).unwrap();
            release_restore_tx.send(()).unwrap();
            restoring.join().unwrap();
            assert!(admission_held);
            assert_eq!(during_restore.revision, seed_revision);
            saving.join().unwrap()
        });
        assert_eq!(committed.status, "committed");
        assert_eq!(committed.application, A::Applied);
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            2
        );

        let before_conflict = owner.observe().0.revision;
        let rejected = owner.update(update);
        assert_eq!(rejected.status, "rejected");
        assert_eq!(rejected.error.unwrap().code, "stale_revision");
        assert_eq!(owner.observe().0.revision, before_conflict);
        assert_eq!(
            owner.read(R::RuntimeSettings).unwrap().revision,
            committed.revision.unwrap()
        );
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            2
        );
    }

    #[test]
    fn startup_restore_reports_busy_bindings_and_can_retry_current_revision() {
        use crate::configuration::{
            ConfigurationApplication as A, ConfigurationDocument as D, ConfigurationResource as R,
            ConfigurationUpdate,
        };

        let rt = test_runtime();
        let mut wiring = event_bus_test_wiring(&rt);
        let root = crate::configuration::test_fixture::storage_test_directory();
        wiring.configuration_owner =
            Arc::new(crate::configuration::ConfigurationOwner::open(root.path()).unwrap());
        let owner = &wiring.configuration_owner;
        let initial = owner.read(R::RuntimeSettings).unwrap();
        let D::RuntimeSettings(mut settings) = initial.document else {
            panic!("expected runtime settings");
        };
        settings.ptt.bindings.insert(
            PttTxSlot::TX1,
            crate::settings::PttBindingConfig {
                device_uuid: None,
                device_name: "HOTAS".into(),
                button_code: 4,
                display_name: "PTT".into(),
            },
        );
        let document = D::RuntimeSettings(settings);
        let saved = owner.update(ConfigurationUpdate {
            resource: R::RuntimeSettings,
            expected_revision: initial.revision,
            document: document.clone(),
        });
        assert_eq!(saved.application, A::RestartRequired);

        let mixer = wiring.audio_mixer.clone();
        let world = wiring.world_model.clone();
        let ptt = wiring.ptt_handler.clone();
        owner.set_application_handler(Arc::new(move |resource, document, keys| {
            apply_configuration(&ptt, &mixer, &world, resource, document, keys)
        }));

        let busy = wiring.world_model.try_write().unwrap();
        wiring.restore_settings();
        let restored = owner.application_state().pop().unwrap();
        assert_eq!(restored.status, "committed");
        assert_eq!(restored.revision, saved.revision);
        assert_eq!(restored.application, A::ApplyFailed);
        assert!(restored
            .fields
            .iter()
            .any(|field| field.key == "ptt.bindings" && field.application == A::ApplyFailed));
        assert!(restored
            .fields
            .iter()
            .any(|field| field.key == "audio.rio_volume" && field.application == A::Applied));
        assert!(wiring.ptt_handler.get_bindings().is_empty());
        drop(busy);

        let retried = owner.update(ConfigurationUpdate {
            resource: R::RuntimeSettings,
            expected_revision: restored.revision.unwrap(),
            document,
        });
        assert_eq!(retried.application, A::Applied);
        assert_eq!(
            wiring
                .ptt_handler
                .get_binding(PttTxSlot::TX1)
                .unwrap()
                .button
                .button_code,
            4
        );

        let before_failed_read = owner.observe().0.revision;
        std::fs::write(root.path().join("config/settings.json"), b"{").unwrap();
        wiring.restore_settings();
        assert_eq!(owner.observe().0.revision, before_failed_read);
        assert_eq!(owner.application_state()[0].revision, retried.revision);
        assert_eq!(
            wiring
                .ptt_handler
                .get_binding(PttTxSlot::TX1)
                .unwrap()
                .button
                .button_code,
            4
        );
    }

    fn save_startup_aircraft_fixture(
        wiring: &RuntimeWiring,
        display_name: String,
    ) -> (
        Box<crate::settings::Settings>,
        crate::configuration::ConfigurationCommit,
    ) {
        use crate::configuration::{
            ConfigurationDocument as D, ConfigurationResource as R, ConfigurationUpdate,
        };

        let owner = &wiring.configuration_owner;
        let ptt = wiring.ptt_handler.clone();
        let mixer = wiring.audio_mixer.clone();
        let world = wiring.world_model.clone();
        world.try_write().unwrap().aircraft_definition =
            Some(kiki_core::aircraft::AircraftDefinition::load_by_id("F-14").unwrap());
        let applied_ptt = ptt.clone();
        owner.set_application_handler(Arc::new(move |resource, document, keys| {
            apply_configuration(&applied_ptt, &mixer, &world, resource, document, keys)
        }));

        let initial = owner.read(R::RuntimeSettings).unwrap();
        let D::RuntimeSettings(mut settings) = initial.document else {
            panic!("expected runtime settings");
        };
        settings.ptt.bindings.insert(
            PttTxSlot::TX1,
            crate::settings::PttBindingConfig {
                device_uuid: None,
                device_name: "HOTAS".into(),
                button_code: 6,
                display_name,
            },
        );
        let global = owner.update(ConfigurationUpdate {
            resource: R::RuntimeSettings,
            expected_revision: initial.revision,
            document: D::RuntimeSettings(settings.clone()),
        });
        (settings, global)
    }

    #[test]
    fn startup_watcher_retries_only_the_pending_startup_revision() {
        use crate::configuration::{
            ConfigurationApplication as A, ConfigurationDocument as D, ConfigurationResource as R,
            ConfigurationUpdate,
        };

        for (supersede, retire) in [(false, false), (true, false), (false, true)] {
            let rt = test_runtime();
            let wiring = event_bus_test_wiring(&rt);
            let owner = &wiring.configuration_owner;
            let (mut settings, global) = save_startup_aircraft_fixture(&wiring, "PTT".into());
            let mut busy = wiring.world_model.try_write().unwrap();
            busy.aircraft_definition = None;
            wiring.restore_settings();
            let startup_revision = wiring.startup_ptt_revision.lock().take().unwrap();
            assert_eq!(global.revision.as_deref(), Some(startup_revision.as_str()));
            assert!(wiring.ptt_handler.get_bindings().is_empty());

            let expected_revision = if supersede {
                settings
                    .ptt
                    .bindings
                    .get_mut(&PttTxSlot::TX1)
                    .unwrap()
                    .button_code = 7;
                let changed = owner.update(ConfigurationUpdate {
                    resource: R::RuntimeSettings,
                    expected_revision: startup_revision.clone(),
                    document: D::RuntimeSettings(settings),
                });
                assert_eq!(changed.status, "committed");
                assert_eq!(changed.application, A::ApplyFailed);
                changed.revision.unwrap()
            } else {
                startup_revision.clone()
            };
            if retire {
                owner.clear_application_handler();
            }

            let (before, mut changes) = owner.observe();
            rt.block_on(async {
                let watcher = watch_aircraft_ptt(
                    wiring.world_state_tx.subscribe(),
                    wiring.world_model.clone(),
                    wiring.ptt_handler.clone(),
                    wiring.aircraft_ptt_store.clone(),
                    owner.clone(),
                    Some(startup_revision),
                );
                tokio::pin!(watcher);
                assert!(futures_util::poll!(watcher.as_mut()).is_pending());
                drop(busy);
                // The watcher gets no broadcast. Its second poll must finish the
                // one startup attempt and then wait for normal context changes.
                assert!(futures_util::poll!(watcher.as_mut()).is_pending());
            });

            let projection = owner.observe().0;
            let outcome = &projection.applications[0];
            assert_eq!(
                outcome.revision.as_deref(),
                Some(expected_revision.as_str())
            );
            assert_eq!(outcome.status, "committed");
            if supersede || retire {
                assert_eq!(projection.revision, before.revision);
                assert!(changes.try_recv().is_err());
                assert!(wiring.ptt_handler.get_bindings().is_empty());
            } else {
                assert_eq!(projection.revision, before.revision + 1);
                assert_eq!(changes.try_recv().unwrap().revision, projection.revision);
                assert_eq!(outcome.application, A::Applied);
                assert!(outcome.fields.iter().any(|field| {
                    field.key == "ptt.bindings"
                        && field.applied_revision.as_deref() == Some(expected_revision.as_str())
                }));
                assert_eq!(
                    wiring
                        .ptt_handler
                        .get_binding(PttTxSlot::TX1)
                        .unwrap()
                        .button
                        .button_code,
                    6,
                );
            }
        }
    }

    #[test]
    fn startup_watcher_applies_global_bindings_after_early_aircraft_withdrawal() {
        use crate::configuration::ConfigurationApplication as A;

        let rt = test_runtime();
        let wiring = event_bus_test_wiring(&rt);
        let owner = &wiring.configuration_owner;
        let (_, saved) = save_startup_aircraft_fixture(&wiring, "PTT".into());
        wiring.restore_settings();
        let before = owner.observe().0;
        assert!(before.applications[0]
            .fields
            .iter()
            .any(|field| { field.key == "ptt.bindings" && field.application == A::NotApplicable }));
        assert!(wiring.ptt_handler.get_bindings().is_empty());

        wiring.world_model.try_write().unwrap().aircraft_definition = None;
        rt.block_on(async {
            let watcher = watch_aircraft_ptt(
                wiring.world_state_tx.subscribe(),
                wiring.world_model.clone(),
                wiring.ptt_handler.clone(),
                wiring.aircraft_ptt_store.clone(),
                owner.clone(),
                wiring.startup_ptt_revision.lock().take(),
            );
            tokio::pin!(watcher);
            assert!(futures_util::poll!(watcher.as_mut()).is_pending());
        });

        let live = wiring
            .ptt_handler
            .get_binding(PttTxSlot::TX1)
            .expect("global PTT binding after aircraft withdrawal");
        assert_eq!(live.button.button_code, 6);
        let after = owner.observe().0;
        assert_eq!(after.revision, before.revision + 1);
        assert_eq!(after.applications[0].revision, saved.revision);
        assert_eq!(after.applications[0].application, A::Applied);
    }

    #[test]
    fn startup_watcher_applies_first_aircraft_before_a_queued_writer() {
        use crate::configuration::{
            ConfigurationApplication as A, ConfigurationDocument as D, ConfigurationResource as R,
            ConfigurationUpdate,
        };

        for (saved, rejected, empty, deferred_restore) in [
            (true, false, false, false),
            (true, false, false, true),
            (false, false, false, false),
            (false, true, false, true),
            (false, false, true, true),
        ] {
            let rt = test_runtime();
            let wiring = event_bus_test_wiring(&rt);
            let owner = &wiring.configuration_owner;
            let label = if rejected {
                "x".repeat(257)
            } else {
                "PTT".into()
            };
            let (mut settings, global) = save_startup_aircraft_fixture(&wiring, label);
            let resource = R::AircraftBindings {
                resource_key: "F-14".into(),
            };
            let global_binding = settings.ptt.bindings[&PttTxSlot::TX1].clone();
            if saved {
                let mut tx1 = global_binding.clone();
                tx1.button_code = 9;
                let mut tx2 = global_binding.clone();
                tx2.button_code = 10;
                let snapshot = owner.read(resource.clone()).unwrap();
                let seeded = owner.update(ConfigurationUpdate {
                    resource: resource.clone(),
                    expected_revision: snapshot.revision,
                    document: D::AircraftBindings(
                        [(PttTxSlot::TX1, tx1), (PttTxSlot::TX2, tx2)].into(),
                    ),
                });
                assert_eq!(seeded.application, A::Applied);
            }
            if empty {
                settings.ptt.bindings.clear();
                let cleared = owner.update(ConfigurationUpdate {
                    resource: R::RuntimeSettings,
                    expected_revision: global.revision.unwrap(),
                    document: D::RuntimeSettings(settings),
                });
                assert_eq!(cleared.status, "committed");
            }
            if !deferred_restore {
                let aircraft = wiring
                    .world_model
                    .try_write()
                    .unwrap()
                    .aircraft_definition
                    .take();
                wiring.restore_settings();
                wiring.world_model.try_write().unwrap().aircraft_definition = aircraft;
            }
            wiring
                .ptt_handler
                .replace_all_bindings(ptt_config_to_bindings(
                    &[(PttTxSlot::TX3, global_binding)].into(),
                ));

            let busy = wiring.world_model.try_write().unwrap();
            if deferred_restore {
                wiring.restore_settings();
            }
            let pending = wiring.startup_ptt_revision.lock().take();
            assert_eq!(pending.is_some(), deferred_restore);
            let before = owner.read(resource.clone()).unwrap();
            let (projection, mut changes) = owner.observe();

            rt.block_on(async {
                let watcher = watch_aircraft_ptt(
                    wiring.world_state_tx.subscribe(),
                    wiring.world_model.clone(),
                    wiring.ptt_handler.clone(),
                    wiring.aircraft_ptt_store.clone(),
                    owner.clone(),
                    pending,
                );
                tokio::pin!(watcher);
                if !deferred_restore {
                    wiring
                        .world_state_tx
                        .send(unified_state_with_revision(1))
                        .unwrap();
                }
                assert!(futures_util::poll!(watcher.as_mut()).is_pending());
                let writer = wiring.world_model.write();
                tokio::pin!(writer);
                assert!(futures_util::poll!(writer.as_mut()).is_pending());
                drop(busy);
                // The queued writer makes another try_read fail until it gets
                // its turn. Startup must finish using the watcher's read guard.
                assert!(futures_util::poll!(watcher.as_mut()).is_pending());

                let bindings = wiring.ptt_handler.get_bindings();
                assert_eq!(
                    bindings.get(&PttTxSlot::TX1).map(|b| b.button.button_code),
                    if empty {
                        None
                    } else if saved {
                        Some(9)
                    } else {
                        Some(6)
                    },
                );
                assert_eq!(
                    bindings.len(),
                    if empty {
                        0
                    } else if saved {
                        2
                    } else {
                        1
                    }
                );
                assert!(!bindings.contains_key(&PttTxSlot::TX3));
                assert!(futures_util::poll!(writer.as_mut()).is_ready());
            });

            let current = owner.read(resource.clone()).unwrap();
            assert_eq!(current.defaults, rejected);
            if saved || rejected {
                assert_eq!(current.revision, before.revision);
            }
            if rejected {
                assert_eq!(owner.observe().0.revision, projection.revision);
            } else {
                let change = changes.try_recv().unwrap();
                assert_eq!(change.revision, projection.revision + 1);
                let result = change
                    .applications
                    .iter()
                    .find(|app| app.resource == resource)
                    .unwrap();
                assert_eq!(result.status, "committed");
                assert_eq!(result.application, A::Applied);
                assert_eq!(result.revision.as_deref(), Some(current.revision.as_str()));
            }
            assert!(changes.try_recv().is_err());
        }
    }

    #[test]
    fn startup_aircraft_seeds_from_current_global_settings() {
        use crate::configuration::{
            ConfigurationApplication as A, ConfigurationDocument as D, ConfigurationResource as R,
            ConfigurationUpdate,
        };

        let rt = test_runtime();
        let wiring = event_bus_test_wiring(&rt);
        let owner = &wiring.configuration_owner;
        let ptt = &wiring.ptt_handler;
        let (mut settings, global) = save_startup_aircraft_fixture(&wiring, "PTT".into());
        assert_eq!(global.status, "committed");
        wiring.restore_settings();
        assert!(ptt.get_bindings().is_empty());

        let aircraft_resource = R::AircraftBindings {
            resource_key: "F-14".into(),
        };
        assert!(owner.read(aircraft_resource.clone()).unwrap().defaults);
        let activation = owner
            .activate_startup_aircraft_ptt(
                "F-14",
                &startup_ptt_application(wiring.ptt_handler.clone()),
            )
            .unwrap();
        assert_eq!(activation.application, A::Applied);
        let aircraft = owner.read(aircraft_resource.clone()).unwrap();
        assert!(!aircraft.defaults);
        assert_eq!(
            activation.revision.as_deref(),
            Some(aircraft.revision.as_str())
        );
        let D::AircraftBindings(bindings) = aircraft.document else {
            panic!("expected aircraft bindings");
        };
        assert_eq!(bindings[&PttTxSlot::TX1].button_code, 6);
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            6
        );

        settings
            .ptt
            .bindings
            .get_mut(&PttTxSlot::TX1)
            .unwrap()
            .button_code = 7;
        let edited_global = owner.update(ConfigurationUpdate {
            resource: R::RuntimeSettings,
            expected_revision: global.revision.unwrap(),
            document: D::RuntimeSettings(settings),
        });
        assert_eq!(edited_global.status, "committed");
        let activation = owner
            .activate_startup_aircraft_ptt(
                "F-14",
                &startup_ptt_application(wiring.ptt_handler.clone()),
            )
            .unwrap();
        assert_eq!(activation.revision, Some(aircraft.revision));
        assert_eq!(
            ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
            6
        );
    }

    #[test]
    fn startup_aircraft_rejected_seed_retains_usable_global_bindings() {
        use crate::configuration::{
            ConfigurationDocument as D, ConfigurationResource as R, ConfigurationUpdate,
        };

        let rt = test_runtime();
        let wiring = event_bus_test_wiring(&rt);
        let owner = &wiring.configuration_owner;
        let ptt = &wiring.ptt_handler;
        let display_name = "x".repeat(257);
        let (mut settings, global) = save_startup_aircraft_fixture(&wiring, display_name.clone());
        assert_eq!(global.status, "committed");
        wiring.restore_settings();

        let aircraft = R::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let failure = owner
            .activate_startup_aircraft_ptt(
                "F-14",
                &startup_ptt_application(wiring.ptt_handler.clone()),
            )
            .unwrap_err();
        assert_eq!(failure.code, "invalid_request");
        assert!(owner.read(aircraft.clone()).unwrap().defaults);
        assert!(!owner
            .application_state()
            .iter()
            .any(|entry| entry.resource == aircraft));
        let binding = ptt
            .get_binding(PttTxSlot::TX1)
            .expect("temporary global binding");
        assert_eq!(binding.display_name, display_name);
        assert_eq!(binding.button.button_code, 6);

        ptt.simulate_press(PttTxSlot::TX1).unwrap();
        settings
            .ptt
            .bindings
            .get_mut(&PttTxSlot::TX1)
            .unwrap()
            .button_code = 7;
        let changed = owner.update(ConfigurationUpdate {
            resource: R::RuntimeSettings,
            expected_revision: global.revision.unwrap(),
            document: D::RuntimeSettings(settings),
        });
        assert_eq!(changed.status, "committed");
        let failure = owner
            .activate_startup_aircraft_ptt(
                "F-14",
                &startup_ptt_application(wiring.ptt_handler.clone()),
            )
            .unwrap_err();
        assert_eq!(failure.code, "invalid_request");
        let during_transmission = ptt.get_binding(PttTxSlot::TX1).unwrap();
        assert_eq!(during_transmission.button, binding.button);
        assert_eq!(during_transmission.display_name, binding.display_name);
    }

    #[cfg(unix)]
    #[test]
    fn startup_aircraft_write_failure_retains_usable_global_bindings() {
        use crate::configuration::{ConfigurationApplication as A, ConfigurationResource as R};
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let root = tempfile::tempdir().unwrap();
        // Root can create a seed in a read-only directory.
        if root.path().metadata().unwrap().uid() == 0 {
            return;
        }

        let rt = test_runtime();
        let mut wiring = event_bus_test_wiring(&rt);
        wiring.configuration_owner =
            Arc::new(crate::configuration::ConfigurationOwner::open(root.path()).unwrap());
        let owner = &wiring.configuration_owner;
        let ptt = &wiring.ptt_handler;
        let (_, global) = save_startup_aircraft_fixture(&wiring, "PTT".into());
        assert_eq!(global.status, "committed");
        wiring.restore_settings();
        assert!(ptt.get_bindings().is_empty());

        let resource = R::AircraftBindings {
            resource_key: "F-14".into(),
        };
        let aircraft_dir = root.path().join("aircraft/F-14");
        std::fs::create_dir_all(&aircraft_dir).unwrap();
        std::fs::set_permissions(&aircraft_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let absent = owner.read(resource.clone()).unwrap();
        assert!(absent.defaults);
        let before_projection = owner.observe().0.revision;
        let failed = owner.activate_startup_aircraft_ptt(
            "F-14",
            &startup_ptt_application(wiring.ptt_handler.clone()),
        );
        std::fs::set_permissions(&aircraft_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

        assert_eq!(failed.unwrap_err().code, "persistence_failed");
        let still_absent = owner.read(resource.clone()).unwrap();
        assert!(still_absent.defaults);
        assert_eq!(still_absent.revision, absent.revision);
        assert_eq!(owner.observe().0.revision, before_projection);
        let binding = ptt
            .get_binding(PttTxSlot::TX1)
            .expect("temporary global binding");
        assert_eq!(binding.button.button_code, 6);

        let committed = owner
            .activate_startup_aircraft_ptt(
                "F-14",
                &startup_ptt_application(wiring.ptt_handler.clone()),
            )
            .unwrap();
        assert_eq!(committed.status, "committed");
        assert_eq!(committed.application, A::Applied);
        assert!(!owner.read(resource).unwrap().defaults);
    }

    #[test]
    fn configuration_binding_edits_do_not_replay_failed_fields() {
        use crate::configuration::{
            ConfigurationApplication as A, ConfigurationDocument as D, ConfigurationOwner,
            ConfigurationResource as R, ConfigurationUpdate,
        };
        for aircraft in [false, true] {
            let owner = ConfigurationOwner::fixture();
            let ptt = Arc::new(PttHandler::new());
            #[cfg(feature = "audio-hardware")]
            let (mixer, _) = AudioMixer::new_test(48_000);
            #[cfg(not(feature = "audio-hardware"))]
            let mixer = AudioMixer::new_test(48_000);
            let mixer = Mutex::new(mixer);
            let mut model = WorldModel::default();
            if aircraft {
                model.aircraft_definition =
                    Some(kiki_core::aircraft::AircraftDefinition::load_by_id("F-14").unwrap());
            }
            let world = Arc::new(RwLock::new(model));
            let applied_world = world.clone();
            let applied = ptt.clone();
            owner.set_application_handler(Arc::new(move |resource, document, keys| {
                apply_configuration(&applied, &mixer, &applied_world, resource, document, keys)
            }));
            let resource = if aircraft {
                R::AircraftBindings {
                    resource_key: "F-14".into(),
                }
            } else {
                R::RuntimeSettings
            };
            let prefix = if aircraft { "bindings" } else { "ptt.bindings" };
            let initial = owner.read(resource.clone()).unwrap();
            let mut document = initial.document;
            fn bindings(
                document: &mut D,
            ) -> &mut std::collections::HashMap<PttTxSlot, crate::settings::PttBindingConfig>
            {
                match document {
                    D::RuntimeSettings(settings) => &mut settings.ptt.bindings,
                    D::AircraftBindings(bindings) => bindings,
                    _ => unreachable!(),
                }
            }
            let binding = |button_code| crate::settings::PttBindingConfig {
                device_uuid: None,
                device_name: "HOTAS".into(),
                button_code,
                display_name: "PTT".into(),
            };
            bindings(&mut document).insert(PttTxSlot::TX1, binding(1));
            bindings(&mut document).insert(PttTxSlot::TX2, binding(2));
            let save = |revision: String, document: D| {
                owner.update(ConfigurationUpdate {
                    resource: resource.clone(),
                    expected_revision: revision,
                    document,
                })
            };
            let seed = save(initial.revision, document.clone());
            assert_eq!(seed.application, A::Applied);
            ptt.simulate_press(PttTxSlot::TX1).unwrap();
            bindings(&mut document)
                .get_mut(&PttTxSlot::TX1)
                .unwrap()
                .button_code = 11;
            let failed = save(seed.revision.unwrap(), document.clone());
            assert_eq!(failed.application, A::ApplyFailed);
            let mut persisted = owner.read(resource.clone()).unwrap().document;
            assert_eq!(bindings(&mut persisted)[&PttTxSlot::TX1].button_code, 11);
            ptt.simulate_release(PttTxSlot::TX1);
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
                1
            );
            bindings(&mut document)
                .get_mut(&PttTxSlot::TX2)
                .unwrap()
                .button_code = 22;
            let other_slot = save(failed.revision.unwrap(), document.clone());
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
                1
            );
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX2).unwrap().button.button_code,
                22
            );
            assert!(other_slot
                .fields
                .iter()
                .any(|f| f.key == format!("{prefix}.TX1.button_code")
                    && f.application == A::ApplyFailed));
            bindings(&mut document)
                .get_mut(&PttTxSlot::TX1)
                .unwrap()
                .display_name = "New label".into();
            let same_slot = save(other_slot.revision.unwrap(), document.clone());
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
                1
            );
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX1).unwrap().display_name,
                "New label"
            );
            assert_eq!(same_slot.application, A::ApplyFailed);
            let retry = save(same_slot.revision.unwrap(), document.clone());
            assert_eq!(retry.application, A::Applied);
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
                11
            );
            if aircraft {
                world
                    .try_write()
                    .unwrap()
                    .aircraft_definition
                    .as_mut()
                    .unwrap()
                    .id = "F-16".into();
                bindings(&mut document)
                    .get_mut(&PttTxSlot::TX1)
                    .unwrap()
                    .display_name = "Other context".into();
                let other_save = save(retry.revision.clone().unwrap(), document.clone());
                assert_eq!(other_save.status, "committed");
                assert!(other_save
                    .fields
                    .iter()
                    .any(|field| field.key == "bindings.TX1.display_name"
                        && field.application == A::NotApplicable));
                assert_eq!(
                    ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
                    11
                );
                assert_eq!(
                    ptt.get_binding(PttTxSlot::TX1).unwrap().display_name,
                    "New label"
                );
                world
                    .try_write()
                    .unwrap()
                    .aircraft_definition
                    .as_mut()
                    .unwrap()
                    .id = "F-14".into();
            }
            bindings(&mut document).remove(&PttTxSlot::TX2);
            bindings(&mut document).insert(PttTxSlot::TX3, binding(3));
            let slots = save(
                owner.read(resource.clone()).unwrap().revision,
                document.clone(),
            );
            assert_eq!(slots.application, A::Applied);
            assert!(ptt.get_binding(PttTxSlot::TX2).is_none());
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX3).unwrap().button.button_code,
                3
            );
            ptt.simulate_press(PttTxSlot::TX1).unwrap();
            bindings(&mut document)
                .get_mut(&PttTxSlot::TX1)
                .unwrap()
                .button_code = 111;
            let failed = save(slots.revision.unwrap(), document);
            assert_eq!(failed.application, A::ApplyFailed);
            ptt.simulate_release(PttTxSlot::TX1);
            let activated = owner.activate_ptt(resource.clone()).unwrap();
            assert_eq!(activated.application, A::Applied);
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX1).unwrap().button.button_code,
                111
            );
            assert!(activated
                .fields
                .iter()
                .all(|f| f.application == A::Applied && f.applied_revision == failed.revision));
            ptt.simulate_press(PttTxSlot::TX1).unwrap();
            let mut document = owner.read(resource.clone()).unwrap().document;
            bindings(&mut document).remove(&PttTxSlot::TX3);
            bindings(&mut document).insert(PttTxSlot::TX4, binding(4));
            let failed_slots = save(activated.revision.unwrap(), document.clone());
            assert_eq!(failed_slots.application, A::ApplyFailed);
            ptt.simulate_release(PttTxSlot::TX1);
            bindings(&mut document).insert(PttTxSlot::TX2, binding(222));
            let unrelated = save(failed_slots.revision.unwrap(), document.clone());
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX2).unwrap().button.button_code,
                222
            );
            assert!(ptt.get_binding(PttTxSlot::TX3).is_some());
            assert!(ptt.get_binding(PttTxSlot::TX4).is_none());
            bindings(&mut document)
                .get_mut(&PttTxSlot::TX4)
                .unwrap()
                .display_name = "Still pending".into();
            let absent_leaf = save(unrelated.revision.unwrap(), document.clone());
            assert_eq!(absent_leaf.application, A::ApplyFailed);
            assert!(ptt.get_binding(PttTxSlot::TX4).is_none());
            let retried_slots = save(absent_leaf.revision.unwrap(), document);
            assert_eq!(retried_slots.application, A::Applied);
            assert!(ptt.get_binding(PttTxSlot::TX3).is_none());
            assert_eq!(
                ptt.get_binding(PttTxSlot::TX4).unwrap().button.button_code,
                4
            );
        }
    }

    /// Helper: build a tokio runtime for tests.
    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to build tokio runtime for test")
    }

    fn unified_state_with_revision(revision: u64) -> kiki_api::UnifiedStateResponse {
        let mut world_model = WorldModel::default();
        world_model.revision = revision;
        kiki_api::build_unified_state_typed(&world_model, false, None)
    }

    const TEST_WORLD_STATE_CAPACITY: usize = 16;
    const FORCED_LAG_BURST_LEN: usize = TEST_WORLD_STATE_CAPACITY + 1;
    const _: () = assert!(
        FORCED_LAG_BURST_LEN > TEST_WORLD_STATE_CAPACITY,
        "forced burst must exceed world_state_tx capacity to trigger Lagged"
    );

    struct StubRecognizerBackend;

    #[async_trait::async_trait]
    impl RecognizerBackend for StubRecognizerBackend {
        async fn start_session(
            &self,
            _config: SessionConfig,
        ) -> Result<SessionHandle, SpeechError> {
            Ok(SessionHandle::new(1))
        }

        fn push_audio(
            &self,
            _session: &SessionHandle,
            _chunk: &AudioChunk,
        ) -> Result<(), SpeechError> {
            Ok(())
        }

        async fn swap_grammar(
            &self,
            _session: &SessionHandle,
            _grammar_json: &str,
        ) -> Result<(), SpeechError> {
            Ok(())
        }

        async fn partial_result(&self, _session: &SessionHandle) -> Result<String, SpeechError> {
            Ok(String::new())
        }

        async fn end_session(
            &self,
            _session: SessionHandle,
        ) -> Result<RecognitionOutcome, SpeechError> {
            Ok(RecognitionOutcome::Unknown {
                raw_text: String::new(),
            })
        }
    }

    fn test_speech_handles() -> (Arc<SpeechHandle>, Arc<IntentCatalog>, Arc<GrammarManager>) {
        let catalog = Arc::new(
            IntentCatalog::load_default()
                .expect("IntentCatalog::load_default should load from repo contracts"),
        );
        let grammar_manager = Arc::new(GrammarManager::new(catalog.clone()));
        let (fallback_tx, _fallback_rx) = mpsc::channel::<FallbackRequest>(8);
        let orchestrator = RecognitionOrchestrator::new(
            catalog.clone(),
            Box::new(StubRecognizerBackend),
            fallback_tx,
            grammar_manager.clone(),
        );
        let (_audio_tx_16k, audio_rx_16k) = mpsc::channel::<Vec<i16>>(8);
        let speech_handle = Arc::new(SpeechHandle::new(
            orchestrator,
            grammar_manager.clone(),
            Duration::from_secs(1),
            audio_rx_16k,
        ));
        (speech_handle, catalog, grammar_manager)
    }

    fn test_workspace_path() -> PathBuf {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        find_workspace_root(&cwd).unwrap_or(&cwd).to_path_buf()
    }

    #[test]
    fn workspace_root_selects_nearest_complete_go_checkout() {
        let fixture = tempfile::tempdir().unwrap();
        let outer = fixture.path();
        let checkout = outer.join("checkout");
        let member = checkout.join("crates/runtime");
        std::fs::create_dir_all(&member).unwrap();
        std::fs::write(member.join("Cargo.toml"), "").unwrap();
        std::fs::create_dir(checkout.join("kiki-rio")).unwrap();
        std::fs::write(checkout.join("kiki-rio/go.mod"), "").unwrap();
        assert_eq!(find_workspace_root(&member), None);

        std::fs::write(checkout.join("Cargo.toml"), "").unwrap();
        assert_eq!(find_workspace_root(&member), Some(checkout.as_path()));

        std::fs::create_dir(outer.join("kiki-rio")).unwrap();
        std::fs::write(outer.join("kiki-rio/go.mod"), "").unwrap();
        std::fs::write(outer.join("Cargo.toml"), "").unwrap();
        assert_eq!(find_workspace_root(&member), Some(checkout.as_path()));
    }

    fn fallback_fixture(session_id: &str) -> FallbackRequest {
        FallbackRequest {
            audio_samples: vec![0; 12],
            context: kiki_speech::FallbackContext {
                session_id: session_id.into(),
                recipient_class: kiki_speech::RecipientClass::Carrier,
            },
        }
    }

    async fn observe_followup_to_held_fallback(
        capacity: usize,
        wait: Duration,
    ) -> Result<(), tokio::time::error::Elapsed> {
        let (requests, receiver) = mpsc::channel(capacity);
        let (started_tx, mut started_rx) = mpsc::channel(2);
        let task = tokio::spawn(run_tracked_fallback_requests(receiver, move |request| {
            let started = started_tx.clone();
            async move {
                let first = request.context.session_id == "held";
                started.send(first).await.unwrap();
                if first {
                    std::future::pending::<()>().await;
                }
                Ok(())
            }
        }));
        requests.send(fallback_fixture("held")).await.unwrap();
        assert_eq!(started_rx.recv().await, Some(true));
        requests.send(fallback_fixture("next")).await.unwrap();
        let observed = tokio::time::timeout(wait, started_rx.recv()).await;
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        observed.map(|event| assert_eq!(event, Some(false)))
    }

    #[tokio::test(start_paused = true)]
    async fn application_fallback_followup_advances_while_first_send_is_held() {
        assert!(
            observe_followup_to_held_fallback(2, Duration::from_millis(100))
                .await
                .is_ok()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn application_fallback_stalled_send_releases_its_slot() {
        assert!(observe_followup_to_held_fallback(1, Duration::from_secs(8))
            .await
            .is_ok());
    }

    #[tokio::test]
    async fn application_fallback_socket_retires_with_its_service() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sender = RioAudioSender::new(format!("ws://{}", listener.local_addr().unwrap()), None);
        let (requests, receiver) = mpsc::channel(1);
        let service = tokio::spawn(run_fallback_requests(receiver, sender, true));
        requests
            .send(fallback_fixture("held-fallback"))
            .await
            .unwrap();
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .unwrap()
            .unwrap();
        // Read through the upgrade request before holding the server side.
        let mut request = Vec::new();
        tokio::time::timeout(Duration::from_secs(2), async {
            while !request.ends_with(b"\r\n\r\n") {
                request.push(socket.read_u8().await.unwrap());
            }
        })
        .await
        .unwrap();
        let before = socket.try_read(&mut [0]);
        assert!(
            matches!(&before, Err(error) if error.kind() == std::io::ErrorKind::WouldBlock),
            "expected a pending upgrade before cancellation: {before:?}"
        );
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        service.abort();
        let cancelled = tokio::time::timeout_at(deadline, service)
            .await
            .expect("fallback service did not stop")
            .unwrap_err();
        assert!(cancelled.is_cancelled());
        observe_socket_retirement(&mut socket, deadline)
            .await
            .expect("socket outlived its tracked service");
    }

    async fn observe_socket_retirement(
        socket: &mut tokio::net::TcpStream,
        deadline: tokio::time::Instant,
    ) -> Result<(), tokio::time::error::Elapsed> {
        use tokio::io::AsyncReadExt;

        let mut byte = [0];
        let read = tokio::time::timeout_at(deadline, socket.read(&mut byte)).await?;
        eprintln!("socket retirement peer read: {read:?}");
        match read {
            Ok(0) => Ok(()),
            // Dropping the client during the upgrade can reset the Windows peer.
            #[cfg(windows)]
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => Ok(()),
            result => panic!("unexpected read while waiting for socket retirement: {result:?}"),
        }
    }

    #[tokio::test]
    async fn socket_retirement_times_out_while_client_is_held() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let (client, mut socket) = tokio::time::timeout(Duration::from_secs(2), async {
            let client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            (client, listener.accept().await.unwrap().0)
        })
        .await
        .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
        assert!(observe_socket_retirement(&mut socket, deadline)
            .await
            .is_err());
        drop(client);
    }

    #[tokio::test]
    async fn injected_fallback_lane_does_not_open_rio_audio_socket() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sender = RioAudioSender::new(format!("ws://{}", listener.local_addr().unwrap()), None);
        let (requests, receiver) = mpsc::channel(1);
        let (redirect, mut redirected) = mpsc::channel(1);
        let service = tokio::spawn(run_fallback_requests_gated(
            receiver,
            sender,
            true,
            Some(redirect),
        ));
        requests.send(fallback_fixture("injected")).await.unwrap();
        drop(requests);
        service.await.unwrap();
        assert!(redirected.try_recv().is_ok());
        assert!(
            tokio::time::timeout(Duration::from_millis(50), listener.accept())
                .await
                .is_err()
        );
    }

    #[test]
    fn application_retirement_waits_for_installed_bridge_writer() {
        let rt = test_runtime();
        let wiring = event_bus_test_wiring(&rt);
        rt.block_on(async {
            let (control, _control_rx) = mpsc::channel(1);
            let (audio, _audio_rx) = mpsc::channel(1);
            let (entered, running) = tokio::sync::oneshot::channel();
            let (release, released) = std_mpsc::channel();
            let writer = tokio::spawn(async move {
                entered.send(()).unwrap();
                // Hold one poll open so abort cannot finish until the test
                // releases the simulated socket writer.
                let _ = released.recv_timeout(Duration::from_secs(4));
            });
            running.await.unwrap();
            wiring
                .bridge_client
                .lock()
                .await
                .install_writer(control, audio, writer);
            let resources = HeadlessResources {
                wiring: Some(Arc::new(wiring)),
                ..Default::default()
            };
            let mut retirement = tokio::spawn(resources.retire());
            let early = tokio::time::timeout(Duration::from_secs(1), &mut retirement).await;
            let _ = release.send(());
            assert!(
                early.is_err(),
                "retirement reported before writer exit: {early:?}"
            );
            assert!(tokio::time::timeout(Duration::from_secs(2), retirement)
                .await
                .unwrap()
                .unwrap());
        });
    }

    #[cfg(windows)]
    #[test]
    fn desktop_retirement_revokes_queued_native_start() {
        let (forwarding, registration) = watch::channel(VrForwarding::Active);
        let (start, queued) = std::sync::mpsc::channel();
        start.send(()).unwrap();
        // Desktop closes the adapter fence before requesting native stop.
        forwarding.send_replace(VrForwarding::Retiring);
        queued.recv().unwrap();
        assert!(!admits_native_vr_work(&registration, None));
    }

    #[cfg(windows)]
    #[test]
    fn vr_phase_retries_a_steady_transition_after_activation() {
        let (gate, forwarding) = watch::channel(VrForwarding::Pending);
        let mut last_phase = FlightPhase::Startup;
        let (phases, latest_phase) = watch::channel(last_phase);
        let next = FlightPhase::Enroute;

        forward_vr_phase(&forwarding, None, &phases, &mut last_phase, next);
        assert_eq!(last_phase, FlightPhase::Startup);
        assert_eq!(*latest_phase.borrow(), FlightPhase::Startup);

        gate.send_replace(VrForwarding::Active);
        forward_vr_phase(&forwarding, None, &phases, &mut last_phase, next);
        assert_eq!(*latest_phase.borrow(), next);
        assert_eq!(last_phase, next);
    }

    #[cfg(windows)]
    #[test]
    fn vr_forwarding_requires_activation_and_stays_closed_after_stop() {
        let rt = test_runtime();
        let wiring = event_bus_test_wiring(&rt);
        let mut settings = kiki_vr::VrSettings::default();
        settings.subtitle.enabled = false;
        settings.comms_card.enabled = false;
        settings.checklist.enabled = false;
        let acquire = || wiring.wire_vr_with_settings(&settings, None, VrForwarding::Pending);
        let unregistered = acquire();
        let observer = Arc::downgrade(&unregistered.handle);
        drop(unregistered);
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while observer.upgrade().is_some() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("failed registration must release the worker");
        });

        let vr = acquire();
        let forwarding = vr.forwarding.subscribe();
        forward_vr_work(&forwarding, None, || {
            panic!("forwarded before registration")
        });
        vr.activate();
        vr.activate();
        let mut forwarded = false;
        forward_vr_work(&forwarding, None, || forwarded = true);
        assert!(forwarded);

        std::thread::scope(|scope| {
            scope.spawn(|| vr.activate());
            scope.spawn(|| vr.request_stop());
        });
        vr.activate();
        vr.request_stop();
        forward_vr_work(&forwarding, None, || panic!("forwarded after retirement"));
        assert!(rt.block_on(vr.retire()));
    }

    #[cfg(windows)]
    #[test]
    fn live_feedback_worker_survives_observers_and_settings_until_host_retirement() {
        use kiki_vr::handle::VrCommand;

        for desktop in [true, false] {
            let rt = test_runtime();
            let wiring = Arc::new(event_bus_test_wiring(&rt));
            let (admission, quit) =
                rt.block_on(async { crate::application::HeadlessAdmission::ready_for_test() });
            // Exercise command ownership without opening the machine-wide SHM mapping.
            let mut settings = kiki_vr::VrSettings::default();
            settings.subtitle.enabled = false;
            settings.comms_card.enabled = false;
            settings.checklist.enabled = false;
            let vr =
                wiring.wire_vr_with_settings(&settings, Some(admission), VrForwarding::Pending);
            let handle = Arc::downgrade(&vr.handle);
            vr.activate();
            let mut resources = HeadlessResources {
                wiring: Some(wiring.clone()),
                ..Default::default()
            };
            if desktop {
                *wiring.application_vr.lock() = Some(vr);
            } else {
                resources.vr = Some(vr);
            }
            assert_eq!(wiring.overlay_tx.receiver_count(), 1);
            for width in [1.2, 1.4] {
                settings.subtitle.width_m = width;
                let update = VrCommand::UpdateSettings(settings.clone());
                if desktop {
                    let observer = wiring.overlay_tx.subscribe();
                    wiring
                        .with_application_vr(|worker| {
                            assert!(std::ptr::eq(worker, handle.as_ptr()));
                            worker.send(update).unwrap();
                            drop(worker.headset_demo_endpoint().unwrap());
                        })
                        .unwrap();
                    drop(observer);
                } else {
                    resources
                        .vr
                        .as_ref()
                        .unwrap()
                        .overlay()
                        .send(update)
                        .unwrap();
                }
                assert_eq!(wiring.overlay_tx.receiver_count(), 1);
                crate::live_feedback::radio(
                    &wiring.overlay_tx,
                    &crate::runtime::RadioMessage {
                        sender: "Tower".into(),
                        text: "Ready".into(),
                    },
                );
            }
            quit();
            assert!(rt.block_on(resources.retire()));
            assert!(handle.upgrade().is_none());
            assert_eq!(wiring.overlay_tx.receiver_count(), 0);
        }
    }

    #[cfg(windows)]
    #[tokio::test(start_paused = true)]
    async fn live_feedback_keeps_cards_ptt_echoes_and_owner_results_separate() {
        use crate::audio::SfxId::*;
        use crate::ptt::feedback_event::{DispatchOutcomeKind as Kind, PttFeedbackEvent as Event};
        use kiki_core::contracts::{
            OverlayPayload, OverlayStatus, ToolOutcome, ToolResponse, CONTRACT_VERSION,
        };
        for (display, enabled) in [(true, true), (false, true), (true, false)] {
            let (tx, _) = mpsc::channel(1);
            let (overlay, rx) = broadcast::channel(16);
            let (ptt, events) = broadcast::channel(16);
            let (_state, forwarding) = watch::channel(if display {
                VrForwarding::Active
            } else {
                VrForwarding::Pending
            });
            let mut core = CoreRuntime::new(tx, false, overlay.clone(), None, None, None);
            let plays = crate::live_feedback::record(&mut core, enabled);
            let mut cards = Vec::new();
            let visuals = forward_overlays(rx, forwarding, None, |payload| cards.push(payload));
            let audio = crate::live_feedback::subscribe(events, None, |id| {
                if enabled {
                    plays.lock().push(id);
                }
            });
            let run = async {
                for (outcome, kind) in [
                    (ToolOutcome::Queued, Kind::Queued),
                    (ToolOutcome::Executed, Kind::Executed),
                    (ToolOutcome::Blocked, Kind::Blocked),
                ] {
                    let response = ToolResponse {
                        version: CONTRACT_VERSION.into(),
                        executed: !matches!(outcome, ToolOutcome::Blocked),
                        outcome: Some(outcome),
                        blocked_reason: matches!(kind, Kind::Blocked).then(|| "reason".into()),
                        suggestions: None,
                        trace_id: Some("trace".into()),
                        timestamp: None,
                    };
                    core.finish_response("TEST", response);
                    ptt.send(Event::DispatchResult { outcome_kind: kind })
                        .unwrap();
                    tokio::time::sleep(Duration::from_secs(6)).await;
                }
                ptt.send(Event::RecognitionPartial {
                    session_id: "id".into(),
                    text: "partial".into(),
                })
                .unwrap();
                for outcome_kind in [Kind::NoMatch, Kind::Ambiguous, Kind::Error] {
                    ptt.send(Event::DispatchResult { outcome_kind }).unwrap();
                }
                ptt.send(Event::Timeout { session_id: None }).unwrap();
                drop(ptt);
                drop(core);
                drop(overlay);
            };
            tokio::join!(visuals, audio, run);
            assert_eq!(cards.len(), if display { 3 } else { 0 });
            if display {
                assert!(matches!(&cards[..], [
                    OverlayPayload::CommsCard { status: OverlayStatus::Queued, .. },
                    OverlayPayload::CommsCard { status: OverlayStatus::Executed, .. },
                    OverlayPayload::CommsCard { status: OverlayStatus::Blocked, blocked_reason: Some(reason), trace_id: Some(trace), .. }
                ] if reason == "reason" && trace == "trace"));
            }
            if enabled {
                assert_eq!(
                    *plays.lock(),
                    [
                        EarconConfirmed,
                        EarconBlocked,
                        EarconWarning,
                        EarconWarning,
                        EarconWarning,
                        EarconWarning
                    ]
                );
            } else {
                assert!(plays.lock().is_empty());
            }
        }
    }

    #[cfg(windows)]
    pub(crate) fn wired_vr_retirement_fixture(
        wiring: RuntimeWiring,
        admission: crate::application::HeadlessAdmission,
        release: std_mpsc::Receiver<()>,
        exiting: tokio::sync::oneshot::Sender<()>,
    ) -> HeadlessResources {
        let mut settings = kiki_vr::VrSettings::default();
        settings.subtitle.enabled = false;
        settings.comms_card.enabled = false;
        settings.checklist.enabled = false;
        let vr = wiring.wire_vr_with_worker(
            &settings,
            Some(admission),
            VrForwarding::Pending,
            |settings, phase, start, admits| {
                kiki_vr::VrOverlayHandle::new_gated_with_exit_barrier(
                    settings,
                    Some(phase),
                    start,
                    admits,
                    move || {
                        exiting.send(()).unwrap();
                        release.recv_timeout(Duration::from_secs(10)).unwrap();
                    },
                )
            },
        );
        vr.activate();
        HeadlessResources {
            vr: Some(vr),
            wiring: Some(Arc::new(wiring)),
            ..Default::default()
        }
    }

    pub(crate) fn event_bus_test_wiring(rt: &tokio::runtime::Runtime) -> RuntimeWiring {
        let network = NetworkConfig::default();
        let (shutdown_tx, _shutdown_rx) = broadcast::channel(1);
        let (command_tx, _command_rx) = mpsc::channel::<kiki_dcs::dcs_lua::DcsCommand>(1);
        let (overlay_tx, _overlay_rx) = broadcast::channel(1);
        let (transcript_tx, _transcript_rx) = broadcast::channel(1);
        let (rio_status_tx, _rio_status_rx) = broadcast::channel(1);
        let core_runtime = Arc::new(RwLock::new(CoreRuntime::new(
            command_tx,
            true,
            overlay_tx.clone(),
            None,
            None,
            None,
        )));
        let world_model = WorldModel::default();
        let runtime_instance_id = world_model.context.lifecycle.core_instance_id.clone();
        let world_model = Arc::new(RwLock::new(world_model));
        let rio_connected = Arc::new(AtomicBool::new(false));
        let workspace_path = test_workspace_path();
        let audio_capture = Arc::new(AudioCapture::new());
        #[cfg(feature = "audio-hardware")]
        let (audio_mixer, rio_write_state) = AudioMixer::new_test(48_000);
        #[cfg(not(feature = "audio-hardware"))]
        let audio_mixer = AudioMixer::new_test(48_000);
        let audio_mixer = Arc::new(Mutex::new(audio_mixer));
        #[cfg(feature = "audio-hardware")]
        let mixer_handle = Arc::new(MixerHandle::new(rio_write_state));
        #[cfg(feature = "audio-hardware")]
        let sfx_bank = SfxBank::empty();
        #[cfg(not(feature = "audio-hardware"))]
        let sfx_bank = SfxBank::empty();
        let (speech_handle, intent_catalog, grammar_manager) = test_speech_handles();
        let (active_tx_tx, _active_tx_rx) = watch::channel(ActiveTx::None);
        let (feedback_tx, _feedback_rx) =
            broadcast::channel::<crate::ptt::feedback_event::PttFeedbackEvent>(16);
        let (world_state_tx, _world_state_rx) =
            broadcast::channel::<kiki_api::UnifiedStateResponse>(TEST_WORLD_STATE_CAPACITY);

        #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
        let committed_radio = world_model.try_read().unwrap().committed_radio_reader();
        RuntimeWiring {
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            direct_inputs: None,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            committed_radio,
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            local_start: Mutex::new(None),
            #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
            direct_fallback: Mutex::new(None),
            runtime_instance_id,
            #[cfg(any(target_os = "macos", windows))]
            observation: Arc::new(Default::default()),
            #[cfg(windows)]
            application_vr: Mutex::new(None),
            #[cfg(feature = "audio-hardware")]
            desktop_audio_lifecycle: None,
            configuration_owner: Arc::new(crate::configuration::ConfigurationOwner::fixture()),
            startup_ptt_revision: Mutex::new(None),
            rt: rt.handle().clone(),
            process_manager: Arc::new(
                ProcessManager::new(workspace_path.clone(), network)
                    .expect("ProcessManager should construct for event-bus test wiring"),
            ),
            shutdown_tx,
            audio_capture: audio_capture.clone(),
            audio_mixer,
            #[cfg(feature = "audio-hardware")]
            mixer_handle,
            sfx_bank: Arc::new(Mutex::new(sfx_bank)),
            ptt_handler: Arc::new(PttHandler::new()),
            #[cfg(feature = "gamepad")]
            gamepad_source: Default::default(),
            bridge_client: Arc::new(TokioMutex::new(BridgeClient::new(
                audio_capture as Arc<dyn AudioSource>,
                None,
            ))),
            core_runtime,
            world_model,
            rio_connected,
            speech_handle,
            intent_catalog,
            session_owner: Arc::new(Mutex::new(SessionOwner::Idle)),
            session_dir: None,
            workspace_path,
            overlay_tx,
            transcript_tx,
            rio_status_tx,
            active_tx_tx: Mutex::new(Some(active_tx_tx)),
            grammar_manager,
            startup_speech_error: None,
            feedback_tx,
            aircraft_ptt_store: Arc::new(AircraftPttStore::new(PathBuf::from(
                "target/event-bus-test-aircraft-ptt",
            ))),
            world_state_tx,
            ipc_token_dir: None,
        }
    }

    struct BlockingWorldModelBus {
        first_world_event_tx: std_mpsc::Sender<u64>,
        release_first_world_event_rx: StdMutex<Option<std_mpsc::Receiver<()>>>,
        observed_target_tx: std_mpsc::Sender<u64>,
        target_revision: u64,
    }

    impl RuntimeEventBus for BlockingWorldModelBus {
        fn on_event(&self, event: RuntimeEvent<'_>) {
            let RuntimeEvent::WorldModelChanged(state) = event else {
                return;
            };

            if let Some(release_rx) = self
                .release_first_world_event_rx
                .lock()
                .expect("blocking bus release receiver mutex should not be poisoned")
                .take()
            {
                let _ = self.first_world_event_tx.send(state.revision);
                release_rx
                    .recv()
                    .expect("test should release the blocked first world-model event");
            }

            if state.revision == self.target_revision {
                let _ = self.observed_target_tx.send(state.revision);
            }
        }
    }

    #[test]
    fn new_stage_sequence_is_exact() {
        assert_eq!(
            NEW_STAGE_SEQUENCE,
            [
                "BOOTSTRAP",
                "CONTEXT",
                "SERVICES",
                "SPEECH_PIPELINE",
                "SPEECH_HEALTH",
                "INTEGRATION",
            ]
        );
    }

    #[test]
    fn stage_owner_boundary_is_exact() {
        assert_eq!(
            STAGE_OWNER_BOUNDARY,
            [
                ("BOOTSTRAP", "new"),
                ("CONTEXT", "new"),
                ("SERVICES", "new"),
                ("SPEECH_PIPELINE", "new"),
                ("SPEECH_HEALTH", "new"),
                ("INTEGRATION", "new"),
            ]
        );
    }

    #[test]
    fn critical_operation_order_is_preserved() {
        assert_eq!(
            CRITICAL_OPERATION_ORDER,
            [
                "active_tx_receiver_wiring",
                "take_chunk_receiver_16k",
                "chunk_observer_wiring",
                "playback_sink_wiring",
            ]
        );
    }

    // ── derive_startup_speech_error tests ───────────────────────────────────

    #[test]
    fn derive_startup_speech_error_healthy_returns_none() {
        let result =
            RuntimeWiring::derive_startup_speech_error(None, Ok(Ok(BackendHealthStatus::Healthy)));
        assert!(result.is_none());
    }

    #[test]
    fn derive_startup_speech_error_unavailable_with_preflight() {
        let result = RuntimeWiring::derive_startup_speech_error(
            Some("missing model files".to_string()),
            Ok(Ok(BackendHealthStatus::Unavailable {
                reason: "Speech backend unavailable".to_string(),
            })),
        );
        assert!(result.is_some());
        let msg = result.unwrap();
        assert!(msg.contains("Speech backend unavailable"));
        assert!(msg.contains("missing model files"));
        assert!(msg.contains("Restart the app to retry."));
    }

    #[test]
    fn derive_startup_speech_error_unavailable_without_preflight() {
        let result = RuntimeWiring::derive_startup_speech_error(
            None,
            Ok(Ok(BackendHealthStatus::Unavailable {
                reason: "Speech backend unavailable".to_string(),
            })),
        );
        assert!(result.is_some());
        let msg = result.unwrap();
        assert!(msg.contains("Speech backend unavailable"));
        assert!(msg.contains("Restart the app to retry."));
    }

    #[test]
    fn derive_startup_speech_error_timeout_with_preflight() {
        // Simulate a timeout by creating an elapsed future
        // We test the derive function directly with a constructed Elapsed.
        // tokio::time::error::Elapsed cannot be constructed directly,
        // but we can test via the health_result path using Ok(Err(...)).
        let result = RuntimeWiring::derive_startup_speech_error(
            None,
            Ok(Err("actor failed to start".to_string())),
        );
        assert!(result.is_some());
        let msg = result.unwrap();
        assert!(msg.contains("Speech actor failed to start"));
    }

    #[test]
    fn startup_speech_error_for_ui_none_when_healthy() {
        // We can test via wiring with a healthy state by using derive_startup_speech_error
        let error: Option<String> = None;
        // Simulate what startup_speech_error_for_ui does
        let ui_msg = error.as_ref().map(|e| format!("[Speech Offline] {e}"));
        assert!(ui_msg.is_none());
    }

    #[test]
    fn startup_speech_error_for_ui_formats_prefix() {
        let error = Some("Speech backend unavailable. Restart the app to retry.".to_string());
        let ui_msg = error.as_ref().map(|e| format!("[Speech Offline] {e}"));
        assert!(ui_msg.is_some());
        let msg = ui_msg.unwrap();
        assert!(msg.starts_with("[Speech Offline]"));
        assert!(msg.contains("Speech backend unavailable"));
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test]
    async fn desktop_audio_retirement_confirms_initial_and_replacement_native_stops() {
        use std::sync::atomic::Ordering;

        struct Stream {
            stopped: Arc<AtomicBool>,
            succeed: bool,
        }

        impl crate::audio::NativeStream for Stream {
            fn stop_confirmed(&self) -> bool {
                self.stopped.store(true, Ordering::Release);
                self.succeed
            }
        }

        for (replace, succeed) in [(false, true), (false, false), (true, true), (true, false)] {
            let initial_stopped = Arc::new(AtomicBool::new(false));
            let replacement_stopped = Arc::new(AtomicBool::new(false));
            let services = RuntimeWiring::build_stage_services(
                &test_workspace_path(),
                NetworkConfig::default(),
                &tokio::runtime::Handle::current(),
                &mut HeadlessResources::default(),
                #[cfg(windows)]
                None,
                |_, admission, _| {
                    AudioMixer::new_with_test_stream(admission, || Stream {
                        stopped: initial_stopped.clone(),
                        succeed: replace || succeed,
                    })
                },
            )
            .unwrap();
            let lifecycle = services.desktop_audio_lifecycle.unwrap();
            if replace {
                lifecycle
                    .replace_output_with(|admission, _| {
                        AudioMixer::new_with_test_stream(Some(admission), || Stream {
                            stopped: replacement_stopped.clone(),
                            succeed,
                        })
                    })
                    .unwrap();
                assert!(initial_stopped.load(Ordering::Acquire));
            }

            lifecycle.begin_retirement();
            assert_eq!(lifecycle.wait_for_retirement().await, succeed);
            assert_eq!(lifecycle.wait_for_retirement().await, succeed);
            assert!(initial_stopped.load(Ordering::Acquire));
            assert_eq!(replacement_stopped.load(Ordering::Acquire), replace);
        }
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn windows_startup_mixer_resolves_only_the_effective_output() {
        use crate::audio::{AudioDirection, IntegrationAudio};
        use kiki_desktop_contracts::settings::{AudioDeviceSelection, AudioSettings};

        let requested = Arc::new(Mutex::new(Vec::new()));
        let lookups = requested.clone();
        let owner = Arc::new(IntegrationAudio::with_flight_lookup_probe(
            move |direction, selection| {
                lookups.lock().push((direction, selection.cloned()));
                match selection {
                    Some(selection) if selection.configured_value() == "lost-output" => {
                        panic!("simulated WASAPI iterator invalidation")
                    }
                    _ => Ok(()), // No device returned; no native stream can open.
                }
            },
        ));
        for output_device in [
            Some(AudioDeviceSelection::WindowsEndpoint {
                wasapi_endpoint_id: "missing-output".into(),
            }),
            Some(AudioDeviceSelection::WindowsEndpoint {
                wasapi_endpoint_id: "lost-output".into(),
            }),
            None,
        ] {
            let settings = AudioSettings {
                input_device: Some(AudioDeviceSelection::WindowsEndpoint {
                    wasapi_endpoint_id: "unrelated-input".into(),
                }),
                output_device: output_device.clone(),
                ..AudioSettings::default()
            };
            let mut resources = HeadlessResources {
                audio: Some(owner.clone()),
                ..HeadlessResources::default()
            };
            let result = RuntimeWiring::build_stage_services(
                &test_workspace_path(),
                NetworkConfig::default(),
                &tokio::runtime::Handle::current(),
                &mut resources,
                Some(&settings),
                RuntimeWiring::acquire_startup_mixer,
            );
            assert!(result.is_err());
            assert_eq!(
                std::mem::take(&mut *requested.lock()),
                [(AudioDirection::Output, output_device)],
            );
        }
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn windows_protected_capture_retries_the_saved_input_without_default_fallback() {
        use crate::{
            audio::{AudioDirection, IntegrationAudio},
            AudioError, RuntimeError,
        };
        use kiki_desktop_contracts::settings::{AudioDeviceSelection, AudioSettings};

        struct Stream;
        impl crate::audio::NativeStream for Stream {
            fn stop_confirmed(&self) -> bool {
                true
            }
        }

        let requested = Arc::new(Mutex::new(Vec::new()));
        let lookups = requested.clone();
        let owner = Arc::new(IntegrationAudio::with_flight_lookup_probe(
            move |direction, selection| {
                let mut requested = lookups.lock();
                requested.push((direction, selection.cloned()));
                let lose_endpoint = selection.is_some() && requested.len() == 1;
                drop(requested);
                if lose_endpoint {
                    panic!("simulated WASAPI iterator invalidation");
                }
                Ok(()) // A subsequent missing device remains a controlled failure.
            },
        ));
        for input_device in [
            Some(AudioDeviceSelection::WindowsEndpoint {
                wasapi_endpoint_id: "saved-input".into(),
            }),
            None,
        ] {
            let settings = AudioSettings {
                input_device: input_device.clone(),
                output_device: Some(AudioDeviceSelection::WindowsEndpoint {
                    wasapi_endpoint_id: "unrelated-output".into(),
                }),
                ..AudioSettings::default()
            };
            let mut resources = HeadlessResources {
                audio: Some(owner.clone()),
                ..HeadlessResources::default()
            };
            let services = RuntimeWiring::build_stage_services(
                &test_workspace_path(),
                NetworkConfig::default(),
                &tokio::runtime::Handle::current(),
                &mut resources,
                Some(&settings),
                |_, _, _| Ok(AudioMixer::new_test(48_000)),
            )
            .unwrap();
            let capture = services.audio_capture;
            let (_epochs, _packets) = capture.install_direct_input().unwrap();
            // A current producer is reused. After it stops, protected preparation
            // must reacquire through the same saved selector, including after failure.
            capture.start_with_test_stream(|| Stream).unwrap();
            let (_, preparation) = capture.prepare_voice_capture().unwrap();
            assert!(preparation.is_none());
            assert!(requested.lock().is_empty());
            capture.stop();
            let first = capture.prepare_voice_capture();
            let retry = capture.prepare_voice_capture();
            if input_device.is_some() {
                assert!(matches!(
                    first,
                    Err(RuntimeError::Audio(AudioError::Hardware(ref error)))
                        if error == "audio endpoint enumeration failed"
                ));
                assert!(matches!(
                    retry,
                    Err(RuntimeError::Audio(AudioError::InputDeviceNotFound(ref id)))
                        if id == "saved-input"
                ));
            } else {
                for result in [first, retry] {
                    assert!(matches!(
                        result,
                        Err(RuntimeError::Audio(AudioError::NoDefaultInputDevice))
                    ));
                }
            }
            assert!(!capture.is_running());
            assert_eq!(
                std::mem::take(&mut *requested.lock()),
                [
                    (AudioDirection::Input, input_device.clone()),
                    (AudioDirection::Input, input_device),
                ],
            );
            services.desktop_audio_lifecycle.unwrap().begin_retirement();
        }
    }

    #[cfg(all(windows, feature = "audio-hardware"))]
    #[tokio::test]
    async fn legacy_core_playback_cannot_claim_the_selected_v4_mixer() {
        use crate::application::{DirectInputs, ForegroundSelection, ManagedRioConnector};
        use crate::error::PlaybackError;
        use crate::runtime::AudioAbortReason;

        let managed: ManagedRioConnector = Arc::new(|| panic!("the fixture must not dial Rio"));
        let owned_v4 = DirectInputs {
            attachment_owner: None,
            protected: None,
            foreground: ForegroundSelection::Owned,
            endpoint: None,
            managed: None,
            controls: None,
        };
        let managed_v4 = DirectInputs {
            attachment_owner: None,
            protected: None,
            foreground: ForegroundSelection::OnManagedAbsence,
            managed: Some(managed),
            ..owned_v4.clone()
        };
        for (direct_inputs, allows_legacy) in [
            (None, true),
            (Some(owned_v4), false),
            (Some(managed_v4), false),
        ] {
            let resources = HeadlessResources {
                direct_inputs,
                ..HeadlessResources::default()
            };
            let (commands, _command_rx) = mpsc::channel(1);
            let (overlay, _overlay_rx) = broadcast::channel(1);
            let core = RwLock::new(CoreRuntime::new(commands, false, overlay, None, None, None));
            let (_audio, writer) = AudioMixer::new_test(48_000);
            let mixer = Arc::new(MixerHandle::new(writer));
            resources.attach_legacy_rio_playback(&core, &mixer).await;

            let legacy = core.read().await.audio_playback();
            let legacy_owner = legacy.as_ref().map(|sink| sink.begin().unwrap());
            let voice = mixer.estimated_sink();
            let direct_owner = voice.begin();
            if allows_legacy {
                let legacy = legacy.unwrap();
                let legacy_owner = legacy_owner.unwrap();
                assert!(matches!(direct_owner, Err(PlaybackError::AlreadyOpen)));
                legacy.abort(legacy_owner, AudioAbortReason::Shutdown);
                legacy.release(legacy_owner);
            } else {
                assert!(
                    legacy.is_none(),
                    "a legacy Core peer acquired the Voice v4 mixer"
                );
                let direct_owner = direct_owner.expect("Voice v4 must own playback");
                voice.abort(direct_owner, AudioAbortReason::Shutdown);
                voice.release(direct_owner);
            }
        }
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test]
    async fn desktop_output_replacement_cannot_publish_after_application_fence() {
        use crate::application::HeadlessAdmission;

        let (admission, fence) = HeadlessAdmission::ready_for_test();
        let mut resources = HeadlessResources {
            admission: Some(admission),
            desktop: true,
            ..HeadlessResources::default()
        };
        let services = RuntimeWiring::build_stage_services(
            &test_workspace_path(),
            NetworkConfig::default(),
            &tokio::runtime::Handle::current(),
            &mut resources,
            #[cfg(windows)]
            None,
            |_, _, _| Ok(AudioMixer::new_test(48_000)),
        )
        .unwrap();
        let lifecycle = services.desktop_audio_lifecycle.unwrap();
        let result = lifecycle.replace_output_with(|_, _| {
            fence();
            Ok(AudioMixer::new_test(44_100))
        });
        assert!(matches!(
            result,
            Err(crate::audio::OutputReplacementError::Device(_))
        ));
        assert_eq!(services.audio_mixer.lock().device_sample_rate(), 48_000);
        lifecycle.begin_retirement();
        assert!(lifecycle.wait_for_retirement().await);
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test]
    async fn desktop_audio_retirement_joins_losing_capture_and_output_replacement() {
        struct FailedStop(Option<tokio::sync::oneshot::Sender<()>>);

        impl crate::audio::NativeStream for FailedStop {
            fn stop_confirmed(&self) -> bool {
                false
            }
        }

        impl Drop for FailedStop {
            fn drop(&mut self) {
                let _ = self.0.take().unwrap().send(());
            }
        }

        let services = RuntimeWiring::build_stage_services(
            &test_workspace_path(),
            NetworkConfig::default(),
            &tokio::runtime::Handle::current(),
            &mut HeadlessResources::default(),
            #[cfg(windows)]
            None,
            |_, _, _| Ok(AudioMixer::new_test(48_000)),
        )
        .unwrap();
        struct NormalStream;
        impl crate::audio::NativeStream for NormalStream {}

        let lifecycle = services.desktop_audio_lifecycle.unwrap();
        services
            .audio_capture
            .start_with_test_stream(|| NormalStream)
            .unwrap();
        assert!(services.audio_capture.is_running());
        services.audio_capture.on_ptt_press();
        assert!(services.audio_capture.is_active());
        services.audio_capture.stop();
        assert!(!services.audio_capture.is_running());
        lifecycle
            .replace_output_with(|_, _| Ok(AudioMixer::new_test(44_100)))
            .unwrap();
        assert_eq!(services.audio_mixer.lock().device_sample_rate(), 44_100);

        let (capture_entered, capture_started) = tokio::sync::oneshot::channel();
        let (resume_capture, hold_capture) = std::sync::mpsc::channel();
        let (capture_released, released_capture) = tokio::sync::oneshot::channel();
        let capture = services.audio_capture.clone();
        let capture_task = tokio::task::spawn_blocking(move || {
            capture.start_with_test_stream(|| {
                capture_entered.send(()).unwrap();
                hold_capture.recv().unwrap();
                FailedStop(Some(capture_released))
            })
        });

        let (mixer_entered, mixer_started) = tokio::sync::oneshot::channel();
        let (resume_mixer, hold_mixer) = std::sync::mpsc::channel();
        let (resume_drain, hold_drain) = std::sync::mpsc::channel();
        let (mixer_released, released_mixer) = tokio::sync::oneshot::channel();
        let output = lifecycle.clone();
        let replacement = tokio::task::spawn_blocking(move || {
            output.replace_output_with(|_, _| {
                mixer_entered.send(()).unwrap();
                hold_mixer.recv().unwrap();
                let (mut mixer, writer) = AudioMixer::new_test(48_000);
                mixer.set_resources_for_test(
                    FailedStop(Some(mixer_released)),
                    std::thread::spawn(move || {
                        hold_drain.recv().unwrap();
                        panic!("replacement drain join fixture");
                    }),
                );
                Ok((mixer, writer))
            })
        });

        capture_started.await.unwrap();
        mixer_started.await.unwrap();
        lifecycle.begin_retirement();
        assert!(!services.audio_capture.allows_capture());
        assert!(services.audio_capture.on_ptt_press().is_empty());
        assert!(!services.audio_capture.is_active());
        assert!(
            tokio::time::timeout(Duration::ZERO, lifecycle.wait_for_retirement())
                .await
                .is_err()
        );
        lifecycle.begin_retirement();

        resume_capture.send(()).unwrap();
        released_capture.await.unwrap();
        assert!(capture_task.await.unwrap().is_err());
        resume_mixer.send(()).unwrap();
        released_mixer.await.unwrap();
        assert_eq!(services.audio_mixer.lock().device_sample_rate(), 44_100);
        assert!(
            tokio::time::timeout(Duration::ZERO, lifecycle.wait_for_retirement())
                .await
                .is_err()
        );
        resume_drain.send(()).unwrap();
        assert!(replacement.await.unwrap().is_err());
        assert!(!lifecycle.wait_for_retirement().await);
        assert!(!lifecycle.wait_for_retirement().await);
        assert!(lifecycle
            .replace_output_with(|_, _| panic!("retired mixer was constructed"))
            .is_err());
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test]
    async fn application_mixer_stops_during_startup_and_reports_failed_drain() {
        struct DropSignal(Option<tokio::sync::oneshot::Sender<()>>);

        impl crate::audio::NativeStream for DropSignal {}

        impl Drop for DropSignal {
            fn drop(&mut self) {
                if let Some(signal) = self.0.take() {
                    let _ = signal.send(());
                }
            }
        }

        let (admission, quit) = crate::application::HeadlessAdmission::startup_for_test();
        let (release_probe, held_probe) = tokio::sync::oneshot::channel();
        let (released, released_stream) = tokio::sync::oneshot::channel();
        let (release_drain, held_drain) = std::sync::mpsc::channel();
        let mut resources = HeadlessResources {
            admission: Some(admission),
            ..HeadlessResources::default()
        };
        let services = RuntimeWiring::build_stage_services(
            &test_workspace_path(),
            NetworkConfig::default(),
            &tokio::runtime::Handle::current(),
            &mut resources,
            #[cfg(windows)]
            None,
            |_, admission, _| {
                assert!(admission.unwrap().allows_startup_acquisition());
                let (mut mixer, writer) = AudioMixer::new_test(48_000);
                let drain = std::thread::spawn(move || {
                    held_drain.recv().unwrap();
                    panic!("mixer drain join fixture");
                });
                mixer.set_resources_for_test(DropSignal(Some(released)), drain);
                Ok((mixer, writer))
            },
        )
        .expect("services stage accepts substitute mixer");
        let mixer = services.audio_mixer.clone();
        let mut retirement = tokio::spawn(async move {
            held_probe.await.unwrap();
            let complete = resources.retire().await;
            drop(services);
            complete
        });

        quit();
        tokio::time::timeout(Duration::from_secs(2), released_stream)
            .await
            .expect("mixer must stop while the startup probe is held")
            .expect("mixer stop must release its owned stream");
        assert!(
            mixer.try_lock().is_some(),
            "held drain must not lock the mixer"
        );
        release_probe.send(()).unwrap();
        let pending = tokio::time::timeout(Duration::from_millis(50), &mut retirement).await;
        release_drain.send(()).unwrap();
        assert!(pending.is_err(), "retirement must wait for the held drain");
        assert!(
            !retirement.await.unwrap(),
            "the failed drain must be reported"
        );
    }

    #[test]
    fn application_retiring_speech_pipeline_never_serves_and_retains_join() {
        let rt = test_runtime();
        let workspace = test_workspace_path();
        let private = tempfile::tempdir().expect("private speech environment");
        let env_file = private.path().join(".env");
        std::fs::write(&env_file, "").expect("empty private environment");
        let capture = Arc::new(AudioCapture::new());
        let mut resources = HeadlessResources {
            headless: true,
            admission: Some(crate::application::HeadlessAdmission::retiring_for_test()),
            ..HeadlessResources::default()
        };
        let pipeline = RuntimeWiring::build_stage_speech_pipeline(
            rt.handle(),
            &workspace.join("contracts/intents"),
            &capture,
            None,
            (
                &kiki_speech::resolve_model_path(&workspace, &env_file),
                None,
            ),
            &mut resources,
        )
        .expect("construct speech adapter with closed admission");
        assert!(resources.acquired_speech.is_some());
        rt.block_on(async {
            assert!(matches!(
                pipeline.speech_handle.health_check().await,
                Err(SpeechError::ActorOffline)
            ));
            drop(pipeline);
            assert!(resources.retire().await);
        });
    }

    #[test]
    #[cfg(not(feature = "audio-hardware"))]
    fn speech_pipeline_without_capture_keeps_control_and_shutdown_available() {
        let rt = test_runtime();
        let workspace = test_workspace_path();
        let private = tempfile::tempdir().expect("private speech environment");
        let env_file = private.path().join(".env");
        std::fs::write(&env_file, "").expect("empty private environment");
        let capture = Arc::new(AudioCapture::new());
        assert!(capture.take_chunk_receiver_16k().is_none());
        let pipeline = RuntimeWiring::build_stage_speech_pipeline(
            rt.handle(),
            &workspace.join("contracts/intents"),
            &capture,
            None,
            (
                &kiki_speech::resolve_model_path(&workspace, &env_file),
                None,
            ),
            &mut HeadlessResources::default(),
        )
        .expect("disabled local capture must not prevent runtime startup");
        assert!(!pipeline.speech_handle.is_session_active());
        let health = rt
            .block_on(async {
                tokio::time::timeout(
                    Duration::from_secs(5),
                    pipeline.speech_handle.health_check(),
                )
                .await
            })
            .expect("speech actor should respond without a local capture stream");
        assert!(!matches!(health, Err(SpeechError::ActorOffline)));
        rt.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), pipeline.speech_handle.shutdown()).await
        })
        .expect("speech actor should shut down without a local capture stream");
    }

    // ── Subsystem smoke tests ───────────────────────────────────────────────

    #[test]
    #[cfg(feature = "audio-hardware")]
    fn smoke_audio_capture_constructs() {
        let capture = AudioCapture::new();
        // The capture should provide a 16 kHz chunk receiver exactly once.
        let rx = capture.take_chunk_receiver_16k();
        assert!(rx.is_some(), "AudioCapture must yield a 16 kHz receiver");
        // Second call must return None (already taken).
        let rx2 = capture.take_chunk_receiver_16k();
        assert!(rx2.is_none(), "16 kHz receiver should be taken only once");
    }

    #[test]
    fn smoke_audio_mixer_creates_successfully() {
        #[cfg(feature = "audio-hardware")]
        let mixer = AudioMixer::new(None).map(|(m, _)| m);
        #[cfg(not(feature = "audio-hardware"))]
        let mixer = AudioMixer::new(None);
        if mixer.is_err() {
            // No audio output device available (headless CI) — skip gracefully.
            eprintln!("smoke_audio_mixer: skipped — no audio output device");
        }
    }

    #[test]
    #[cfg(feature = "audio-hardware")]
    fn smoke_sfx_bank_loads() {
        let mixer = match AudioMixer::new(None) {
            Ok((m, _rio_state)) => m,
            Err(_) => {
                // No audio output device available (headless CI) — skip gracefully.
                eprintln!("smoke_sfx_bank_loads: skipped — no audio output device");
                return;
            }
        };
        let sfx_dir = resolve_sfx_dir();
        if sfx_dir.exists() {
            let bank = SfxBank::load(&sfx_dir, mixer.device_sample_rate());
            assert!(bank.is_ok(), "SfxBank::load must succeed when dir exists");
        }
    }

    #[test]
    fn smoke_ptt_handler_constructs() {
        let handler = PttHandler::new();
        // Default state: no bindings set
        let binding = handler.get_binding(PttTxSlot::TX1);
        assert!(
            binding.is_none(),
            "Fresh PttHandler should have no bindings"
        );
    }

    #[test]
    fn smoke_bridge_client_constructs() {
        let capture = Arc::new(AudioCapture::new());
        let client = BridgeClient::new(capture as Arc<dyn AudioSource>, None);
        // Client starts disconnected
        assert!(
            !client.is_connected_and_alive(),
            "Fresh BridgeClient should not be connected"
        );
    }

    #[test]
    fn smoke_core_runtime_initializes() {
        use futures_util::StreamExt;

        #[cfg(windows)]
        let fixture = crate::configuration::test_fixture::storage_test_directory();
        let rt = test_runtime();
        let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
        let retire = rt.block_on(async {
            let (admission, retire) = crate::application::HeadlessAdmission::ready_for_test();
            let listeners = CriticalListeners {
                control: tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
                http: tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
                admission,
                isolated_desktop: false,
                isolate_external_adapters: true,
                // Use the same local VAICOM fake as guarded Integration tests.
                #[cfg(windows)]
                fixture_ipc_token_dir: Some(fixture.path().to_path_buf()),
            };
            let control_addr = listeners.control.local_addr().unwrap();
            let (handles, _) = CoreRuntime::start_with_listeners(
                CoreRuntimeConfig {
                    // The guarded fixture override is available on Windows.
                    vaicom_mode: cfg!(windows),
                    session_dir: None,
                    data_dir: None,
                    dcs_bios_dir: None,
                    dcs_install_dir: None,
                    network: NetworkConfig {
                        audio_ws_port: 0,
                        ..NetworkConfig::default()
                    },
                },
                shutdown_rx,
                Some(listeners),
            )
            .await;
            assert!(!handles.core_runtime.read().await.vaicom_connected());
            assert!(
                !handles
                    .rio_connected
                    .load(std::sync::atomic::Ordering::Relaxed),
                "Rio should not be connected at init"
            );
            let handshake = tokio::time::timeout(Duration::from_secs(5), async {
                let (mut peer, _) =
                    tokio_tungstenite::connect_async(format!("ws://{control_addr}"))
                        .await
                        .unwrap();
                peer.next().await.unwrap().unwrap()
            })
            .await
            .expect("Core control handshake waits for the audio startup barrier");
            let handshake: serde_json::Value =
                serde_json::from_str(handshake.to_text().unwrap()).unwrap();
            assert_eq!(handshake["type"], "handshake");
            assert!(handshake.get("audio_ws_port").is_none());
            retire
        });
        let _ = shutdown_tx.send(());
        retire();
    }

    #[test]
    fn smoke_intent_catalog_loads() {
        let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        // Walk up to find workspace root
        let mut candidate = workspace.as_path();
        let intent_dir = loop {
            let dir = candidate.join("contracts").join("intents");
            if dir.is_dir() {
                break dir;
            }
            match candidate.parent() {
                Some(p) => candidate = p,
                None => return, // skip test if not in workspace
            }
        };
        let catalog = IntentCatalog::load(&intent_dir);
        assert!(catalog.is_ok(), "IntentCatalog::load must succeed");
    }

    #[test]
    fn smoke_grammar_manager_constructs() {
        let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut candidate = workspace.as_path();
        let intent_dir = loop {
            let dir = candidate.join("contracts").join("intents");
            if dir.is_dir() {
                break dir;
            }
            match candidate.parent() {
                Some(p) => candidate = p,
                None => return,
            }
        };
        let catalog = Arc::new(IntentCatalog::load(&intent_dir).unwrap());
        let tokens = GrammarTokens::load(&intent_dir).unwrap();
        let gm = GrammarManager::from_catalog_with_tokens(&catalog, tokens);
        // GrammarManager should have been constructed without panic
        let _ = gm;
    }

    #[test]
    fn smoke_session_owner_default_is_idle() {
        let owner = SessionOwner::Idle;
        assert!(
            matches!(owner, SessionOwner::Idle),
            "Default SessionOwner must be Idle"
        );
    }

    #[tokio::test]
    async fn watch_process_status_emits_initial_state() {
        let workspace_path = test_workspace_path();

        let process_manager = Arc::new(
            ProcessManager::new(workspace_path, NetworkConfig::default())
                .expect("ProcessManager should construct"),
        );
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_process_status(process_manager, tx));

        // Should receive first event within 500ms + some margin
        let result = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
        assert!(
            result.is_ok(),
            "Should receive process status event within 2s"
        );
        let _status = result.unwrap().unwrap();
        // The meaningful assertion is receiving the event within the timeout above.

        handle.abort();
    }

    #[tokio::test]
    async fn watch_world_model_emits_on_revision_change() {
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let rio_connected = Arc::new(AtomicBool::new(false));
        let audio_capture = Arc::new(AudioCapture::new());
        #[cfg(feature = "audio-hardware")]
        let (audio_mixer, _rio_write) = AudioMixer::new_test(48_000);
        #[cfg(not(feature = "audio-hardware"))]
        let audio_mixer = AudioMixer::new_test(48_000);
        let audio_mixer = Arc::new(Mutex::new(audio_mixer));
        let (tx, mut rx) = broadcast::channel(16);

        let wm_clone = world_model.clone();
        let handle = tokio::spawn(watch_world_model(
            wm_clone,
            rio_connected,
            audio_capture,
            audio_mixer,
            tx,
        ));

        // Bump revision so the watcher detects a change
        {
            let mut model = world_model.write().await;
            model.revision = 1;
        }

        let result = tokio::time::timeout(Duration::from_millis(500), rx.recv()).await;
        assert!(result.is_ok(), "Should receive event after revision change");
        let state = result.unwrap().unwrap();
        assert_eq!(state.revision, 1);

        handle.abort();
    }

    #[cfg(feature = "audio-hardware")]
    #[tokio::test(start_paused = true)]
    async fn audio_health_matches_unified_state_and_events_across_output_fault() {
        let world = Arc::new(RwLock::new(WorldModel::default()));
        let capture = Arc::new(AudioCapture::new());
        capture.on_ptt_press();
        let (mixer, _writer) = AudioMixer::new_test(48_000);
        let mixer = Arc::new(Mutex::new(mixer));
        let (states, mut state_rx) = broadcast::channel(4);
        let (events, mut event_rx) = broadcast::channel(4);
        let publication = tokio::spawn(watch_world_model(
            world.clone(),
            Arc::new(AtomicBool::new(false)),
            capture.clone(),
            mixer.clone(),
            states,
        ));
        let watcher = tokio::spawn(watch_audio_health(
            capture.clone(),
            mixer.clone(),
            Arc::new(PttHandler::new()),
            events,
        ));

        for revision in [1, 2] {
            let failed = revision == 2;
            if failed {
                mixer
                    .lock()
                    .inject_output_fault(cpal::StreamError::DeviceNotAvailable);
                tokio::time::sleep(Duration::from_millis(200)).await;
                assert!(
                    state_rx.is_empty(),
                    "mixer fault alone must not publish state"
                );
            }
            world.write().await.revision = revision;
            let mut expected = capture.health_snapshot();
            assert!(expected.ptt_active);
            expected.mixer_error_flag = failed;
            expected.mixer_last_error =
                failed.then(|| cpal::StreamError::DeviceNotAvailable.to_string());
            let state = tokio::time::timeout(Duration::from_secs(1), state_rx.recv())
                .await
                .unwrap()
                .unwrap();
            let expected_json = serde_json::to_value(&expected).unwrap();
            assert_eq!(serde_json::to_value(state.audio).unwrap(), expected_json);
            let audio = crate::audio::health_snapshot(&capture, &mixer);
            let desktop = kiki_api::build_unified_state(&*world.read().await, false, Some(audio));
            assert_eq!(desktop["audio"], expected_json);

            let event = tokio::time::timeout(Duration::from_secs(2), event_rx.recv())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(event.mixer_error_flag, failed);
            assert_eq!(event.mixer_last_error, expected.mixer_last_error);
            assert_eq!(event.error_flag, expected.error_flag);
            assert_eq!(event.last_error, expected.last_error);
            assert!(!event.is_ptt_active, "event PTT comes from the handler");
        }
        publication.abort();
        watcher.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn watch_audio_health_emits_at_idle_rate() {
        let audio_capture = Arc::new(AudioCapture::new());
        #[cfg(feature = "audio-hardware")]
        let (audio_mixer, _rio_write) = AudioMixer::new_test(48_000);
        #[cfg(not(feature = "audio-hardware"))]
        let audio_mixer = AudioMixer::new_test(48_000);
        let audio_mixer = Arc::new(Mutex::new(audio_mixer));
        let ptt_handler = Arc::new(PttHandler::new());
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_audio_health(
            audio_capture,
            audio_mixer,
            ptt_handler.clone(),
            tx,
        ));

        // Should receive first payload quickly (within idle rate of 1s)
        let result = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
        assert!(result.is_ok(), "Should receive audio health event");
        let payload = result.unwrap().unwrap();
        assert!(
            !payload.is_running,
            "AudioCapture should not be running in test"
        );
        assert!(!payload.is_ptt_active, "PTT should not be active in test");
        let value = serde_json::to_value(&payload).unwrap();
        assert!(value.get("rms_level").is_none());

        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert!(rx.is_empty(), "unchanged idle payload should be suppressed");
        ptt_handler.simulate_press(PttTxSlot::TX1).unwrap();
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert!(
            rx.is_empty(),
            "idle polling must not run at the active rate"
        );
        let changed = tokio::time::timeout(Duration::from_millis(200), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(changed.is_ptt_active);

        handle.abort();
    }

    #[tokio::test]
    async fn watch_connectivity_emits_on_initial_state() {
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let rio_connected = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_connectivity(
            world_model.clone(),
            rio_connected.clone(),
            tx,
        ));

        // First poll fires immediately (last == None).
        let result = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
        assert!(
            result.is_ok(),
            "Should receive initial connectivity snapshot within 2s"
        );

        handle.abort();
    }

    #[tokio::test(start_paused = true)]
    async fn watch_connectivity_does_not_reemit_unchanged_second_poll() {
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let rio_connected = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_connectivity(world_model, rio_connected, tx));

        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_millis(500)).await;
        tokio::task::yield_now().await;

        let initial = rx
            .try_recv()
            .expect("watcher should emit the initial connectivity snapshot");
        assert!(
            !initial.dcs_bios.connected,
            "default WorldModel should start disconnected"
        );

        tokio::time::advance(Duration::from_millis(500)).await;
        tokio::task::yield_now().await;

        assert_eq!(
            rx.try_recv(),
            Err(broadcast::error::TryRecvError::Empty),
            "unchanged connectivity state should not emit after a second poll"
        );

        handle.abort();
    }

    #[tokio::test]
    async fn watch_flight_context_emits_on_initial_state() {
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_flight_context(world_model.clone(), tx));

        let result = tokio::time::timeout(Duration::from_secs(2), rx.recv()).await;
        assert!(
            result.is_ok(),
            "Should receive initial flight context snapshot within 2s"
        );

        handle.abort();
    }

    #[tokio::test]
    async fn watch_comms_does_not_emit_when_comms_absent() {
        let world_model = Arc::new(RwLock::new(WorldModel::default()));
        // WorldModel::default() has comms = None; watch_comms must not emit.
        let (tx, mut rx) = broadcast::channel(16);

        let handle = tokio::spawn(watch_comms(world_model.clone(), tx));

        let result = tokio::time::timeout(Duration::from_millis(700), rx.recv()).await;
        assert!(
            result.is_err(),
            "watch_comms should not emit when comms is None"
        );

        handle.abort();
    }

    #[test]
    fn event_bus_consumer_continues_after_forced_lag() {
        const BLOCKING_REVISION: u64 = 1;
        const FORCED_LAG_BURST_START: u64 = 1_000;
        const POST_RELEASE_REVISION: u64 = 10_000;

        assert!(
            !(FORCED_LAG_BURST_START..FORCED_LAG_BURST_START + FORCED_LAG_BURST_LEN as u64)
                .contains(&POST_RELEASE_REVISION),
            "post-release revision must be distinct from the forced-lag burst"
        );

        let rt = test_runtime();
        let wiring = event_bus_test_wiring(&rt);

        let (first_world_event_tx, first_world_event_rx) = std_mpsc::channel();
        let (release_first_world_event_tx, release_first_world_event_rx) = std_mpsc::channel();
        let (observed_target_tx, observed_target_rx) = std_mpsc::channel();
        let event_bus: Arc<dyn RuntimeEventBus> = Arc::new(BlockingWorldModelBus {
            first_world_event_tx,
            release_first_world_event_rx: StdMutex::new(Some(release_first_world_event_rx)),
            observed_target_tx,
            target_revision: POST_RELEASE_REVISION,
        });

        wiring.spawn_event_bus_consumers(event_bus, &mut Vec::new());
        wiring
            .world_state_tx
            .send(unified_state_with_revision(BLOCKING_REVISION))
            .expect("world-model consumer should be subscribed before the first send");

        let _first_seen_revision = first_world_event_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("event bus should block on the first world-model event");

        for revision in FORCED_LAG_BURST_START..FORCED_LAG_BURST_START + FORCED_LAG_BURST_LEN as u64
        {
            let _ = wiring
                .world_state_tx
                .send(unified_state_with_revision(revision));
        }

        release_first_world_event_tx
            .send(())
            .expect("blocked event bus should still be waiting for release");
        wiring
            .world_state_tx
            .send(unified_state_with_revision(POST_RELEASE_REVISION))
            .expect("world-model consumer should survive lag and remain subscribed");

        let observed_revision = observed_target_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("event bus should observe the post-release world-model revision");
        assert_eq!(observed_revision, POST_RELEASE_REVISION);

        wiring.shutdown();
    }

    // Regression guard for docs/adr/network-configuration-resolution.md's
    // single-resolve-per-process invariant.
    //
    // If someone reintroduces an internal `NetworkConfig::from_env` call below
    // the entry point (i.e. inside `RuntimeWiring::new`, `build_stage_bootstrap`,
    // or any helper they call), this test fails because the fresh env read
    // would overwrite the distinctive `http_port` we threaded in.
    //
    // The test sets `CORE_HTTP_PORT` in a child process to a boundary value
    // different from the distinctive threaded value, so any re-resolve path
    // would reliably produce the env value, not the threaded one. The test
    // targets `build_stage_bootstrap` directly because it is the exact seam
    // where the deleted internal resolve previously lived; the threaded
    // `NetworkConfig` must reach `BootstrapStageOutputs.network` untouched.
    #[test]
    fn build_stage_bootstrap_threads_network_without_re_resolving_env() {
        if std::env::var_os(TEST_BOOTSTRAP_NETWORK_CHILD).is_none() {
            // Keep the environment's port reserved so it cannot be assigned
            // to the listener that the child passes to bootstrap.
            let env_http = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
            command
                .args([
                    "--exact",
                    "wiring::tests::build_stage_bootstrap_threads_network_without_re_resolving_env",
                ])
                .env(TEST_BOOTSTRAP_NETWORK_CHILD, "1")
                .env(
                    "CORE_HTTP_PORT",
                    env_http.local_addr().unwrap().port().to_string(),
                )
                .kill_on_drop(true);
            let output = test_runtime().block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(10), command.output())
                    .await
                    .expect("bootstrap network child timed out")
                    .expect("could not run bootstrap network child")
            });
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success()
                    && stdout
                        .lines()
                        .any(|line| line.starts_with("test result: ok. 1 passed;")),
                "{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr),
            );
            return;
        }
        #[cfg(windows)]
        let fixture = crate::configuration::test_fixture::storage_test_directory();
        let rt = test_runtime();
        let (listeners, retire, threaded) = rt.block_on(async {
            let (admission, retire) = crate::application::HeadlessAdmission::ready_for_test();
            let listeners = CriticalListeners {
                control: tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
                http: tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
                admission,
                isolated_desktop: false,
                isolate_external_adapters: true,
                #[cfg(windows)]
                fixture_ipc_token_dir: Some(fixture.path().to_path_buf()),
            };
            let threaded = NetworkConfig {
                ws_port: listeners.control.local_addr().unwrap().port(),
                http_port: listeners.http.local_addr().unwrap().port(),
                audio_ws_port: 0,
                ..NetworkConfig::default()
            };
            (listeners, retire, threaded)
        });
        let env_http_port = std::env::var("CORE_HTTP_PORT")
            .unwrap()
            .parse::<u16>()
            .unwrap();
        assert_ne!(threaded.http_port, env_http_port);
        let mut settings = crate::settings::Settings::default();
        settings.dcs.auto_detect = false;
        let bootstrap = RuntimeWiring::build_stage_bootstrap(
            rt.handle(),
            None,
            None,
            threaded.clone(),
            Some(listeners),
            &mut None,
            Some(&settings),
        );

        assert_eq!(
            bootstrap.network.http_port, threaded.http_port,
            "bootstrap must preserve the threaded HTTP port despite CORE_HTTP_PORT={env_http_port}"
        );
        assert_eq!(
            bootstrap.network.bind_host, threaded.bind_host,
            "bind_host must be threaded through unchanged"
        );

        // Clean shutdown so the test does not leak background tasks.
        let _ = bootstrap.shutdown_tx.send(());
        retire();
    }
}
