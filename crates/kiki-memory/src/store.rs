use crate::{error::require, MemoryError, Result};
use crate::{
    fingerprint,
    git::{replace_detail, Git, Receipt},
    is_revision, parse_detail, valid_turn, Admission, Candidate, Config, Observation, Snapshot,
    CANDIDATE_ID, ISSUE,
};
use chrono::Utc;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_QUEUE: usize = 32;
const MAX_ATTEMPTS: u8 = 3;
const MAX_OBSERVATIONS: usize = 64;
const FORMAT: &str = "kiki-memory/1";
const RESERVATION_FORMAT: &str = "kiki-memory-reservation/1";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Queued,
    Reconciling,
    Published,
    HeldStale,
    HeldInvalid,
    HeldIdConflict,
    HeldNoChange,
    Unavailable,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
struct Record {
    #[serde(flatten)]
    candidate: Candidate,
    observed_turn: Observation,
    state: State,
    attempts: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unconfirmed_revision: Option<String>,
}

#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
struct Data {
    scope: String,
    #[serde(default)]
    refresh: String,
    #[serde(default)]
    snapshot: Option<Snapshot>,
    observations: Vec<Observation>,
    records: BTreeMap<String, Record>,
    pending: BTreeSet<String>,
}

impl Data {
    fn validate(&self, config: &Config) -> Result<()> {
        require!(
            self.scope == config.scope(),
            MemoryError::Conflict("memory state belongs to a different repository, branch or path")
        );
        require!(
            self.pending.len() <= MAX_QUEUE,
            MemoryError::InvalidData("invalid migrated memory queue length")
        );
        let mut observed_ids = BTreeSet::new();
        for observation in &self.observations {
            require!(
                observed_ids.insert(&observation.id),
                MemoryError::Conflict("duplicate memory observation ID")
            );
            validate_observation(config, observation)?;
        }
        if let Some(snapshot) = &self.snapshot {
            validate_snapshot(config, snapshot)?;
        }
        let mut provenance: BTreeMap<_, _> = self
            .observations
            .iter()
            .map(|observation| (&observation.id, observation))
            .collect();
        for (id, record) in &self.records {
            validate_candidate(&record.candidate)?;
            validate_observation(config, &record.observed_turn)?;
            if let Some(existing) =
                provenance.insert(&record.observed_turn.id, &record.observed_turn)
            {
                require!(
                    existing == &record.observed_turn,
                    MemoryError::Conflict("conflicting memory observation provenance")
                );
            }
            require!(
                id == &record.candidate.id
                    && record.candidate.source == record.observed_turn.id
                    && record.candidate.base == record.observed_turn.snapshot.revision
                    && self.pending.contains(id) == record.is_pending()
                    && record.attempts <= MAX_ATTEMPTS
                    && record.revision.as_deref().is_none_or(is_revision)
                    && record
                        .unconfirmed_revision
                        .as_deref()
                        .is_none_or(is_revision)
                    && (record.state != State::Published || record.revision.is_some()),
                MemoryError::InvalidRecord { id: id.clone() }
            );
        }
        require!(
            self.pending.iter().all(|id| self.records.contains_key(id)),
            MemoryError::InvalidData("memory queue references a missing candidate")
        );
        Ok(())
    }
}

impl Record {
    fn is_pending(&self) -> bool {
        matches!(self.state, State::Queued | State::Reconciling)
    }

    fn finish(&mut self, state: State, revision: Option<String>) {
        self.state = state;
        self.revision = revision;
        if !matches!(state, State::Unavailable | State::HeldIdConflict) {
            self.unconfirmed_revision = None;
        }
    }

    fn record_push_intent(
        &mut self,
        revision: String,
        save: impl FnOnce(Record) -> Result<()>,
    ) -> Result<()> {
        let mut intent = self.clone();
        intent.unconfirmed_revision = Some(revision);
        intent.state = State::Reconciling;
        intent.attempts += 1;
        save(intent.clone())?;
        *self = intent;
        Ok(())
    }

