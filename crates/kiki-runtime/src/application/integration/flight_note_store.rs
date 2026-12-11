//! Retained-note custody and portable transfer for the Integration profile.

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const VERSION: u32 = 1;
const MAX_BYTES: usize = 64 << 20;
const MAX_EPOCH: u64 = (1 << 53) - 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoteRecord {
    pub id: String,
    pub sortie_id: String,
    pub mission_id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub landing_event_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub landing_time_basis: String,
    #[serde(
        default,
        deserialize_with = "decode_note_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub mission_seconds: Option<f64>,
    #[serde(
        default,
        deserialize_with = "decode_note_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub fuel_lb: Option<f64>,
    #[serde(
        default,
        deserialize_with = "decode_note_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub fuel_offset_seconds: Option<f64>,
    #[serde(
        default,
        deserialize_with = "decode_note_number",
        skip_serializing_if = "Option::is_none"
    )]
    pub altitude_ft: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub altitude_reference: String,
}

// Parse the original JSON number for exact cross-codec round trips without
// changing serde_json's float behavior for the rest of the Cargo workspace.
fn decode_note_number<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> Result<Option<f64>, D::Error> {
    let raw = Option::<Box<RawValue>>::deserialize(decoder)?;
    raw.map(|number| {
        let value: f64 = number.get().parse().map_err(serde::de::Error::custom)?;
        if value.is_finite() {
            Ok(value)
        } else {
            Err(serde::de::Error::custom(
                "non-finite flight note observation",
            ))
        }
    })
    .transpose()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    sha256: String,
    payload: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    source: String,
    target: String,
    epoch: u64,
    sorties: Vec<Sortie>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sortie {
    id: String,
    notes: Vec<NoteRecord>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    id: String,
    epoch: u64,
    target: Option<String>,
    imported: Option<String>,
    imported_from: Option<String>,
    pending: bool,
    sorties: Vec<Sortie>,
}

/// One local directory contains the Integration writer's state and lock.
#[derive(Clone)]
pub struct FlightNoteStore {
    dir: PathBuf,
}

impl FlightNoteStore {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn default_profile() -> io::Result<Self> {
        let paths = kiki_core::paths::AppPaths::resolve().map_err(io::Error::other)?;
        Ok(Self::new(paths.config.join("integration-flight-notes")))
    }

    /// Provision the destination identity without enabling writes.
    pub fn provision(&self) -> io::Result<String> {
        fs::create_dir_all(&self.dir)?;
        let _lock = self.lock()?;
        match self.load() {
            Ok(profile) => Ok(profile.id),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let profile = Profile {
                    id: uuid::Uuid::new_v4().simple().to_string(),
                    epoch: 0,
                    target: None,
                    imported: None,
                    imported_from: None,
                    pending: false,
                    sorties: Vec::new(),
                };
                self.persist(&profile)?;
                Ok(profile.id)
            }
            Err(e) => Err(e),
        }
    }

    #[cfg(all(any(windows, target_os = "macos"), feature = "audio-hardware"))]
    pub(crate) fn writer_active(&self) -> bool {
        let Ok(_lock) = self.lock() else {
            return false;
        };
        self.load()
            .is_ok_and(|profile| profile.check_writer().is_ok())
    }

    pub fn import(&self, input: &Path) -> io::Result<String> {
        let envelope: Envelope = serde_json::from_slice(&read_bounded(input)?)?;
        if envelope.version != VERSION || digest(&envelope.payload) != envelope.sha256 {
            return Err(invalid("invalid flight note transfer version or digest"));
        }
        let data: Transfer = serde_json::from_str(&envelope.payload)?;
        data.validate()?;

        let _lock = self.lock()?;
        let mut profile = self.load()?;
        if data.target != profile.id {
            return Err(invalid(
                "flight note transfer is addressed to a different store",
            ));
        }
        if profile.target.is_none() && profile.imported.as_ref() == Some(&envelope.sha256) {
            return Ok(envelope.sha256);
        }
        match profile.target.as_deref() {
            None if profile.epoch == 0 && data.epoch % 2 == 1 => {}
            Some(target)
                if target == data.source && data.epoch > profile.epoch && data.epoch % 2 == 1 => {}
            _ => {
                return Err(invalid(
                    "flight note transfer does not follow this store's custody",
                ))
            }
        }
        if !preserves(&profile.sorties, &data.sorties) {
            return Err(invalid(
                "flight note transfer conflicts with existing records",
            ));
        }
        profile.sorties = data.sorties;
        profile.epoch = data.epoch;
        profile.target = None;
        profile.imported = Some(envelope.sha256.clone());
        profile.imported_from = Some(data.source);
        profile.pending = true;
        self.persist(&profile)?;
        Ok(envelope.sha256)
    }

    /// Inspect staged or retained records without enabling writes.
    pub fn inspect(&self) -> io::Result<serde_json::Value> {
        let _lock = self.lock()?;
        let profile = self.load()?;
        let representative = |offset: usize| {
            let index = profile.sorties.len().checked_sub(offset)?;
            let sortie = &profile.sorties[index];
            let mut notes = sortie.notes.clone();
            order_notes(&mut notes);
            Some(serde_json::json!({"sortie_id":sortie.id,"sample":notes.first()}))
        };
        Ok(serde_json::json!({
            "id": profile.id, "epoch": profile.epoch, "sha256": profile.imported,
            "pending": profile.pending, "writer_active": profile.check_writer().is_ok(),
            "record_count": profile.sorties.iter().map(|sortie| sortie.notes.len()).sum::<usize>(),
            "sortie_count": profile.sorties.len(), "current": representative(1),
            "previous": representative(2),
        }))
    }

    pub fn activate(&self, receipt: &str) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut profile = self.load()?;
        if profile.target.is_some() || profile.imported.as_deref() != Some(receipt) {
            return Err(invalid(
                "flight note activation does not match the staged transfer",
            ));
        }
        if !profile.pending {
            return profile.check_writer();
        }
        profile.pending = false;
        self.persist(&profile)
    }

    /// Retire durably before publishing a reverse transfer. Retrying after an
    /// interrupted file write uses the same retained records and target.
    pub fn export_rollback(&self, output: &Path) -> io::Result<()> {
        let _lock = self.lock()?;
        let mut profile = self.load()?;
        let target = match &profile.target {
            Some(target) => target.clone(),
            None => {
                profile.check_writer()?;
                profile
                    .imported_from
                    .clone()
                    .ok_or_else(|| invalid("missing import source"))?
            }
        };
        let bytes = {
            #[derive(Serialize)]
            struct Outgoing<'a> {
                source: &'a str,
                target: &'a str,
                epoch: u64,
                sorties: &'a [Sortie],
            }
            if profile.epoch >= MAX_EPOCH {
                return Err(invalid("flight note transfer epoch limit reached"));
            }
            let payload = serde_json::to_string(&Outgoing {
                source: &profile.id,
                target: &target,
                epoch: profile.epoch + 1,
                sorties: &profile.sorties,
            })?;
            let envelope = Envelope {
                version: VERSION,
                sha256: digest(&payload),
                payload,
            };
            bounded_json(&envelope)?
        };
        if profile.target.is_none() {
            profile.target = Some(target);
            self.persist(&profile)?;
        }
        let mut file = tempfile::NamedTempFile::new_in(parent(output))?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist_noclobber(output)
            .map_err(|error| error.error)?;
        sync_dir(parent(output))
    }

    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn save(&self, note: NoteRecord) -> io::Result<()> {
        if note.id.is_empty() || note.sortie_id.is_empty() {
            return Err(invalid("missing sortie or note identifier"));
        }
        let _lock = self.lock()?;
        let mut profile = self.load()?;
        profile.check_writer()?;
        if let Some(sortie) = profile
            .sorties
            .iter_mut()
            .find(|sortie| sortie.id == note.sortie_id)
        {
            if let Some(prior) = sortie.notes.iter().find(|prior| prior.id == note.id) {
                return if prior == &note {
                    Ok(())
                } else {
                    Err(invalid("note identifier already in use"))
                };
            }
            sortie.notes.push(note);
            sortie.notes.sort_by(|a, b| a.id.cmp(&b.id));
        } else {
            profile.sorties.push(Sortie {
                id: note.sortie_id.clone(),
                notes: vec![note],
            });
        }
        check_transfer_budget(&profile.sorties, MAX_BYTES)?;
        self.persist(&profile)
    }

    #[cfg(any(
        test,
        all(any(windows, target_os = "macos"), feature = "audio-hardware")
    ))]
    pub(crate) fn query(&self, sortie: &str, previous: bool) -> io::Result<Vec<NoteRecord>> {
        let _lock = self.lock()?;
        let mut profile = self.load()?;
        profile.check_writer()?;
        let position = profile.sorties.iter().position(|saved| saved.id == sortie);
        let index = if previous {
            position.unwrap_or(profile.sorties.len()).checked_sub(1)
        } else {
            position
        };
        let Some(index) = index else {
            return Ok(Vec::new());
        };
        let mut notes = std::mem::take(&mut profile.sorties[index].notes);
        order_notes(&mut notes);
        Ok(notes)
    }

    fn lock(&self) -> io::Result<File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join("writer.lock"))?;
        file.try_lock().map_err(io::Error::from)?;
        Ok(file)
    }

    fn load(&self) -> io::Result<Profile> {
        Ok(serde_json::from_slice(&read_bounded(
            &self.dir.join("records.json"),
        )?)?)
    }

    fn persist(&self, profile: &Profile) -> io::Result<()> {
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(&bounded_json(profile)?)?;
        file.as_file().sync_all()?;
        persist_profile(file, &self.dir.join("records.json"))
    }
}

