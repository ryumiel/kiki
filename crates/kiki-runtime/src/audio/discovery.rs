//! Integration-side discovery of exact Windows audio endpoints.

use std::{
    collections::HashSet,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
};

use cpal::{
    platform::{DeviceInner, WasapiHost},
    traits::{DeviceTrait, HostTrait},
    Device, SampleFormat, SupportedStreamConfig,
};
use kiki_desktop_contracts::settings::AudioDeviceSelection;
use parking_lot::Mutex;
use uuid::Uuid;
use windows::Win32::System::Com::CoTaskMemFree;

use crate::{
    application::settings_session::{
        choice_entry_budget, choice_entry_bytes, SavedSelection, SettingsAdapters, SettingsChoice,
        SettingsChoiceAvailability, SettingsChoiceCategory, SettingsSelection, SettingsSessionCode,
    },
    AudioError, RuntimeError,
};

use super::{
    capture::select_device_config,
    lifecycle::{AudioClaim, AudioClaims},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioDirection {
    Input,
    Output,
}

impl AudioDirection {
    fn category(self) -> SettingsChoiceCategory {
        match self {
            Self::Input => SettingsChoiceCategory::AudioInput,
            Self::Output => SettingsChoiceCategory::AudioOutput,
        }
    }

    fn choice_id(self, index: usize) -> String {
        match self {
            Self::Input => format!("input-{index}"),
            Self::Output => format!("output-{index}"),
        }
    }

    fn devices(
        self,
        host: &WasapiHost,
    ) -> Result<impl Iterator<Item = WasapiDevice>, SelectionError> {
        // WASAPI enumerates active endpoints lazily. Filter by native flow;
        // a render endpoint's loopback support does not make it a microphone.
        let devices = host.devices().map_err(|_| SelectionError::Unavailable)?;
        Ok(devices.filter(move |device| match self {
            Self::Input => device.supports_input(),
            Self::Output => device.supports_output(),
        }))
    }

    fn default(self, host: &WasapiHost) -> Option<WasapiDevice> {
        match self {
            Self::Input => host.default_input_device(),
            Self::Output => host.default_output_device(),
        }
    }

    fn configured_error(self, name: Option<&str>) -> AudioError {
        match (self, name) {
            (Self::Input, Some(name)) => AudioError::InputDeviceNotFound(name.to_owned()),
            (Self::Output, Some(name)) => AudioError::OutputDeviceNotFound(name.to_owned()),
            (Self::Input, None) => AudioError::NoDefaultInputDevice,
            (Self::Output, None) => AudioError::NoDefaultOutputDevice,
        }
    }

    fn supported_config(self, device: &Device) -> Option<SupportedStreamConfig> {
        let config = match self {
            Self::Input => select_device_config(device).ok()?.0,
            Self::Output => device.default_output_config().ok()?,
        };
        (config.sample_format() == SampleFormat::F32).then_some(config)
    }
}

type WasapiDevice = <WasapiHost as HostTrait>::Device;

fn endpoint_id(device: &WasapiDevice) -> Result<String, SelectionError> {
    // SAFETY: GetId returns an owned, null-terminated UTF-16 string on
    // success. Convert before releasing its storage in either outcome.
    unsafe {
        let id = device
            .immdevice()
            .GetId()
            .map_err(|_| SelectionError::Unavailable)?;
        let value = id.to_string();
        CoTaskMemFree(Some(id.as_ptr().cast()));
        value.map_err(|_| SelectionError::Unavailable)
    }
}

pub(super) fn output_endpoint_id(device: &Device) -> Option<String> {
    let DeviceInner::Wasapi(native) = device.as_inner();
    endpoint_id(native).ok()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SelectionError {
    Unavailable,
    Ambiguous,
    Stale,
    Busy,
    CleanupUnconfirmed,
}

impl From<SelectionError> for SettingsSessionCode {
    fn from(error: SelectionError) -> Self {
        match error {
            SelectionError::Unavailable | SelectionError::Ambiguous => Self::Unavailable,
            SelectionError::Stale => Self::StaleRevision,
            SelectionError::Busy => Self::Busy,
            SelectionError::CleanupUnconfirmed => Self::CleanupUnconfirmed,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Identity {
    endpoint: String,
    label: String,
    name: String,
    is_default: bool,
    config: Option<(u32, u16)>,
}

struct ChoiceDevice {
    identity: Identity,
    availability: SettingsChoiceAvailability,
    device: Device,
    config: Option<SupportedStreamConfig>,
}

fn configured_or_default<T>(
    selection: Option<&AudioDeviceSelection>,
    configured: impl FnOnce(&AudioDeviceSelection) -> Result<Option<T>, RuntimeError>,
    system_default: impl FnOnce() -> Result<Option<T>, RuntimeError>,
) -> Result<Option<T>, RuntimeError> {
    match selection {
        // WASAPI's CPAL iterator can panic after enumeration has begun if
        // Windows invalidates an endpoint. Only guard the native lookup.
        Some(selection) => {
            catch_unwind(AssertUnwindSafe(|| configured(selection))).unwrap_or_else(|_| {
                Err(AudioError::Hardware("audio endpoint enumeration failed".into()).into())
            })
        }
        None => system_default(),
    }
}

fn exactly_one<T>(
    devices: impl IntoIterator<Item = T>,
    mut matches: impl FnMut(&T) -> Result<bool, RuntimeError>,
) -> Result<Option<T>, RuntimeError> {
    let mut found = None;
    for device in devices {
        if matches(&device)? && found.replace(device).is_some() {
            return Err(AudioError::Config("configured audio device is ambiguous".into()).into());
        }
    }
    Ok(found)
}

fn choice_for(
    direction: AudioDirection,
    index: usize,
    row: &(&Identity, SettingsChoiceAvailability),
) -> SettingsChoice {
    SettingsChoice {
        id: direction.choice_id(index),
        label: row.0.label.clone(),
        is_default: row.0.is_default,
        availability: row.1,
        saved_selection: Some(SavedSelection::WindowsEndpoint {
            endpoint_id: row.0.endpoint.clone(),
        }),
    }
}

fn assemble_choices(
    direction: AudioDirection,
    rows: &[(&Identity, SettingsChoiceAvailability)],
    mut remaining: usize,
) -> Result<Vec<SettingsChoice>, SelectionError> {
    rows.iter()
        .enumerate()
        .map(|(index, row)| {
            let choice = choice_for(direction, index, row);
            let bytes = choice_entry_bytes(&choice).map_err(|_| SelectionError::Unavailable)?;
            remaining = remaining
                .checked_sub(bytes)
                .ok_or(SelectionError::Unavailable)?;
            Ok(choice)
        })
        .collect()
}

fn publish_choices(
    snapshot: &mut Snapshot,
    result: Result<(Vec<SettingsChoice>, Vec<Identity>), SelectionError>,
    emit: &mut dyn FnMut(SettingsChoice) -> Result<(), SettingsSessionCode>,
) -> Result<String, SettingsSessionCode> {
    let (choices, identities) = result.inspect_err(|_| *snapshot = Snapshot::default())?;
    for choice in choices {
        emit(choice).inspect_err(|_| *snapshot = Snapshot::default())?;
    }
    snapshot.replace(identities.iter());
    Ok(snapshot.generation.to_string())
}

struct Snapshot {
    generation: Uuid,
    entries: Vec<Identity>,
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            generation: Uuid::new_v4(),
            entries: Vec::new(),
        }
    }
}

impl Snapshot {
    fn replace<'a>(&mut self, identities: impl Iterator<Item = &'a Identity> + Clone) {
        if self.entries.iter().ne(identities.clone()) {
            self.generation = Uuid::new_v4();
            self.entries = identities.cloned().collect();
        }
    }

    fn endpoint(
        &self,
        direction: AudioDirection,
        selection: &SettingsSelection,
    ) -> Result<String, SelectionError> {
        if self.generation.to_string() != selection.generation {
            return Err(SelectionError::Stale);
        }
        let (_, index) = selection
            .id
            .rsplit_once('-')
            .ok_or(SelectionError::Unavailable)?;
        let index: usize = index.parse().map_err(|_| SelectionError::Unavailable)?;
        if direction.choice_id(index) != selection.id {
            return Err(SelectionError::Unavailable);
        }
        self.entries
            .get(index)
            .map(|entry| entry.endpoint.clone())
            .ok_or(SelectionError::Unavailable)
    }
}

/// The exact device and its admission token. Keep custody until the media
/// owner has confirmed retirement; dropping an unfinished token quarantines it.
pub(crate) struct ClaimedAudioDevice {
    pub device: Device,
    pub claim: AudioClaim,
}

/// Revalidated native selection for a temporary audio controller.
pub struct SelectedAudioDevice {
    pub device: Device,
    pub config: SupportedStreamConfig,
    pub claim: AudioClaim,
}

pub(super) struct SelectedSampleOutput {
    pub claim: AudioClaim,
    pub output: SampleOutput,
}

pub(super) enum SampleOutput {
    Shared(Arc<super::sample::SampleFeed>),
    Native(Device),
}

#[cfg(test)]
type FlightLookupProbe =
    dyn Fn(AudioDirection, Option<&AudioDeviceSelection>) -> Result<(), RuntimeError> + Send + Sync;

/// One Integration audio authority, shared by settings and flight generations.
pub struct IntegrationAudio {
    input: Mutex<Snapshot>,
    output: Mutex<Snapshot>,
    claims: Arc<AudioClaims>,
    #[cfg(test)]
    flight_lookup_probe: Option<Box<FlightLookupProbe>>,
}

impl IntegrationAudio {
    pub(crate) fn new() -> Self {
        Self {
            input: Mutex::default(),
            output: Mutex::default(),
            claims: Arc::default(),
            #[cfg(test)]
            flight_lookup_probe: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_flight_lookup_probe(
        probe: impl Fn(AudioDirection, Option<&AudioDeviceSelection>) -> Result<(), RuntimeError>
            + Send
            + Sync
            + 'static,
    ) -> Self {
        Self {
            flight_lookup_probe: Some(Box::new(probe)),
            ..Self::new()
        }
    }

    pub(crate) fn register(
        self: &Arc<Self>,
        adapters: &mut SettingsAdapters,
    ) -> Result<(), SettingsSessionCode> {
        for direction in [AudioDirection::Input, AudioDirection::Output] {
            let owner = self.clone();
            adapters.register_choices(direction.category(), move |emit| {
                owner.choices(direction, emit)
            })?;
        }
        super::capture_test::register(self, adapters)?;
        super::sample_playback::register(self, adapters)
    }

    fn snapshot(&self, direction: AudioDirection) -> &Mutex<Snapshot> {
        match direction {
            AudioDirection::Input => &self.input,
            AudioDirection::Output => &self.output,
        }
    }

    fn enumerate(&self, direction: AudioDirection) -> Result<Vec<ChoiceDevice>, SelectionError> {
        // CPAL's WASAPI iterator and property queries can panic if Windows
        // invalidates an endpoint during enumeration.
        catch_unwind(AssertUnwindSafe(|| self.inspect_endpoints(direction)))
            .unwrap_or(Err(SelectionError::Unavailable))
    }

    fn inspect_endpoints(
        &self,
        direction: AudioDirection,
    ) -> Result<Vec<ChoiceDevice>, SelectionError> {
        let host = WasapiHost::new().map_err(|_| SelectionError::Unavailable)?;
        let default = direction
            .default(&host)
            .as_ref()
            .map(endpoint_id)
            .transpose()?;
        let mut devices = Vec::new();
        let mut endpoints = HashSet::new();
        let mut base_budget = choice_entry_budget(&kiki_api::integration_admin::Limits::default());
        for native in direction.devices(&host)? {
            let endpoint = endpoint_id(&native)?;
            if !endpoints.insert(endpoint.clone()) {
                return Err(SelectionError::Ambiguous);
            }
            let device = Device::from(DeviceInner::Wasapi(native));
            let description = device
                .description()
                .map_err(|_| SelectionError::Unavailable)?;
            let config = direction.supported_config(&device);
            let availability = match config {
                Some(_) if direction == AudioDirection::Output => {
                    self.claims.sample_availability(&endpoint)
                }
                Some(_) => self.claims.availability(&endpoint),
                None => SettingsChoiceAvailability::Unavailable,
            };
            let identity = Identity {
                is_default: Some(&endpoint) == default.as_ref(),
                endpoint,
                name: description.name().to_owned(),
                label: description
                    .extended()
                    .first()
                    .cloned()
                    .unwrap_or_else(|| description.name().to_owned()),
                config: config
                    .as_ref()
                    .map(|config| (config.sample_rate(), config.channels())),
            };
            let base = SettingsChoice {
                id: direction.choice_id(devices.len()),
                label: identity.label.clone(),
                is_default: identity.is_default,
                availability,
                saved_selection: None,
            };
            base_budget = base_budget
                .checked_sub(choice_entry_bytes(&base).map_err(|_| SelectionError::Unavailable)?)
                .ok_or(SelectionError::Unavailable)?;
            devices.push(ChoiceDevice {
                identity,
                availability,
                device,
                config,
            });
        }
        devices.sort_unstable_by(|a, b| a.identity.endpoint.cmp(&b.identity.endpoint));
        let rows: Vec<_> = devices
            .iter()
            .map(|row| (&row.identity, row.availability))
            .collect();
        assemble_choices(
            direction,
            &rows,
            choice_entry_budget(&kiki_api::integration_admin::Limits::default()),
        )?;
        Ok(devices)
    }

    fn choices(
        &self,
        direction: AudioDirection,
        emit: &mut dyn FnMut(SettingsChoice) -> Result<(), SettingsSessionCode>,
    ) -> Result<String, SettingsSessionCode> {
        let mut snapshot = self.snapshot(direction).lock();
        let result = self.enumerate(direction).and_then(|devices| {
            let rows: Vec<_> = devices
                .iter()
                .map(|row| (&row.identity, row.availability))
                .collect();
            let choices = assemble_choices(
                direction,
                &rows,
                choice_entry_budget(&kiki_api::integration_admin::Limits::default()),
            )?;
            Ok((
                choices,
                devices.into_iter().map(|row| row.identity).collect(),
            ))
        });
        publish_choices(&mut snapshot, result, emit)
    }

    /// Revalidate and reserve one typed selection for a temporary controller.
    /// Native work is performed by the controller using the returned device.
    pub fn reserve_selection(
        &self,
        direction: AudioDirection,
        selection: &SettingsSelection,
    ) -> Result<SelectedAudioDevice, SelectionError> {
        self.with_selection(direction, selection, |selected| {
            let config = selected.config.ok_or(SelectionError::Unavailable)?;
            let claim = self.claims.reserve(selected.identity.endpoint)?;
            Ok(SelectedAudioDevice {
                device: selected.device,
                config,
                claim,
            })
        })
    }

    pub(super) fn reserve_sample(
        &self,
        selection: &SettingsSelection,
    ) -> Result<SelectedSampleOutput, SelectionError> {
        self.with_selection(AudioDirection::Output, selection, |selected| {
            if selected.config.is_none() {
                return Err(SelectionError::Unavailable);
            }
            let (claim, shared) = self.claims.reserve_sample(selected.identity.endpoint)?;
            let output = shared.map_or_else(
                || SampleOutput::Native(selected.device),
                SampleOutput::Shared,
            );
            Ok(SelectedSampleOutput { claim, output })
        })
    }

    fn with_selection<T>(
        &self,
        direction: AudioDirection,
        selection: &SettingsSelection,
        reserve: impl FnOnce(ChoiceDevice) -> Result<T, SelectionError>,
    ) -> Result<T, SelectionError> {
        let mut snapshot = self.snapshot(direction).lock();
        let endpoint = snapshot.endpoint(direction, selection)?;
        let devices = self
            .enumerate(direction)
            .inspect_err(|_| *snapshot = Snapshot::default())?;
        snapshot.replace(devices.iter().map(|row| &row.identity));
        let selected = devices
            .into_iter()
            .find(|row| row.identity.endpoint == endpoint)
            .ok_or(SelectionError::Unavailable)?;
        if snapshot.generation.to_string() != selection.generation {
            return Err(SelectionError::Stale);
        }
        reserve(selected)
    }

    pub(crate) fn reserve_selected_flight(
        &self,
        direction: AudioDirection,
        selection: Option<&AudioDeviceSelection>,
        incumbent: Option<Uuid>,
    ) -> Result<ClaimedAudioDevice, RuntimeError> {
        let host = || WasapiHost::new().map_err(|error| AudioError::Hardware(error.to_string()));
        let device = configured_or_default(
            selection,
            |selection| {
                #[cfg(test)]
                if let Some(probe) = &self.flight_lookup_probe {
                    return probe(direction, Some(selection)).map(|()| None);
                }
                let host = host()?;
                let devices = direction.devices(&host).map_err(|_| {
                    AudioError::Hardware("audio endpoint enumeration failed".into())
                })?;
                exactly_one(devices, |device| match selection {
                    AudioDeviceSelection::LegacyName(name) => device
                        .description()
                        .map(|description| description.name() == name)
                        .map_err(|error| AudioError::Hardware(error.to_string()).into()),
                    AudioDeviceSelection::WindowsEndpoint { wasapi_endpoint_id } => {
                        endpoint_id(device)
                            .map(|id| id == *wasapi_endpoint_id)
                            .map_err(|_| {
                                AudioError::Hardware("audio endpoint identity unavailable".into())
                                    .into()
                            })
                    }
                })
            },
            || {
                #[cfg(test)]
                if let Some(probe) = &self.flight_lookup_probe {
                    return probe(direction, None).map(|()| None);
                }
                Ok(direction.default(&host()?))
            },
        )?
        .ok_or_else(|| {
            direction.configured_error(selection.map(AudioDeviceSelection::configured_value))
        })?;

        let endpoint = endpoint_id(&device)
            .map_err(|_| AudioError::Hardware("audio endpoint identity unavailable".into()))?;
        let claim = self
            .claims
            .reserve_flight(endpoint, direction, incumbent)
            .map_err(|error| {
                AudioError::Hardware(
                    match error {
                        SelectionError::Busy => "audio endpoint is busy",
                        SelectionError::CleanupUnconfirmed => {
                            "audio endpoint cleanup is unconfirmed"
                        }
                        _ => "audio endpoint unavailable",
                    }
                    .into(),
                )
            })?;
        Ok(ClaimedAudioDevice {
            device: Device::from(DeviceInner::Wasapi(device)),
            claim,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires active native Windows capture and render endpoints"]
    fn windows_native_choices_resolve_to_the_observed_wasapi_endpoints() {
        use std::time::Instant;

        let owner = IntegrationAudio::new();
        let mut claims = Vec::new();
        for direction in [AudioDirection::Input, AudioDirection::Output] {
            let started = Instant::now();
            let mut entries = Vec::new();
            let generation = owner
                .choices(direction, &mut |entry| {
                    entries.push(entry);
                    Ok(())
                })
                .expect("enumerate active WASAPI endpoints");
            let size: usize = entries
                .iter()
                .map(|entry| choice_entry_bytes(entry).unwrap())
                .sum();
            println!(
                "{direction:?}: {} choices, {size} bytes, {:?}",
                entries.len(),
                started.elapsed()
            );
            let selected = entries
                .iter()
                .find(|entry| {
                    !entry.is_default
                        && matches!(entry.availability, SettingsChoiceAvailability::Available)
                })
                .or_else(|| {
                    entries.iter().find(|entry| {
                        matches!(entry.availability, SettingsChoiceAvailability::Available)
                    })
                })
                .expect("one supported native endpoint");
            let selection = SettingsSelection {
                id: selected.id.clone(),
                generation,
            };
            let expected = owner
                .snapshot(direction)
                .lock()
                .endpoint(direction, &selection)
                .unwrap();
            let resolved = owner
                .reserve_selection(direction, &selection)
                .expect("exact endpoint reservation");
            let DeviceInner::Wasapi(native) = resolved.device.as_inner();
            assert_eq!(endpoint_id(native).unwrap(), expected);
            assert_eq!(resolved.config.sample_format(), SampleFormat::F32);
            claims.push(resolved.claim);
        }
        for claim in claims {
            claim.finish(true);
        }
    }
    #[test]
    fn windows_endpoint_selection_does_not_pick_a_same_named_replacement() {
        let endpoints = [("a", "Microphone"), ("b", "Microphone"), ("c", "Other")];
        assert_eq!(
            exactly_one(endpoints, |(id, _)| Ok(*id == "b")).unwrap(),
            Some(endpoints[1])
        );
        assert_eq!(
            exactly_one([endpoints[0], endpoints[2]], |(id, _)| Ok(*id == "b")).unwrap(),
            None
        );
        assert!(exactly_one(endpoints, |(_, name)| Ok(*name == "Microphone")).is_err());
        assert_eq!(
            exactly_one(endpoints, |(_, name)| Ok(*name == "Other")).unwrap(),
            Some(endpoints[2])
        );
    }

    #[test]
    fn production_assembly_classifies_complete_inventory_and_invalidates_failures() {
        let rows = [
            Identity {
                endpoint: "a".into(),
                label: "Same".into(),
                name: "Native A".into(),
                is_default: false,
                config: Some((48000, 1)),
            },
            Identity {
                endpoint: "b".into(),
                label: "Same".into(),
                name: "Native B".into(),
                is_default: false,
                config: Some((48000, 1)),
            },
            Identity {
                endpoint: "d".into(),
                label: "Same".into(),
                name: "Native D".into(),
                is_default: false,
                config: Some((48000, 1)),
            },
            Identity {
                endpoint: "c".into(),
                label: "Different".into(),
                name: "Native B".into(),
                is_default: false,
                config: None,
            },
        ];
        let inventory = [
            (&rows[0], SettingsChoiceAvailability::Available),
            (&rows[1], SettingsChoiceAvailability::Available),
            (&rows[2], SettingsChoiceAvailability::Available),
            (&rows[3], SettingsChoiceAvailability::Unavailable),
        ];
        let choices = assemble_choices(AudioDirection::Input, &inventory, 4096).unwrap();
        for (choice, (row, _)) in choices.iter().zip(inventory) {
            assert_eq!(
                choice.saved_selection,
                Some(SavedSelection::WindowsEndpoint {
                    endpoint_id: row.endpoint.clone()
                })
            );
        }
        let without_metadata: usize = choices
            .iter()
            .map(|choice| {
                let mut choice = choice.clone();
                choice.saved_selection = None;
                choice_entry_bytes(&choice).unwrap()
            })
            .sum();
        let mut snapshot = Snapshot::default();
        snapshot.replace(rows.iter());
        let selection = SettingsSelection {
            id: "input-0".into(),
            generation: snapshot.generation.to_string(),
        };
        let mut emitted = Vec::new();
        assert!(publish_choices(
            &mut snapshot,
            assemble_choices(AudioDirection::Input, &inventory, without_metadata)
                .map(|choices| (choices, rows.to_vec())),
            &mut |choice| {
                emitted.push(choice);
                Ok(())
            }
        )
        .is_err());
        assert!(emitted.is_empty());
        assert_eq!(
            snapshot.endpoint(AudioDirection::Input, &selection),
            Err(SelectionError::Stale)
        );
        snapshot.replace(rows.iter());
        let selection = SettingsSelection {
            id: "input-0".into(),
            generation: snapshot.generation.to_string(),
        };
        assert!(publish_choices(
            &mut snapshot,
            Err(SelectionError::Unavailable),
            &mut |_| panic!("incomplete inventory emitted a choice")
        )
        .is_err());
        assert_eq!(
            snapshot.endpoint(AudioDirection::Input, &selection),
            Err(SelectionError::Stale)
        );
        snapshot.replace(rows.iter());
        let selection = SettingsSelection {
            id: "input-0".into(),
            generation: snapshot.generation.to_string(),
        };
        assert!(
            publish_choices(&mut snapshot, Ok((choices, rows.to_vec())), &mut |_| Err(
                SettingsSessionCode::Unavailable
            ))
            .is_err()
        );
        assert_eq!(
            snapshot.endpoint(AudioDirection::Input, &selection),
            Err(SelectionError::Stale)
        );
    }

    #[test]
    fn snapshots_fence_default_and_endpoint_changes_without_matching_by_label() {
        let mut snapshot = Snapshot::default();
        let mut rows = [
            Identity {
                endpoint: "first".into(),
                label: "Microphone".into(),
                name: "Native microphone".into(),
                is_default: true,
                config: Some((48_000, 1)),
            },
            Identity {
                endpoint: "second".into(),
                label: "Microphone".into(),
                name: "Native microphone".into(),
                is_default: false,
                config: Some((48_000, 2)),
            },
        ];
        let initial_generation = snapshot.generation;
        snapshot.replace(rows.iter());
        assert_ne!(snapshot.generation, initial_generation);
        let selection = SettingsSelection {
            id: AudioDirection::Input.choice_id(1),
            generation: snapshot.generation.to_string(),
        };
        assert_eq!(
            snapshot
                .endpoint(AudioDirection::Input, &selection)
                .unwrap(),
            "second"
        );
        assert_eq!(
            snapshot.endpoint(AudioDirection::Output, &selection),
            Err(SelectionError::Unavailable)
        );
        snapshot.replace(rows.iter());
        assert_eq!(snapshot.generation.to_string(), selection.generation);
        rows[0].is_default = false;
        rows[1].is_default = true;
        snapshot.replace(rows.iter());
        assert_eq!(
            snapshot.endpoint(AudioDirection::Input, &selection),
            Err(SelectionError::Stale)
        );
        let previous = snapshot.generation;
        rows[0].name = "renamed".into();
        snapshot.replace(rows.iter());
        assert_ne!(snapshot.generation, previous);
        let previous = snapshot.generation;
        snapshot.replace(rows[0..1].iter());
        assert_ne!(snapshot.generation, previous);
    }

    #[test]
    #[ignore = "requires an operator to disconnect and reconnect a named Windows output"]
    fn windows_native_retained_selections_reject_hotplug_without_retargeting() {
        use std::{
            fs,
            path::PathBuf,
            thread,
            time::{Duration, Instant},
        };

        fn wait_for_signal(directory: &std::path::Path, name: &str) {
            let deadline = Instant::now() + Duration::from_secs(300);
            while !directory.join(name).exists() {
                assert!(
                    Instant::now() < deadline,
                    "operator signal {name} timed out"
                );
                thread::sleep(Duration::from_millis(100));
            }
        }

        fn read_outputs(owner: &IntegrationAudio) -> (String, Vec<SettingsChoice>) {
            let mut entries = Vec::new();
            let generation = owner
                .choices(AudioDirection::Output, &mut |entry| {
                    entries.push(entry);
                    Ok(())
                })
                .expect("enumerate real Windows outputs");
            (generation, entries)
        }

        let label =
            std::env::var("KIKI_AUDIO_TEST_OUTPUT").expect("set the exact Windows output label");
        let signals = PathBuf::from(
            std::env::var_os("KIKI_AUDIO_TEST_SIGNALS")
                .expect("set an empty operator signal directory"),
        );
        assert!(signals.is_absolute() && signals.is_dir());
        assert!(
            fs::read_dir(&signals).unwrap().next().is_none(),
            "use a fresh signal directory"
        );

        let removed_owner = IntegrationAudio::new();
        let surviving_owner = IntegrationAudio::new();
        let (removed_generation, removed_entries) = read_outputs(&removed_owner);
        let (surviving_generation, surviving_entries) = read_outputs(&surviving_owner);
        let chosen: Vec<_> = removed_entries
            .iter()
            .filter(|entry| entry.label == label)
            .collect();
        assert_eq!(
            chosen.len(),
            1,
            "the operator output must be uniquely labelled"
        );
        let removed = SettingsSelection {
            id: chosen[0].id.clone(),
            generation: removed_generation,
        };
        let original_endpoint = removed_owner
            .snapshot(AudioDirection::Output)
            .lock()
            .endpoint(AudioDirection::Output, &removed)
            .unwrap();
        let survivor = surviving_entries
            .iter()
            .find(|entry| {
                entry.label != label
                    && matches!(entry.availability, SettingsChoiceAvailability::Available)
            })
            .expect("one other supported Windows output");
        let surviving = SettingsSelection {
            id: survivor.id.clone(),
            generation: surviving_generation,
        };
        fs::write(signals.join("ready"), b"retained selections prepared").unwrap();
        println!("READY_TO_UNPLUG");
        wait_for_signal(&signals, "unplugged");

        // Resolve directly from the retained selections before any choices refresh.
        assert!(matches!(
            removed_owner.reserve_selection(AudioDirection::Output, &removed),
            Err(SelectionError::Unavailable)
        ));
        assert!(matches!(
            surviving_owner.reserve_selection(AudioDirection::Output, &surviving),
            Err(SelectionError::Stale)
        ));
        let (generation, entries) = read_outputs(&surviving_owner);
        assert!(!entries.iter().any(|entry| entry.label == label));
        let survivor = entries
            .iter()
            .find(|entry| entry.label == survivor.label)
            .expect("the other Windows output remains present");
        let fresh = SettingsSelection {
            id: survivor.id.clone(),
            generation,
        };
        surviving_owner
            .reserve_selection(AudioDirection::Output, &fresh)
            .expect("refreshed surviving output resolves")
            .claim
            .finish(true);
        fs::write(
            signals.join("removed-verified"),
            b"unavailable and stale confirmed",
        )
        .unwrap();
        println!("REMOVAL_VERIFIED");
        wait_for_signal(&signals, "reconnected");

        assert!(matches!(
            removed_owner.reserve_selection(AudioDirection::Output, &removed),
            Err(SelectionError::Stale)
        ));
        let (generation, entries) = read_outputs(&removed_owner);
        let restored = entries
            .iter()
            .find(|entry| entry.label == label)
            .expect("the operator output returned");
        let fresh = SettingsSelection {
            id: restored.id.clone(),
            generation,
        };
        let resolved = removed_owner
            .reserve_selection(AudioDirection::Output, &fresh)
            .expect("fresh selection resolves to restored endpoint");
        let DeviceInner::Wasapi(device) = resolved.device.as_inner();
        assert_eq!(endpoint_id(device).unwrap(), original_endpoint);
        resolved.claim.finish(true);
        fs::write(signals.join("complete"), b"exact endpoint restored").unwrap();
        println!("RECONNECT_VERIFIED");
    }
}