    fn unavailable(&mut self) {
        if self.attempts >= MAX_ATTEMPTS {
            self.finish(State::Unavailable, None);
        } else {
            self.attempts += 1;
            // A queued record with an earlier uncertain push retains the
            // operator's retry until a new intent is recorded or attempts expire.
            if self.state != State::Queued || self.unconfirmed_revision.is_none() {
                self.state = State::Reconciling;
            }
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    format: String,
    transfer_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent_transfer_id: Option<String>,
    digest: String,
    /// SHA-256 covers this exact UTF-8 payload, independent of language encoders.
    payload: String,
}

#[derive(Deserialize, Serialize)]
struct Store {
    format: String,
    imported: Option<Import>,
    released: Option<String>,
    data: Data,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    format: String,
    scope: String,
    transfer_id: String,
    digest: String,
}

impl Reservation {
    fn valid_for(&self, scope: &str) -> bool {
        self.format == RESERVATION_FORMAT
            && self.scope == scope
            && valid_transfer_id(&self.transfer_id)
            && self.digest == fingerprint(&[&self.scope, &self.transfer_id])
    }
}

#[derive(Deserialize, Serialize)]
struct Import {
    id: String,
    digest: String,
}

#[derive(Serialize)]
pub struct Status {
    refresh: String,
    snapshot: Option<Snapshot>,
    pending: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    snapshot_age_seconds: Option<i64>,
    auto_publish: bool,
    publication: &'static str,
    custody_released: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    candidate: Option<Record>,
}

pub struct Queue(Config);

impl Queue {
    pub fn new(config: Config) -> Self {
        Self(config)
    }

    pub fn initialize(&self) -> Result<()> {
        let _lock = lock(&self.0.state_file)?;
        require!(
            !exists(&self.0.state_file)?,
            MemoryError::Conflict("memory state already exists")
        );
        require!(
            !exists(&suffix(&self.0.state_file, ".import"))?,
            MemoryError::Custody("this memory state is reserved for import")
        );
        self.save(&Store {
            format: FORMAT.to_owned(),
            imported: None,
            released: None,
            data: Data {
                scope: self.0.scope(),
                refresh: "waiting".to_owned(),
                snapshot: None,
                observations: Vec::new(),
                records: BTreeMap::new(),
                pending: BTreeSet::new(),
            },
        })
    }

    pub fn prepare_import(&self) -> Result<Reservation> {
        let _lock = lock(&self.0.state_file)?;
        require!(
            !exists(&self.0.state_file)?,
            MemoryError::Conflict("memory state already exists")
        );
        let path = suffix(&self.0.state_file, ".import");
        let scope = self.0.scope();
        if exists(&path)? {
            let reservation: Reservation = read(&path)?;
            require!(
                reservation.valid_for(&scope),
                MemoryError::Custody("invalid memory import reservation for this scope")
            );
            return Ok(reservation);
        }
        let transfer_id = uuid::Uuid::new_v4().simple().to_string();
        let reservation = Reservation {
            format: RESERVATION_FORMAT.to_owned(),
            digest: fingerprint(&[&scope, &transfer_id]),
            scope,
            transfer_id,
        };
        write(&path, &reservation, false)?;
        Ok(reservation)
    }

    pub fn import(&self, path: &Path) -> Result<()> {
        let transfer: Transfer = read(path)?;
        require!(
            transfer.format == FORMAT && valid_transfer_id(&transfer.transfer_id),
            MemoryError::InvalidData("unsupported memory transfer")
        );
        require!(
            transfer.parent_transfer_id.is_none(),
            MemoryError::Custody("reverse transfer belongs to the frozen Go queue")
        );
        require!(
            transfer.digest == digest(&transfer.payload),
            MemoryError::InvalidData("memory transfer digest mismatch")
        );
        let data: Data = serde_json::from_str(&transfer.payload)
            .map_err(|error| MemoryError::json_file("decode memory transfer data", path, error))?;
        data.validate(&self.0)?;
        let _lock = lock(&self.0.state_file)?;
        if exists(&self.0.state_file)? {
            let existing = self.load()?;
            if existing.imported.as_ref().is_some_and(|entry| {
                entry.id == transfer.transfer_id && entry.digest == transfer.digest
            }) {
                return Ok(());
            }
            return Err(MemoryError::Conflict(
                "memory import conflicts with existing queue state",
            ));
        }
        let reservation: Reservation = read(&suffix(&self.0.state_file, ".import"))
            .map_err(|error| MemoryError::ReservationRequired(Box::new(error)))?;
        require!(
            reservation.valid_for(&data.scope) && reservation.transfer_id == transfer.transfer_id,
            MemoryError::Custody("memory transfer belongs to a different destination reservation")
        );
        self.save(&Store {
            format: FORMAT.to_owned(),
            imported: Some(Import {
                id: transfer.transfer_id,
                digest: transfer.digest,
            }),
            released: None,
            data,
        })
    }

    /// Persist the stopped state before writing the transferable copy.
    pub fn release(&self, path: &Path, transfer_id: String) -> Result<()> {
        require!(
            valid_transfer_id(&transfer_id),
            MemoryError::InvalidData(
                "memory transfer ID must contain 32 lowercase hexadecimal digits"
            )
        );
        let _lock = lock(&self.0.state_file)?;
        let mut store = self.load()?;
        let imported = store.imported.as_ref().ok_or(MemoryError::Custody(
            "reverse transfer requires an imported Go queue",
        ))?;
        require!(
            imported.id != transfer_id,
            MemoryError::Custody("reverse transfer requires a new ID")
        );
        if let Some(released) = &store.released {
            require!(
                released == &transfer_id,
                MemoryError::Custody("memory queue was released under another transfer ID")
            );
        }
        let newly_released = store.released.is_none();
        if newly_released {
            let capture = Capture::new(&self.0);
            let _capture_lock = capture.lock()?;
            let captured = capture.load()?;
            store.data.observations =
                combine_observations(store.data.observations, captured.observations.into())?;
            if let Some(snapshot) = captured.snapshot.filter(|snapshot| {
                store
                    .data
                    .snapshot
                    .as_ref()
                    .is_none_or(|old| snapshot.accepted_at > old.accepted_at)
            }) {
                store.data.snapshot = Some(snapshot);
                store.data.refresh = "available".to_owned();
            }
        }
        let payload = serde_json::to_string(&store.data).map_err(|source| MemoryError::Json {
            operation: "encode memory transfer data",
            source,
        })?;
        let transfer = Transfer {
            format: FORMAT.to_owned(),
            transfer_id: transfer_id.clone(),
            parent_transfer_id: Some(imported.id.clone()),
            digest: digest(&payload),
            payload,
        };
        let portable_bytes = encoded(&transfer)?;
        if newly_released {
            store.released = Some(transfer_id);
            self.save(&store)?;
        }
        write_bytes(path, &portable_bytes, false)
    }

    pub fn status(&self, id: Option<&str>) -> Result<Status> {
        let store = self.load()?;
        let data = store.data;
        let captured = Capture::new(&self.0).load()?;
        let (refresh, snapshot) = match captured.refresh {
            Some(refresh) => (refresh.as_str().to_owned(), captured.snapshot),
            None => (
                data.refresh,
                data.snapshot
                    .into_iter()
                    .chain(captured.snapshot)
                    .max_by_key(|snapshot| snapshot.accepted_at),
            ),
        };
        let snapshot_age_seconds = snapshot
            .as_ref()
            .map(|snapshot| (Utc::now() - snapshot.accepted_at).num_seconds().max(0));
        let candidate = id
            .map(|id| {
                data.records
                    .get(id)
                    .cloned()
                    .ok_or_else(|| MemoryError::CandidateNotFound { id: id.to_owned() })
            })
            .transpose()?;
        Ok(Status {
            refresh,
            snapshot,
            snapshot_age_seconds,
            pending: data.pending.len(),
            auto_publish: false,
            publication: if self.0.publisher.is_some() {
                "manual reconciliation required"
            } else {
                "publisher disabled"
            },
            custody_released: store.released.is_some(),
            candidate,
        })
    }

    pub fn observations(&self) -> Result<Vec<Observation>> {
        combine_observations(
            self.load()?.data.observations,
            Capture::new(&self.0).observations()?,
        )
    }

    pub fn submit(&self, candidate: Candidate) -> Result<()> {
        validate_candidate(&candidate)?;
        let _lock = lock(&self.0.state_file)?;
        let mut store = self.active()?;
        let data = &mut store.data;
        if let Some(record) = data.records.get(&candidate.id) {
            require!(
                record.candidate == candidate,
                MemoryError::Conflict("candidate ID already binds different input")
            );
            return Ok(());
        }
        require!(
            data.pending.len() < MAX_QUEUE,
            MemoryError::Conflict("memory candidate queue is full")
        );
        let observations = Capture::new(&self.0).observations()?;
        let observed_turn = data
            .observations
            .iter()
            .chain(&observations)
            .find(|observation| observation.id == candidate.source)
            .cloned()
            .ok_or(MemoryError::InvalidData(
                "candidate source must identify a retained turn",
            ))?;
        require!(
            candidate.base == observed_turn.snapshot.revision,
            MemoryError::Conflict(
                "candidate base does not match the source turn's observed revision"
            )
        );
        data.pending.insert(candidate.id.clone());
        data.records.insert(
            candidate.id.clone(),
            Record {
                candidate,
                observed_turn,
                state: State::Queued,
                attempts: 0,
                revision: None,
                unconfirmed_revision: None,
            },
        );
        self.save(&store)
    }

    pub fn retry(&self, id: &str) -> Result<()> {
        let _lock = lock(&self.0.state_file)?;
        let mut store = self.active()?;
        let data = &mut store.data;
        let record = data
            .records
            .get_mut(id)
            .ok_or_else(|| MemoryError::CandidateNotFound { id: id.to_owned() })?;
        require!(
            record.state == State::Unavailable,
            MemoryError::Conflict("only unavailable candidates can be retried")
        );
        require!(
            data.pending.len() < MAX_QUEUE,
            MemoryError::Conflict("memory candidate queue is full")
        );
        data.pending.insert(id.to_owned());
        record.state = State::Queued;
        record.attempts = 0;
        self.save(&store)
    }

    pub async fn reconcile_once(&self) -> Result<Status> {
        let _lock = lock(&self.0.state_file)?;
        let mut store = self.active()?;
        require!(self.0.publisher.is_some(), MemoryError::PublisherDisabled);
        let Some(id) = store.data.pending.first().cloned() else {
            return self.status(None);
        };
        let mut record = store.data.records[&id].clone();
        let attempts_before = record.attempts;
        match self.reconcile(&mut store, &mut record).await {
            Ok(()) => {}
            Err(error) => {
                // If intent reached disk, the remote can have accepted it.
                // Never clear that uncertainty or push again during this cycle.
                if record.attempts == attempts_before {
                    record.unavailable();
                }
                self.settle(&mut store, record)?;
                return Err(MemoryError::Unsettled {
                    id,
                    source: Box::new(error),
                });
            }
        }
        self.settle(&mut store, record)?;
        self.status(Some(&id))
    }

    async fn reconcile(&self, store: &mut Store, record: &mut Record) -> Result<()> {
        let git = Git::open(&self.0, Duration::from_secs(60)).await?;
        let head = git
            .fetch(
                store
                    .data
                    .snapshot
                    .as_ref()
                    .map(|snapshot| snapshot.revision.as_str()),
            )
            .await?;
        match git.receipt(&head, &record.candidate).await? {
            Receipt::Found(revision) => {
                record.finish(State::Published, Some(revision));
                return Ok(());
            }
            Receipt::Conflict => {
                record.finish(State::HeldIdConflict, None);
                return Ok(());
            }
            Receipt::Missing => {}
        }
        if head != record.candidate.base {
            record.finish(State::HeldStale, Some(head));
            return Ok(());
        }
        let Some(markdown) = git.markdown(&head).await? else {
            store.data.refresh = "invalid_snapshot".to_owned();
            record.finish(State::HeldInvalid, Some(head));
            return Ok(());
        };
        let Some(detail) = parse_detail(&markdown) else {
            store.data.refresh = "invalid_snapshot".to_owned();
            record.finish(State::HeldInvalid, Some(head));
            return Ok(());
        };
        store.data.refresh = "available".to_owned();
        store.data.snapshot = Some(git.snapshot(head.clone(), detail));
        if detail == record.candidate.detail {
            record.finish(State::HeldNoChange, Some(head));
            return Ok(());
        }
        if record.attempts >= MAX_ATTEMPTS {
            record.finish(State::Unavailable, None);
            return Ok(());
        }
        if record.unconfirmed_revision.is_some() && record.state != State::Queued {
            // Successful fetch and absence of the exact receipt still leave a
            // previously dispatched push uncertain until an explicit retry.
            record.finish(State::Unavailable, None);
            return Ok(());
        }
        let Some(updated) = replace_detail(&markdown, detail, record.candidate.detail) else {
            record.finish(State::HeldInvalid, Some(head));
            return Ok(());
        };
        let revision = git.commit(&record.candidate, &updated).await?;
        record.record_push_intent(revision.clone(), |intent| self.settle(store, intent))?;
        git.push(&head, &revision).await?;
        let accepted = git.fetch(Some(&head)).await?;
        match git.receipt(&accepted, &record.candidate).await? {
            Receipt::Found(confirmed) => record.finish(State::Published, Some(confirmed)),
            Receipt::Conflict => record.finish(State::HeldIdConflict, None),
            Receipt::Missing => return Err(MemoryError::MissingReceipt),
        }
        Ok(())
    }

    fn settle(&self, store: &mut Store, record: Record) -> Result<()> {
        let id = record.candidate.id.clone();
        if !record.is_pending() {
            store.data.pending.remove(&id);
        }
        store.data.records.insert(id, record);
        self.save(store)
    }

    fn active(&self) -> Result<Store> {
        let store = self.load()?;
        require!(
            store.released.is_none(),
            MemoryError::Custody("memory queue custody has been released")
        );
        Ok(store)
    }

    fn load(&self) -> Result<Store> {
        let store: Store = read(&self.0.state_file)
            .map_err(|error| MemoryError::QueueUnavailable(Box::new(error)))?;
        require!(
            store.format == FORMAT,
            MemoryError::InvalidData("unsupported native memory queue version")
        );
        require!(
            store.data.scope == self.0.scope(),
            MemoryError::Conflict("memory state belongs to a different repository, branch or path")
        );
        Ok(store)
    }

    fn save(&self, store: &Store) -> Result<()> {
        write(&self.0.state_file, store, true)
    }
}

#[derive(Clone)]
pub struct Capture {
    path: PathBuf,
    queue: PathBuf,
    scope: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Refresh {
    Available,
    InvalidSnapshot,
    Unavailable,
}

impl Refresh {
    fn as_str(self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::InvalidSnapshot => "invalid_snapshot",
            Self::Unavailable => "unavailable",
        }
    }
}

#[derive(Deserialize, Serialize)]
struct CaptureData {
    scope: String,
    snapshot: Option<Snapshot>,
    refresh: Option<Refresh>,
    observations: VecDeque<Observation>,
}

impl Capture {
    fn lock(&self) -> Result<File> {
        let file = lock_file(&self.path)?;
        file.lock()
            .map_err(|error| MemoryError::io("lock memory capture", &self.path, error))?;
        Ok(file)
    }

    pub fn new(config: &Config) -> Self {
        Self {
            path: suffix(&config.state_file, ".capture"),
            queue: config.state_file.clone(),
            scope: config.scope(),
        }
    }

    pub fn snapshot(&self) -> Result<Option<Snapshot>> {
        Ok(self.load()?.snapshot)
    }

    pub fn accept_snapshot(&self, previous: Option<&Snapshot>, snapshot: Snapshot) -> Result<()> {
        let _lock = self.lock()?;
        let mut data = self.load()?;
        require!(
            data.snapshot.as_ref() == previous,
            MemoryError::Conflict("memory snapshot changed during refresh")
        );
        data.snapshot = Some(snapshot);
        data.refresh = Some(Refresh::Available);
        write(&self.path, &data, true)
    }

    pub fn record_refresh_failure(
        &self,
        previous: Option<&Snapshot>,
        error: &MemoryError,
    ) -> Result<()> {
        let _lock = self.lock()?;
        let mut data = self.load()?;
        require!(
            data.snapshot.as_ref() == previous,
            MemoryError::Conflict("memory snapshot changed during refresh")
        );
        data.refresh = Some(match error {
            MemoryError::InvalidSnapshot => Refresh::InvalidSnapshot,
            _ => Refresh::Unavailable,
        });
        write(&self.path, &data, true)
    }

    pub fn observe(&self, admission: Admission, snapshot: Snapshot) -> Result<()> {
        let id = admission.observation_id();
        require!(
            admission.valid() && is_revision(&snapshot.revision),
            MemoryError::InvalidData("invalid native memory observation")
        );
        let _lock = self.lock()?;
        let mut data = self.load()?;
        if let Some(existing) = data.observations.iter().find(|entry| entry.id == id) {
            require!(
                existing.snapshot == snapshot && existing.admission.as_ref() == Some(&admission),
                MemoryError::Conflict("conflicting memory observation")
            );
            return Ok(());
        }
        data.observations.push_front(Observation {
            id,
            snapshot,
            observed_at: Utc::now(),
            admission: Some(admission),
        });
        data.observations.truncate(MAX_OBSERVATIONS);
        write(&self.path, &data, true)
    }

    fn observations(&self) -> Result<Vec<Observation>> {
        Ok(self.load()?.observations.into())
    }

    fn load(&self) -> Result<CaptureData> {
        let mut data = if exists(&self.path)? {
            read::<CaptureData>(&self.path)?
        } else {
            CaptureData {
                scope: self.scope.clone(),
                snapshot: None,
                refresh: None,
                observations: VecDeque::new(),
            }
        };
        require!(
            data.scope == self.scope,
            MemoryError::Conflict("memory capture belongs to another scope")
        );
        if data.snapshot.is_none() && exists(&self.queue)? {
            let store: Store = read(&self.queue)?;
            require!(
                store.format == FORMAT && store.data.scope == self.scope,
                MemoryError::Conflict("memory queue belongs to another scope or version")
            );
            data.snapshot = store.data.snapshot;
        }
        Ok(data)
    }
}

fn combine_observations(
    legacy: Vec<Observation>,
    native: Vec<Observation>,
) -> Result<Vec<Observation>> {
    let mut by_id = BTreeMap::new();
    for observation in legacy.into_iter().chain(native) {
        if let Some(existing) = by_id.insert(observation.id.clone(), observation.clone()) {
            require!(
                existing == observation,
                MemoryError::Conflict("conflicting memory observation")
            );
        }
    }
    let mut observations: Vec<_> = by_id.into_values().collect();
    observations.sort_by_key(|observation| std::cmp::Reverse(observation.observed_at));
    Ok(observations)
}

fn validate_candidate(candidate: &Candidate) -> Result<()> {
    require!(
        CANDIDATE_ID.is_match(&candidate.id)
            && is_revision(&candidate.base)
            && ISSUE.is_match(&candidate.issue)
            && valid_source(&candidate.source),
        MemoryError::InvalidData(
            "candidate requires a stable ID, full base revision, observed source and GitHub issue URL"
        )
    );
    Ok(())
}

fn validate_observation(config: &Config, observation: &Observation) -> Result<()> {
    require!(
        match &observation.admission {
            Some(admission) => admission.valid() && admission.observation_id() == observation.id,
            None => observation.id.strip_prefix("turn-").is_some_and(valid_turn),
        },
        MemoryError::InvalidData("invalid memory observation source")
    );
    validate_snapshot(config, &observation.snapshot)
}

fn validate_snapshot(config: &Config, snapshot: &Snapshot) -> Result<()> {
    require!(
        snapshot.path == config.path && is_revision(&snapshot.revision),
        MemoryError::InvalidData("invalid memory snapshot")
    );
    Ok(())
}

fn valid_source(id: &str) -> bool {
    if let Some(sequence) = id.strip_prefix("turn-") {
        return valid_turn(sequence);
    }
    id.strip_prefix("native-v1-")
        .is_some_and(|digest| digest.len() == 64 && lowercase_hex(digest))
}

fn valid_transfer_id(id: &str) -> bool {
    id.len() == 32 && lowercase_hex(id)
}

fn lowercase_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn digest(payload: &str) -> String {
    hex::encode(Sha256::digest(payload.as_bytes()))
}

fn suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

fn lock(path: &Path) -> Result<File> {
    let file = lock_file(path)?;
    file.try_lock().map_err(|source| MemoryError::Busy {
        path: path.to_owned(),
        source,
    })?;
    Ok(file)
}

fn lock_file(path: &Path) -> Result<File> {
    let path = suffix(path, ".lock");
    let parent = path.parent().ok_or(MemoryError::InvalidData(
        "memory state must name a directory",
    ))?;
    fs::create_dir_all(parent)
        .map_err(|error| MemoryError::io("create memory state directory", parent, error))?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|error| MemoryError::io("open memory state lock", &path, error))?;
    Ok(file)
}

fn exists(path: &Path) -> Result<bool> {
    path.try_exists()
        .map_err(|error| MemoryError::io("inspect memory path", path, error))
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let file =
        File::open(path).map_err(|error| MemoryError::io("open memory data", path, error))?;
    require!(
        file.metadata()
            .map_err(|error| MemoryError::io("inspect memory data", path, error))?
            .len()
            <= MAX_FILE,
        MemoryError::InvalidData("memory state exceeds its size limit")
    );
    serde_json::from_reader(file.take(MAX_FILE + 1))
        .map_err(|error| MemoryError::json_file("decode memory state", path, error))
}

fn write<T: Serialize>(path: &Path, data: &T, overwrite: bool) -> Result<()> {
    write_bytes(path, &encoded(data)?, overwrite)
}

fn encoded(data: &impl Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(data).map_err(|source| MemoryError::Json {
        operation: "encode memory data",
        source,
    })?;
    require!(
        bytes.len() as u64 <= MAX_FILE,
        MemoryError::InvalidData("memory state exceeds its size limit")
    );
    Ok(bytes)
}

fn write_bytes(path: &Path, bytes: &[u8], overwrite: bool) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| MemoryError::io("create memory data staging file", parent, error))?;
    file.write_all(bytes)
        .map_err(|error| MemoryError::io("write memory data staging file", path, error))?;
    file.as_file()
        .sync_all()
        .map_err(|error| MemoryError::io("flush memory data staging file", path, error))?;
    if overwrite {
        file.persist(path)
            .map_err(|error| MemoryError::io("replace memory data", path, error.error))?;
    } else if let Err(error) = file.persist_noclobber(path) {
        if error.error.kind() != ErrorKind::AlreadyExists {
            return Err(MemoryError::io("publish memory data", path, error.error));
        }
        let existing = fs::read(path)
            .map_err(|error| MemoryError::io("compare existing memory data", path, error))?;
        require!(
            existing == bytes,
            MemoryError::Conflict("memory export conflicts with an existing file")
        );
    }
    #[cfg(unix)]
    File::open(parent)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| MemoryError::io("flush memory data directory", parent, error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Detail, PreferenceReader};
    use std::process::Command;

    #[test]
    fn fingerprint_matches_legacy_go_json() {
        let markdown = "# Reply preferences <>&\r\n\r\nReply detail: brief\r\n\r\nUnicode separators: \u{2028}\u{2029}\r\n";
        assert_eq!(
            fingerprint(&[
                &"a".repeat(40),
                "preferences/replies.md",
                "turn-17",
                "https://github.com/example/synthetic/issues/1",
                markdown,
            ]),
            "0ac39293fa81321785cee3c2fe6b27f9ec5b4129e04884ab3dfff84795ca39f0"
        );
        assert_eq!(parse_detail("Reply detail: brief\r"), Some(Detail::Brief));
        assert_eq!(
            parse_detail("Reply detail: brief\r\nReply detail: detailed\n"),
            None
        );
    }

    #[tokio::test]
    async fn unpublished_intent_requires_explicit_retry_and_stale_candidate_stays_held() {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin");
        let human = dir.path().join("human");
        let origin_path = origin.to_str().unwrap();
        let human_path = human.to_str().unwrap();
        let git = |directory: &Path, args: &[&str]| {
            let output = Command::new("git")
                .current_dir(directory)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", dir.path().join("no-global-config"))
                .args(args)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        git(
            dir.path(),
            &[
                "init",
                "--bare",
                "--template=",
                "--initial-branch=main",
                origin_path,
            ],
        );
        git(
            dir.path(),
            &["init", "--template=", "--initial-branch=main", human_path],
        );
        git(&human, &["config", "user.name", "Fixture"]);
        git(&human, &["config", "user.email", "fixture@example.invalid"]);
        git(&human, &["config", "core.autocrlf", "false"]);
        fs::write(
            human.join("replies.md"),
            "Reply detail: brief\r\nOther content\r\n",
        )
        .unwrap();
        fs::write(human.join("unrelated.md"), "keep me\n").unwrap();
        git(&human, &["add", "."]);
        git(&human, &["commit", "-m", "Fixture"]);
        git(&human, &["push", "--", origin_path, "HEAD:refs/heads/main"]);
        let head = || git(&origin, &["rev-parse", "refs/heads/main"]);
        let config = Config {
            repository: origin_path.to_owned(),
            branch: "main".to_owned(),
            path: "replies.md".to_owned(),
            state_file: dir.path().join("native.json"),
            publisher: Some(crate::Publisher {
                name: "Native Fixture".into(),
                email: "native@example.invalid".into(),
            }),
            ssh: None,
        };
        let capture = Capture::new(&config);
        let mut reader = PreferenceReader::open(&config).await.unwrap();
        let snapshot = reader.refresh(None).await.unwrap();
        assert_eq!(snapshot.detail, Detail::Brief);
        assert_eq!(snapshot.revision, head());
        capture.accept_snapshot(None, snapshot.clone()).unwrap();
        assert!(capture.observations().unwrap().is_empty());
        let admission = Admission {
            conversation_id: "conversation".into(),
            incarnation: "author".into(),
            revision: "revision".into(),
            source_token: "source".into(),
            turn: "1".into(),
            input_id: 2,
        };
        let source = admission.observation_id();
        capture
            .observe(admission.clone(), snapshot.clone())
            .unwrap();
        capture.observe(admission, snapshot.clone()).unwrap();
        assert_eq!(capture.observations().unwrap().len(), 1);

        let queue = Queue::new(config.clone());
        queue.initialize().unwrap();
        assert_eq!(queue.status(None).unwrap().refresh, "available");

        let import_config = Config {
            state_file: dir.path().join("imported.json"),
            ..config.clone()
        };
        let import_capture = Capture::new(&import_config);
        import_capture
            .record_refresh_failure(None, &MemoryError::PublisherDisabled)
            .unwrap();
        assert!(import_capture.snapshot().unwrap().is_none());
        let imported_queue = Queue::new(import_config);
        let reservation = imported_queue.prepare_import().unwrap();
        let mut imported_data = queue.load().unwrap().data;
        imported_data.snapshot = Some(snapshot.clone());
        imported_data.refresh = "available".into();
        let payload = serde_json::to_string(&imported_data).unwrap();
        let transfer = dir.path().join("synthetic-transfer.json");
        write(
            &transfer,
            &Transfer {
                format: FORMAT.into(),
                transfer_id: reservation.transfer_id,
                parent_transfer_id: None,
                digest: digest(&payload),
                payload,
            },
            false,
        )
        .unwrap();
        imported_queue.import(&transfer).unwrap();
        assert_eq!(import_capture.snapshot().unwrap(), Some(snapshot.clone()));
        let seeded = imported_queue.status(None).unwrap();
        assert_eq!(seeded.refresh, "unavailable");
        assert_eq!(seeded.snapshot, Some(snapshot.clone()));

        let candidate = Candidate {
            id: "a-first".into(),
            base: snapshot.revision.clone(),
            source,
            issue: "https://github.com/example/synthetic/issues/1".into(),
            detail: Detail::Detailed,
        };
        queue.submit(candidate.clone()).unwrap();
        queue.submit(candidate.clone()).unwrap();
        let conflicting = Candidate {
            detail: Detail::Brief,
            ..candidate.clone()
        };
        assert!(matches!(
            queue.submit(conflicting),
            Err(MemoryError::Conflict(_))
        ));
        queue
            .submit(Candidate {
                id: "b-second".into(),
                ..candidate.clone()
            })
            .unwrap();
        assert_eq!(head(), candidate.base);

        let mut store = queue.load().unwrap();
        let interrupted = store.data.records.get_mut(&candidate.id).unwrap();
        // Model abrupt exit after the intent is recorded but before Git can send.
        interrupted.unconfirmed_revision = Some("c".repeat(40));
        interrupted.attempts = 1;
        interrupted.state = State::Reconciling;
        queue.save(&store).unwrap();

        let result = queue.reconcile_once().await.unwrap().candidate.unwrap();
        assert_eq!(result.state, State::Unavailable);
        assert_eq!(result.unconfirmed_revision, Some("c".repeat(40)));
        assert_eq!(head(), candidate.base);

        queue.retry(&candidate.id).unwrap();
        let offline = dir.path().join("origin-offline");
        fs::rename(&origin, &offline).unwrap();
        let refresh_error = reader.refresh(Some(&snapshot)).await.unwrap_err();
        capture
            .record_refresh_failure(Some(&snapshot), &refresh_error)
            .unwrap();
        let status = queue.status(Some(&candidate.id)).unwrap();
        assert_eq!(status.refresh, "unavailable");
        assert_eq!(status.snapshot, Some(snapshot.clone()));
        assert!(matches!(
            queue.reconcile_once().await,
            Err(MemoryError::Unsettled { .. })
        ));
        let pending = queue
            .status(Some(&candidate.id))
            .unwrap()
            .candidate
            .unwrap();
        assert_eq!(pending.state, State::Queued);
        assert_eq!(pending.attempts, 1);
        assert_eq!(pending.unconfirmed_revision, Some("c".repeat(40)));
        let mut pending = pending;
        assert!(matches!(
            pending.record_push_intent("d".repeat(40), |intent| {
                assert_eq!(intent.state, State::Reconciling);
                assert_eq!(intent.unconfirmed_revision, Some("d".repeat(40)));
                Err(MemoryError::Conflict("synthetic intent save failure"))
            }),
            Err(MemoryError::Conflict("synthetic intent save failure"))
        ));
        pending.unavailable();
        queue.settle(&mut queue.load().unwrap(), pending).unwrap();
        let pending = queue
            .status(Some(&candidate.id))
            .unwrap()
            .candidate
            .unwrap();
        assert_eq!(pending.state, State::Queued);
        assert_eq!(pending.attempts, 2);
        assert_eq!(pending.unconfirmed_revision, Some("c".repeat(40)));
        fs::rename(&offline, &origin).unwrap();
        let result = queue.reconcile_once().await.unwrap().candidate.unwrap();
        assert_eq!(result.state, State::Published);
        assert_eq!(result.revision, Some(head()));
        assert_eq!(
            git(
                &origin,
                &["diff-tree", "--no-commit-id", "--name-only", "-r", "main"]
            ),
            "replies.md"
        );
        let next = reader.refresh(Some(&snapshot)).await.unwrap();
        assert_eq!(next.detail, Detail::Detailed);
        capture
            .accept_snapshot(Some(&snapshot), next.clone())
            .unwrap();
        let status = queue.status(None).unwrap();
        assert_eq!(status.refresh, "available");
        assert_eq!(status.snapshot, Some(next));
        let stale = queue.reconcile_once().await.unwrap().candidate.unwrap();
        assert_eq!(stale.state, State::HeldStale);
        assert!(matches!(
            queue.retry(&stale.candidate.id),
            Err(MemoryError::Conflict(_))
        ));
        assert_eq!(capture.observations().unwrap()[0].snapshot, snapshot);
    }
}