impl Profile {
    fn check_writer(&self) -> io::Result<()> {
        if self.epoch == 0 || self.target.is_some() || self.pending {
            return Err(io::Error::other(
                "Integration flight note writer is inactive",
            ));
        }
        Ok(())
    }
}

impl Transfer {
    fn validate(&self) -> io::Result<()> {
        fn identity(id: &str) -> bool {
            id.len() == 32
                && id
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }

        if !identity(&self.source)
            || !identity(&self.target)
            || self.source == self.target
            || self.epoch == 0
            || self.epoch > MAX_EPOCH
        {
            return Err(invalid("invalid flight note transfer header"));
        }
        let mut sorties = std::collections::HashSet::new();
        for sortie in &self.sorties {
            if sortie.id.is_empty() || !sorties.insert(&sortie.id) || sortie.notes.is_empty() {
                return Err(invalid("invalid sortie order in flight note transfer"));
            }
            let mut notes = std::collections::HashSet::new();
            for note in &sortie.notes {
                if note.id.is_empty() || note.sortie_id != sortie.id || !notes.insert(&note.id) {
                    return Err(invalid("invalid record identity in flight note transfer"));
                }
            }
        }
        check_transfer_budget(&self.sorties, MAX_BYTES)
    }
}

fn preserves(retained: &[Sortie], imported: &[Sortie]) -> bool {
    retained.len() <= imported.len()
        && retained.iter().zip(imported).all(|(old, new)| {
            let notes: std::collections::HashMap<_, _> =
                new.notes.iter().map(|note| (&note.id, note)).collect();
            old.id == new.id
                && old
                    .notes
                    .iter()
                    .all(|note| notes.get(&note.id) == Some(&note))
        })
}

// Budget both JSON layers across both codecs. The fixed portions cover field
// names, delimiters, numbers, and custody metadata.
fn check_transfer_budget(sorties: &[Sortie], limit: usize) -> io::Result<()> {
    let mut bytes = 4096usize;
    for sortie in sorties {
        bytes = bytes.saturating_add(128 + 12 * sortie.id.len());
        for note in &sortie.notes {
            let strings = [
                &note.id,
                &note.sortie_id,
                &note.mission_id,
                &note.kind,
                &note.text,
                &note.landing_event_id,
                &note.landing_time_basis,
                &note.altitude_reference,
            ];
            let string_bytes: usize = strings.iter().map(|value| value.len()).sum();
            bytes = bytes.saturating_add(1024 + 12 * string_bytes);
        }
        if bytes > limit {
            return Err(invalid(
                "flight note history exceeds the portable transfer budget",
            ));
        }
    }
    Ok(())
}

fn order_notes(notes: &mut [NoteRecord]) {
    // The legacy cursor was key-ordered before the stable mission-time sort.
    notes.sort_by(|a, b| match (a.mission_seconds, b.mission_seconds) {
        (Some(a_time), Some(b_time)) => a_time
            .partial_cmp(&b_time)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.id.cmp(&b.id),
    });
}

#[cfg(windows)]
fn persist_profile(file: tempfile::NamedTempFile, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        core::PCWSTR,
        Win32::Storage::FileSystem::{
            MoveFileExW, SetFileAttributesW, FILE_ATTRIBUTE_NORMAL, MOVEFILE_REPLACE_EXISTING,
            MOVEFILE_WRITE_THROUGH,
        },
    };

    let source = file.into_temp_path();
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let source_wide = wide(&source);
    let target_wide = wide(target);
    // Both pointers refer to live NUL-terminated UTF-16 buffers for the call.
    // The rename must finish before exporting evidence that enables the peer.
    unsafe {
        SetFileAttributesW(PCWSTR(source_wide.as_ptr()), FILE_ATTRIBUTE_NORMAL)
            .map_err(io::Error::other)?;
        MoveFileExW(
            PCWSTR(source_wide.as_ptr()),
            PCWSTR(target_wide.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(io::Error::other)
}

#[cfg(not(windows))]
fn persist_profile(file: tempfile::NamedTempFile, target: &Path) -> io::Result<()> {
    file.persist(target).map_err(|error| error.error)?;
    sync_dir(parent(target))
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn digest(payload: &str) -> String {
    format!("{:x}", Sha256::digest(payload.as_bytes()))
}

fn read_bounded(path: &Path) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid("flight note transfer exceeds the supported size"));
    }
    Ok(bytes)
}

fn bounded_json(value: &impl Serialize) -> io::Result<Vec<u8>> {
    let bytes = serde_json::to_vec(value)?;
    if bytes.len() > MAX_BYTES {
        return Err(invalid("flight note transfer exceeds the supported size"));
    }
    Ok(bytes)
}

fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = "4a8030405060708090a0b0c0d0e0f002";
    const TARGET: &str = "4a8030405060708090a0b0c0d0e0f001";
    const FIXTURE: &[u8] =
        include_bytes!("../../../../../contracts/fixtures/flight-note-transfer-v1.json");

    #[test]
    fn import_is_atomic_idempotent_and_scoped_to_the_destination() {
        let source = tempfile::tempdir().unwrap();
        let destination = tempfile::tempdir().unwrap();
        let store = FlightNoteStore::new(destination.path().to_path_buf());
        let file = source.path().join("export.json");
        assert!(store.provision().is_ok());
        let fresh = store.load().unwrap();
        assert!(store
            .save(NoteRecord {
                id: "new".into(),
                sortie_id: "new".into(),
                ..NoteRecord::default()
            })
            .is_err());
        fs::write(&file, FIXTURE).unwrap();
        assert!(store.import(&file).is_err());
        let profile = Profile {
            id: TARGET.to_owned(),
            ..fresh
        };
        store.persist(&profile).unwrap();
        fs::write(&file, &FIXTURE[..FIXTURE.len() - 7]).unwrap();
        assert!(store.import(&file).is_err());
        assert_eq!(store.load().unwrap().epoch, 0);
        fs::write(&file, FIXTURE).unwrap();

        let lock = store.lock().unwrap();
        assert!(store.import(&file).is_err());
        drop(lock);
        let receipt = store.import(&file).unwrap();
        assert_eq!(store.import(&file).unwrap(), receipt);
        let staged = store.inspect().unwrap();
        assert_eq!(staged["sha256"], receipt);
        assert_eq!(staged["record_count"], 2);
        assert_eq!(staged["previous"]["sortie_id"], "fixture-first");
        assert_eq!(staged["writer_active"], false);
        assert!(store.query("fixture-second", false).is_err());
        assert!(store.activate("wrong").is_err());
        store.activate(&receipt).unwrap();
        let old = store.query("fixture-second", true).unwrap();
        assert_eq!(old[0].text, "α <&> \u{2028}\r\n");
        assert_eq!(old[0].mission_seconds, Some(2.1234567890123457));
        let landing = store.query("fixture-second", false).unwrap();
        assert_eq!(landing[0].fuel_offset_seconds, Some(-0.125));
        let mut conflict = landing[0].clone();
        conflict.text = "conflict".into();
        assert!(store.save(conflict).is_err());

        let record = NoteRecord {
            id: "new".into(),
            sortie_id: "new".into(),
            mission_id: "synthetic".into(),
            kind: "bookmark".into(),
            ..NoteRecord::default()
        };
        store.save(record.clone()).unwrap();
        assert_eq!(store.import(&file).unwrap(), receipt);
        assert_eq!(store.query("new", false).unwrap(), vec![record.clone()]);

        assert!(store.export_rollback(&file).is_err());
        assert!(store.save(record).is_err());
        let rollback = source.path().join("rollback.json");
        store.export_rollback(&rollback).unwrap();
        let transfer: Envelope = serde_json::from_slice(&fs::read(&rollback).unwrap()).unwrap();
        assert_eq!(digest(&transfer.payload), transfer.sha256);
        let payload: Transfer = serde_json::from_str(&transfer.payload).unwrap();
        assert_eq!(
            (
                payload.source.as_str(),
                payload.target.as_str(),
                payload.epoch
            ),
            (TARGET, SOURCE, 2)
        );
        assert_eq!(payload.sorties.len(), 3);
        assert!(store.import(&file).is_err());
        assert!(store.activate(&receipt).is_err());

        let fresh_destination = tempfile::tempdir().unwrap();
        let empty = FlightNoteStore::new(fresh_destination.path().to_path_buf());
        let target = empty.provision().unwrap();
        let payload = serde_json::to_string(&Transfer {
            source: SOURCE.into(),
            target,
            epoch: 3,
            sorties: payload.sorties,
        })
        .unwrap();
        let forward = Envelope {
            version: VERSION,
            sha256: digest(&payload),
            payload,
        };
        fs::write(&rollback, serde_json::to_vec(&forward).unwrap()).unwrap();
        assert_eq!(empty.import(&rollback).unwrap(), forward.sha256);
        assert_eq!(empty.inspect().unwrap()["record_count"], 3);

        let mut next: Transfer = serde_json::from_str(&forward.payload).unwrap();
        next.target = TARGET.into();
        next.epoch = 5;
        let payload = serde_json::to_string(&next).unwrap();
        let return_to_first = Envelope {
            version: VERSION,
            sha256: digest(&payload),
            payload,
        };
        fs::write(&rollback, serde_json::to_vec(&return_to_first).unwrap()).unwrap();
        let receipt = store.import(&rollback).unwrap();
        assert_eq!(receipt, return_to_first.sha256);
        assert_eq!(store.inspect().unwrap()["epoch"], 5);
        assert!(store.query("new", false).is_err());
        store.activate(&receipt).unwrap();
        assert_eq!(store.query("new", false).unwrap().len(), 1);
    }

    #[test]
    fn escaping_heavy_history_has_budget_for_reverse_encoding() {
        let limit = 64 * 1024;
        let note = NoteRecord {
            id: "escaped".into(),
            sortie_id: "sortie".into(),
            text: ["\\", "\""].concat().repeat(2400),
            ..NoteRecord::default()
        };
        let mut transfer = Transfer {
            source: SOURCE.into(),
            target: TARGET.into(),
            epoch: 2,
            sorties: vec![Sortie {
                id: "sortie".into(),
                notes: vec![note],
            }],
        };
        check_transfer_budget(&transfer.sorties, limit).unwrap();
        let payload = serde_json::to_string(&transfer).unwrap();
        let encoded = serde_json::to_vec(&Envelope {
            version: VERSION,
            sha256: digest(&payload),
            payload,
        })
        .unwrap();
        assert!(encoded.len() <= limit);
        let envelope: Envelope = serde_json::from_slice(&encoded).unwrap();
        let decoded: Transfer = serde_json::from_str(&envelope.payload).unwrap();
        assert_eq!(decoded.sorties[0].notes, transfer.sorties[0].notes);
        transfer.sorties[0].notes[0]
            .text
            .push_str(&"\\".repeat(500));
        assert!(check_transfer_budget(&transfer.sorties, limit).is_err());
    }
}
