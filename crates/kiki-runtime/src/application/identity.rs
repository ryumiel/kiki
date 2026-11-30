//! Current-root Integration identity admission and explicit recovery.
use kiki_core::configuration_storage::{
    ExclusiveConfigurationRoot, IdentityRecord, IdentityRecordRead, IdentityRoot,
    RootFingerprint as NativeFingerprint, StorageError,
};
use kiki_core::paths::AppPaths;
#[cfg(any(unix, windows))]
use serde::Serialize;
use uuid::Uuid;

mod record;
use record::{
    decode, hex, uuid_v4, valid_credential, valid_marker, CanonicalRoot, CredentialRecord, Marker,
    Record, RecordState, RootFingerprint,
};

#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("integration configuration is owned by another process")]
    Busy,
    #[error("integration identity storage unavailable")]
    Storage,
    #[error("integration identity evidence is not committed and current")]
    Unadmitted,
    #[error("integration identity target does not match expectation")]
    UnexpectedTarget,
    #[error("integration administration endpoint is present or unproven")]
    Endpoint,
    #[error("integration identity durability is unsupported")]
    UnsupportedDurability,
}

impl From<StorageError> for IdentityError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Busy => Self::Busy,
            _ => Self::Storage,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityStatus {
    Absent,
    Malformed,
    Pending,
    Mismatched,
    Committed,
}

/// Sanitized observations only. No credential or raw record is returned.
#[derive(Debug, PartialEq, Eq)]
pub struct IdentityInspection {
    pub status: IdentityStatus,
    pub observed_target: Option<Uuid>,
    pub endpoint_absent: bool,
}

#[derive(Clone, Copy)]
pub enum IdentityAction {
    InitializeLegacy,
    FinishPending,
    ResetAndRekey { expected_target: Option<Uuid> },
}

pub enum IdentityAdmission {
    Committed(CommittedIdentity),
    /// Exact protected absent/absent exception on a host without remote admin.
    UnmarkedLocal,
}

pub struct CommittedIdentity {
    pub target_id: Uuid,
    #[cfg(any(target_os = "macos", windows))]
    secret: String,
}

#[cfg(any(target_os = "macos", windows))]
impl CommittedIdentity {
    // Only the later native administration composition consumes this value.
    #[allow(dead_code)]
    pub(crate) fn admin_credential(
        &self,
    ) -> Result<kiki_api::integration_admin::Credential, IdentityError> {
        kiki_api::integration_admin::Credential::from_native(self.secret.clone())
            .map_err(|_| IdentityError::Unadmitted)
    }
}

struct Pair {
    marker: Record<Marker>,
    credential: Record<CredentialRecord>,
}

fn decode_guarded<T: for<'de> serde::Deserialize<'de>>(
    evidence: IdentityRecordRead,
    valid: impl Fn(&T) -> bool,
) -> Record<T> {
    match evidence {
        IdentityRecordRead::Absent => Record::Absent,
        IdentityRecordRead::Bytes(bytes) => decode(Some(bytes), valid),
        IdentityRecordRead::Oversized => Record::Malformed,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn root_evidence(root: &IdentityRoot) -> Result<(CanonicalRoot, RootFingerprint), IdentityError> {
    use std::os::unix::ffi::OsStrExt;
    let (path, NativeFingerprint::Unix { dev, ino }) = root.observe()? else {
        return Err(IdentityError::Storage);
    };
    Ok((
        CanonicalRoot::Unix {
            bytes_hex: hex(path.as_os_str().as_bytes().iter().copied()),
        },
        RootFingerprint::Unix {
            dev_hex: format!("{dev:016x}"),
            ino_hex: format!("{ino:016x}"),
        },
    ))
}

#[cfg(windows)]
fn root_evidence(root: &IdentityRoot) -> Result<(CanonicalRoot, RootFingerprint), IdentityError> {
    use std::os::windows::ffi::OsStrExt;
    let (
        path,
        NativeFingerprint::Windows {
            volume_serial,
            file_id,
        },
    ) = root.observe()?
    else {
        return Err(IdentityError::Storage);
    };
    Ok((
        CanonicalRoot::Windows {
            utf16le_hex: hex(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes)),
        },
        RootFingerprint::Windows {
            volume_hex: format!("{volume_serial:016x}"),
            file_id_hex: hex(file_id),
        },
    ))
}

impl Pair {
    fn read(root: &IdentityRoot) -> Result<Self, IdentityError> {
        let marker = root.read(IdentityRecord::Marker)?;
        let credential = root.read(IdentityRecord::Credential)?;
        // Confirm the held root and shared config binding before classification.
        root.observe()?;
        Ok(Self {
            marker: decode_guarded(marker, valid_marker),
            credential: decode_guarded(credential, valid_credential),
        })
    }

    fn target(&self) -> Option<Uuid> {
        match &self.marker {
            Record::Valid(marker) => uuid_v4(&marker.target_id),
            _ => None,
        }
    }

    fn matching(
        &self,
        root: &IdentityRoot,
    ) -> Result<Option<(&Marker, &CredentialRecord)>, IdentityError> {
        let (path, fingerprint) = root_evidence(root)?;
        Ok(match (&self.marker, &self.credential) {
            (Record::Valid(marker), Record::Valid(credential))
                if marker.canonical_root == path
                    && marker.native_root_fingerprint == fingerprint
                    && marker.transaction_id == credential.transaction_id
                    && marker.target_id == credential.target_id =>
            {
                Some((marker, credential))
            }
            _ => None,
        })
    }

    fn status(&self, root: &IdentityRoot) -> Result<IdentityStatus, IdentityError> {
        Ok(match (&self.marker, &self.credential) {
            (Record::Absent, Record::Absent) => IdentityStatus::Absent,
            (Record::Malformed, _) | (_, Record::Malformed) => IdentityStatus::Malformed,
            _ => match self.matching(root)? {
                Some((marker, _)) if marker.state == RecordState::Committed => {
                    IdentityStatus::Committed
                }
                Some(_) => IdentityStatus::Pending,
                None => IdentityStatus::Mismatched,
            },
        })
    }

    fn committed(self, root: &IdentityRoot) -> Result<CommittedIdentity, IdentityError> {
        let Some((marker, _credential)) = self.matching(root)? else {
            return Err(IdentityError::Unadmitted);
        };
        if marker.state != RecordState::Committed {
            return Err(IdentityError::Unadmitted);
        }
        Ok(CommittedIdentity {
            target_id: uuid_v4(&marker.target_id).ok_or(IdentityError::Unadmitted)?,
            #[cfg(any(target_os = "macos", windows))]
            secret: _credential.secret.clone(),
        })
    }
}

pub fn inspect_identity(paths: &AppPaths) -> Result<IdentityInspection, IdentityError> {
    let Some(root) = IdentityRoot::inspect(&paths.root)? else {
        return Ok(IdentityInspection {
            status: IdentityStatus::Absent,
            observed_target: None,
            endpoint_absent: true,
        });
    };
    let pair = Pair::read(&root)?;
    let endpoint_absent = root.endpoint_absent()?;
    Ok(IdentityInspection {
        status: pair.status(&root)?,
        observed_target: pair.target(),
        endpoint_absent,
    })
}

pub(crate) fn committed_identity(paths: &AppPaths) -> Result<CommittedIdentity, IdentityError> {
    let root = IdentityRoot::inspect(&paths.root)?.ok_or(IdentityError::Unadmitted)?;
    Pair::read(&root)?.committed(&root)
}

/// Ordinary Integration admission. The product owner supplies its existing
/// exclusive configuration-root guard under its serialized resource admission.
pub(crate) fn admit_identity(
    root: &IdentityRoot,
    writer: &ExclusiveConfigurationRoot,
) -> Result<IdentityAdmission, IdentityError> {
    admit_for_host(root, writer, kiki_api::integration_admin::supported_host())
}

fn admit_for_host(
    root: &IdentityRoot,
    writer: &ExclusiveConfigurationRoot,
    remote_supported: bool,
) -> Result<IdentityAdmission, IdentityError> {
    root.verify_custody(writer)?;
    let pair = Pair::read(root)?;
    root.verify_custody(writer)?;
    match pair.status(root)? {
        IdentityStatus::Committed => {
            #[cfg(windows)]
            {
                root.reconfirm_pair(writer)?;
                root.verify_custody(writer)?;
                Ok(IdentityAdmission::Committed(
                    Pair::read(root)?.committed(root)?,
                ))
            }
            #[cfg(not(windows))]
            Ok(IdentityAdmission::Committed(pair.committed(root)?))
        }
        IdentityStatus::Absent if !remote_supported => Ok(IdentityAdmission::UnmarkedLocal),
        #[cfg(target_os = "macos")]
        IdentityStatus::Absent => {
            if !root.endpoint_absent()? {
                return Err(IdentityError::Endpoint);
            }
            let mut first_publication = true;
            Ok(IdentityAdmission::Committed(fresh_identity(
                root,
                |record, bytes| {
                    if first_publication {
                        if !root.allows_initial_identity(writer)? {
                            return Err(IdentityError::Unadmitted);
                        }
                        first_publication = false;
                    }
                    root.publish(writer, record, bytes).map_err(Into::into)
                },
            )?))
        }
        _ => Err(IdentityError::Unadmitted),
    }
}

#[cfg(windows)]
pub fn run_stopped_identity_action(
    paths: &AppPaths,
    action: IdentityAction,
) -> Result<Uuid, IdentityError> {
    if IdentityRoot::inspect(&paths.root)?.is_none() {
        match action {
            IdentityAction::FinishPending => return Err(IdentityError::Unadmitted),
            IdentityAction::ResetAndRekey {
                expected_target: Some(_),
            } => return Err(IdentityError::UnexpectedTarget),
            _ => (),
        }
    }
    let (root, writer) = IdentityRoot::acquire(&paths.root)?;
    let reservation =
        match kiki_api::integration_admin::StoppedAdminReservation::acquire(&root, &writer) {
            Ok(reservation) => reservation,
            Err(error) => {
                if matches!(
                    error,
                    kiki_api::integration_admin::AdminError::CleanupUnconfirmed
                ) {
                    std::mem::forget(writer);
                }
                return Err(IdentityError::Endpoint);
            }
        };
    let result = execute_stopped_action(&root, &writer, action, |record, bytes| {
        root.publish(&writer, record, bytes).map_err(Into::into)
    });
    if reservation.retire_confirmed().is_err() {
        std::mem::forget(writer);
        return Err(IdentityError::Endpoint);
    }
    result
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub fn run_stopped_identity_action(
    paths: &AppPaths,
    action: IdentityAction,
) -> Result<Uuid, IdentityError> {
    match IdentityRoot::inspect(&paths.root)? {
        Some(root) if !root.endpoint_absent()? => return Err(IdentityError::Endpoint),
        None => match action {
            IdentityAction::FinishPending => return Err(IdentityError::Unadmitted),
            IdentityAction::ResetAndRekey {
                expected_target: Some(_),
            } => {
                return Err(IdentityError::UnexpectedTarget);
            }
            _ => (),
        },
        Some(_) => (),
    }
    let (root, writer) = IdentityRoot::acquire(&paths.root)?;
    if !root.endpoint_absent()? {
        return Err(IdentityError::Endpoint);
    }
    execute_stopped_action(&root, &writer, action, |record, bytes| {
        root.publish(&writer, record, bytes).map_err(Into::into)
    })
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn execute_stopped_action(
    root: &IdentityRoot,
    writer: &ExclusiveConfigurationRoot,
    action: IdentityAction,
    publish: impl FnMut(IdentityRecord, &[u8]) -> Result<(), IdentityError>,
) -> Result<Uuid, IdentityError> {
    execute_stopped_action_with_confirmation(
        root,
        writer,
        action,
        || root.reconfirm_pair(writer).map_err(Into::into),
        publish,
    )
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn execute_stopped_action_with_confirmation(
    root: &IdentityRoot,
    writer: &ExclusiveConfigurationRoot,
    action: IdentityAction,
    confirm: impl FnOnce() -> Result<(), IdentityError>,
    publish: impl FnMut(IdentityRecord, &[u8]) -> Result<(), IdentityError>,
) -> Result<Uuid, IdentityError> {
    root.verify_custody(writer)?;
    let pair = Pair::read(root)?;
    match action {
        IdentityAction::InitializeLegacy => {
            if pair.status(root)? != IdentityStatus::Absent {
                return Err(IdentityError::Unadmitted);
            }
            Ok(fresh_identity(root, publish)?.target_id)
        }
        IdentityAction::FinishPending => {
            let Some((marker, credential)) = pair.matching(root)? else {
                return Err(IdentityError::Unadmitted);
            };
            if marker.state != RecordState::Pending {
                return Err(IdentityError::Unadmitted);
            }
            // A prior invocation may have renamed the credential but failed
            // its directory barrier. Confirm it before replacing the marker.
            confirm()?;
            Ok(commit_pending(root, marker, credential, || Pair::read(root), publish)?.target_id)
        }
        IdentityAction::ResetAndRekey { expected_target } => {
            if pair.target() != expected_target {
                return Err(IdentityError::UnexpectedTarget);
            }
            Ok(fresh_identity(root, publish)?.target_id)
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn encoded(record: &impl Serialize) -> Result<Vec<u8>, IdentityError> {
    serde_json::to_vec(record).map_err(|_| IdentityError::Storage)
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn fresh_identity(
    root: &IdentityRoot,
    mut publish: impl FnMut(IdentityRecord, &[u8]) -> Result<(), IdentityError>,
) -> Result<CommittedIdentity, IdentityError> {
    let (canonical_root, native_root_fingerprint) = root_evidence(root)?;
    let marker = Marker {
        format_version: 1,
        state: RecordState::Pending,
        transaction_id: Uuid::new_v4().to_string(),
        target_id: Uuid::new_v4().to_string(),
        canonical_root,
        native_root_fingerprint,
    };
    let credential = CredentialRecord {
        format_version: 1,
        transaction_id: marker.transaction_id.clone(),
        target_id: marker.target_id.clone(),
        secret: format!("{}.{}", Uuid::new_v4(), Uuid::new_v4()),
    };
    publish(IdentityRecord::Marker, &encoded(&marker)?)?;
    publish(IdentityRecord::Credential, &encoded(&credential)?)?;
    commit_pending(root, &marker, &credential, || Pair::read(root), publish)
}

#[cfg(any(target_os = "macos", target_os = "linux", windows))]
fn commit_pending(
    root: &IdentityRoot,
    expected: &Marker,
    expected_credential: &CredentialRecord,
    mut read: impl FnMut() -> Result<Pair, IdentityError>,
    mut publish: impl FnMut(IdentityRecord, &[u8]) -> Result<(), IdentityError>,
) -> Result<CommittedIdentity, IdentityError> {
    let pair = read()?;
    let Some((marker, credential)) = pair.matching(root)? else {
        return Err(IdentityError::Unadmitted);
    };
    if marker.state != RecordState::Pending
        || marker.transaction_id != expected.transaction_id
        || marker.target_id != expected.target_id
        || credential.secret != expected_credential.secret
    {
        return Err(IdentityError::Unadmitted);
    }
    let Record::Valid(mut marker) = pair.marker else {
        unreachable!("matching pair")
    };
    marker.state = RecordState::Committed;
    publish(IdentityRecord::Marker, &encoded(&marker)?)?;
    let committed = read()?;
    let Some((observed, observed_credential)) = committed.matching(root)? else {
        return Err(IdentityError::Unadmitted);
    };
    if observed.transaction_id != marker.transaction_id
        || observed.target_id != marker.target_id
        || observed_credential.secret != expected_credential.secret
    {
        return Err(IdentityError::Unadmitted);
    }
    committed.committed(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_core::paths::AppMode;
    #[cfg(unix)]
    use std::fs;
    use std::path::PathBuf;

    fn fixture(root: PathBuf) -> AppPaths {
        AppPaths {
            config: root.join("config"),
            frontend_settings_root: root.join("frontend"),
            logs: root.join("logs"),
            dcs_backups: root.join("backups"),
            dcs_patcher: root.join("patcher"),
            runtime: root.join("runtime"),
            sessions: root.join("sessions"),
            mode: AppMode::Custom(root.clone()),
            root,
        }
    }

    #[cfg(unix)]
    fn admit_existing(
        paths: &AppPaths,
        writer: &ExclusiveConfigurationRoot,
    ) -> Result<IdentityAdmission, IdentityError> {
        let root = IdentityRoot::inspect(&paths.root)?.ok_or(IdentityError::Unadmitted)?;
        admit_identity(&root, writer)
    }

    #[cfg(unix)]
    fn credential_bytes(root: &IdentityRoot) -> Vec<u8> {
        let IdentityRecordRead::Bytes(bytes) = root.read(IdentityRecord::Credential).unwrap()
        else {
            panic!("missing guarded credential");
        };
        bytes
    }

    #[cfg(unix)]
    #[test]
    fn identity_gate_controls_configuration_owner_publication() {
        use crate::configuration::ConfigurationOwner;
        use std::sync::Arc;

        let temp = tempfile::tempdir().unwrap();
        let paths = fixture(temp.path().canonicalize().unwrap().join("root"));
        let (_, writer) = IdentityRoot::acquire(&paths.root).unwrap();
        assert!(matches!(
            ConfigurationOwner::open_integration(&paths),
            Err(IdentityError::Busy)
        ));
        drop(writer);

        let (owner, admission) = ConfigurationOwner::open_integration(&paths).unwrap();
        #[cfg(target_os = "linux")]
        assert!(matches!(admission, IdentityAdmission::UnmarkedLocal));
        #[cfg(target_os = "macos")]
        assert!(matches!(admission, IdentityAdmission::Committed(_)));
        let shared = ConfigurationOwner::shared(&paths.root).unwrap();
        assert!(Arc::ptr_eq(&owner, &shared));
        drop((owner, shared));

        fs::create_dir_all(&paths.config).unwrap();
        let marker = paths.config.join("integration-target.json");
        fs::write(&marker, b"partial or invalid").unwrap();
        assert!(ConfigurationOwner::open_integration(&paths).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn unsupported_host_admits_only_proven_unmarked_root_without_writes() {
        let temp = tempfile::tempdir().unwrap();
        let paths = fixture(temp.path().canonicalize().unwrap());
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        assert!(matches!(
            admit_for_host(
                &IdentityRoot::inspect(&paths.root).unwrap().unwrap(),
                &writer,
                false
            ),
            Ok(IdentityAdmission::UnmarkedLocal)
        ));
        assert!(!paths.config.exists());
        let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
        assert!(fresh_identity(&root, |record, bytes| {
            root.publish(&writer, record, bytes)?;
            Err(IdentityError::Storage)
        })
        .is_err());
        assert!(admit_for_host(
            &IdentityRoot::inspect(&paths.root).unwrap().unwrap(),
            &writer,
            false
        )
        .is_err());
        assert!(matches!(
            root.read(IdentityRecord::Credential).unwrap(),
            IdentityRecordRead::Absent
        ));
    }

    #[cfg(unix)]
    #[test]
    fn absent_marker_with_unsafe_credential_never_admits_local() {
        use std::os::unix::fs::symlink;

        let temp = tempfile::tempdir().unwrap();
        let paths = fixture(temp.path().canonicalize().unwrap().join("root"));
        let (root, writer) = IdentityRoot::acquire(&paths.root).unwrap();
        fs::create_dir(&paths.config).unwrap();
        let credential = paths.config.join("integration-admin.credential");
        symlink(paths.config.join("nonexistent"), &credential).unwrap();
        assert!(admit_for_host(&root, &writer, false).is_err());
        assert!(inspect_identity(&paths).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn native_root_replacement_and_relocation_do_not_inherit_identity() {
        #[cfg(target_os = "linux")]
        use std::ffi::OsStr;
        #[cfg(target_os = "linux")]
        use std::os::unix::ffi::OsStrExt;
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        #[cfg(target_os = "linux")]
        let original = base.join(OsStr::from_bytes(b"root-\xff"));
        #[cfg(target_os = "macos")]
        let original = base.join("root");
        let paths = fixture(original.clone());
        let target = run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        assert_eq!(
            inspect_identity(&paths).unwrap().observed_target,
            Some(target)
        );
        let old = base.join("old");
        fs::rename(&original, &old).unwrap();
        assert_eq!(
            inspect_identity(&fixture(old.clone())).unwrap().status,
            IdentityStatus::Mismatched
        );
        fs::create_dir_all(&paths.config).unwrap();
        for name in ["integration-target.json", "integration-admin.credential"] {
            fs::copy(old.join("config").join(name), paths.config.join(name)).unwrap();
        }
        let inspected = inspect_identity(&paths).unwrap();
        assert_eq!(inspected.status, IdentityStatus::Mismatched);
        assert_eq!(inspected.observed_target, Some(target));
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        assert!(admit_existing(&paths, &writer).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn stopped_actions_and_ordinary_admission_preserve_identity() {
        let temp = tempfile::tempdir().unwrap();
        let paths = fixture(temp.path().canonicalize().unwrap().join("root"));
        assert_eq!(
            inspect_identity(&paths).unwrap().status,
            IdentityStatus::Absent
        );
        assert!(!paths.root.exists());
        fs::create_dir_all(&paths.config).unwrap();
        fs::write(paths.config.join("settings.json"), b"existing settings").unwrap();
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        assert_eq!(
            inspect_identity(&paths).unwrap().status,
            IdentityStatus::Absent
        );
        assert!(run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).is_err());
        #[cfg(target_os = "linux")]
        assert!(matches!(
            admit_existing(&paths, &writer),
            Ok(IdentityAdmission::UnmarkedLocal)
        ));
        #[cfg(target_os = "macos")]
        assert!(admit_existing(&paths, &writer).is_err());
        drop(writer);
        let target = run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
        let before = credential_bytes(&root);
        drop(root);
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        let Ok(IdentityAdmission::Committed(identity)) = admit_existing(&paths, &writer) else {
            panic!("valid identity did not admit");
        };
        assert_eq!(identity.target_id, target);
        drop(writer);
        assert!(matches!(
            run_stopped_identity_action(
                &paths,
                IdentityAction::ResetAndRekey {
                    expected_target: Some(Uuid::new_v4())
                }
            ),
            Err(IdentityError::UnexpectedTarget)
        ));
        let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
        assert!(credential_bytes(&root) == before);
        let replaced = run_stopped_identity_action(
            &paths,
            IdentityAction::ResetAndRekey {
                expected_target: Some(target),
            },
        )
        .unwrap();
        assert_ne!(replaced, target);
        assert_eq!(
            inspect_identity(&paths).unwrap().observed_target,
            Some(replaced)
        );
        assert_eq!(
            fs::read(paths.config.join("settings.json")).unwrap(),
            b"existing settings"
        );
    }

    #[cfg(unix)]
    #[test]
    fn interruptions_do_not_implicitly_finish_or_admit() {
        for (failed_phase, status) in [
            (1, IdentityStatus::Mismatched),
            (2, IdentityStatus::Pending),
            (3, IdentityStatus::Committed),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let paths = fixture(temp.path().canonicalize().unwrap());
            let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
            let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
            let mut phase = 0;
            assert!(fresh_identity(&root, |record, bytes| {
                root.publish(&writer, record, bytes)?;
                phase += 1;
                if phase == failed_phase {
                    return Err(IdentityError::Storage);
                }
                Ok(())
            })
            .is_err());
            assert_eq!(phase, failed_phase);
            drop(writer);
            drop(root);
            let observed = inspect_identity(&paths).unwrap();
            assert_eq!(observed.status, status);
            let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
            assert_eq!(
                matches!(
                    admit_existing(&paths, &writer),
                    Ok(IdentityAdmission::Committed(_))
                ),
                status == IdentityStatus::Committed
            );
            drop(writer);
            if status == IdentityStatus::Pending {
                let id =
                    run_stopped_identity_action(&paths, IdentityAction::FinishPending).unwrap();
                assert_eq!(Some(id), observed.observed_target);
                assert_eq!(
                    inspect_identity(&paths).unwrap().status,
                    IdentityStatus::Committed
                );
            } else {
                assert!(
                    run_stopped_identity_action(&paths, IdentityAction::FinishPending).is_err()
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn finish_pending_refuses_failed_confirmation_and_retry_commits_same_target() {
        let temporary = tempfile::tempdir().unwrap();
        let paths = fixture(temporary.path().canonicalize().unwrap());
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
        let mut phase = 0;
        assert!(fresh_identity(&root, |record, bytes| {
            root.publish(&writer, record, bytes)?;
            phase += 1;
            if phase == 2 {
                return Err(IdentityError::Storage);
            }
            Ok(())
        })
        .is_err());
        let before = inspect_identity(&paths).unwrap();
        assert_eq!(before.status, IdentityStatus::Pending);
        assert!(execute_stopped_action_with_confirmation(
            &root,
            &writer,
            IdentityAction::FinishPending,
            || Err(IdentityError::Storage),
            |record, bytes| root.publish(&writer, record, bytes).map_err(Into::into),
        )
        .is_err());
        assert_eq!(
            inspect_identity(&paths).unwrap().status,
            IdentityStatus::Pending
        );
        drop(root);
        drop(writer);
        let target = run_stopped_identity_action(&paths, IdentityAction::FinishPending).unwrap();
        assert_eq!(Some(target), before.observed_target);
        assert_eq!(
            inspect_identity(&paths).unwrap().status,
            IdentityStatus::Committed
        );
    }

    #[cfg(unix)]
    #[test]
    fn interrupted_reset_keeps_the_new_partial_pair_unadmitted() {
        let temporary = tempfile::tempdir().unwrap();
        let paths = fixture(temporary.path().canonicalize().unwrap());
        let previous =
            run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
        let result = execute_stopped_action(
            &root,
            &writer,
            IdentityAction::ResetAndRekey {
                expected_target: Some(previous),
            },
            |record, bytes| {
                root.publish(&writer, record, bytes)?;
                Err(IdentityError::Storage)
            },
        );
        assert!(result.is_err());
        drop(writer);
        drop(root);
        let state = inspect_identity(&paths).unwrap();
        assert_eq!(state.status, IdentityStatus::Mismatched);
        assert_ne!(state.observed_target, Some(previous));
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        assert!(admit_existing(&paths, &writer).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn guarded_readback_failures_do_not_claim_success() {
        for failed_read in [1, 2] {
            let temporary = tempfile::tempdir().unwrap();
            let paths = fixture(temporary.path().canonicalize().unwrap());
            let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
            let root = IdentityRoot::inspect(&paths.root).unwrap().unwrap();
            let mut writes = 0;
            assert!(fresh_identity(&root, |record, bytes| {
                root.publish(&writer, record, bytes)?;
                writes += 1;
                if writes == 2 {
                    return Err(IdentityError::Storage);
                }
                Ok(())
            })
            .is_err());
            let pending = Pair::read(&root).unwrap();
            let (marker, credential) = pending.matching(&root).unwrap().unwrap();
            root.reconfirm_pair(&writer).unwrap();
            let mut reads = 0;
            assert!(commit_pending(
                &root,
                marker,
                credential,
                || {
                    reads += 1;
                    if reads == failed_read {
                        return Err(IdentityError::Storage);
                    }
                    Pair::read(&root)
                },
                |record, bytes| root.publish(&writer, record, bytes).map_err(Into::into),
            )
            .is_err());
            assert_eq!(reads, failed_read);
            drop(root);
            drop(writer);
            let expected = if failed_read == 1 {
                IdentityStatus::Pending
            } else {
                IdentityStatus::Committed
            };
            assert_eq!(inspect_identity(&paths).unwrap().status, expected);
        }
    }

    #[cfg(unix)]
    #[test]
    fn unsafe_record_permissions_refuse_admission_and_reset() {
        use std::os::unix::fs::PermissionsExt;
        let temporary = tempfile::tempdir().unwrap();
        let paths = fixture(temporary.path().canonicalize().unwrap());
        let target = run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        let path = paths.config.join("integration-admin.credential");
        let original = fs::read(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        assert!(admit_existing(&paths, &writer).is_err());
        drop(writer);
        assert!(run_stopped_identity_action(
            &paths,
            IdentityAction::ResetAndRekey {
                expected_target: Some(target)
            }
        )
        .is_err());
        assert!(fs::read(path).unwrap() == original);
    }

    #[cfg(unix)]
    #[test]
    fn stopped_action_refuses_existing_or_unproven_endpoint() {
        use std::os::unix::fs::symlink;
        let temporary = tempfile::tempdir().unwrap();
        let paths = fixture(temporary.path().canonicalize().unwrap().join("root"));
        let endpoint = paths
            .root
            .join("runtime/integration-admin/integration.sock");
        fs::create_dir_all(endpoint.parent().unwrap()).unwrap();
        fs::write(&endpoint, b"existing endpoint evidence").unwrap();
        assert!(matches!(
            run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy),
            Err(IdentityError::Endpoint)
        ));
        assert_eq!(fs::read(&endpoint).unwrap(), b"existing endpoint evidence");
        assert!(!paths.config.exists());
        fs::remove_file(&endpoint).unwrap();
        let admin = endpoint.parent().unwrap();
        fs::remove_dir(admin).unwrap();
        symlink(temporary.path(), admin).unwrap();
        assert!(run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).is_err());
        assert!(fs::symlink_metadata(admin).unwrap().is_symlink());
        assert!(!paths.config.exists());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ordinary_initialization_requires_empty_root_and_no_endpoint() {
        let temp = tempfile::tempdir().unwrap();
        let paths = fixture(temp.path().canonicalize().unwrap());
        let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
        let endpoint = paths
            .root
            .join("runtime/integration-admin/integration.sock");
        fs::create_dir_all(endpoint.parent().unwrap()).unwrap();
        fs::write(&endpoint, b"unproven").unwrap();
        assert!(admit_existing(&paths, &writer).is_err());
        assert!(!paths.config.exists());
        fs::remove_file(endpoint).unwrap();
        assert!(matches!(
            admit_existing(&paths, &writer),
            Ok(IdentityAdmission::Committed(_))
        ));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn ordinary_initialization_refuses_unsafe_frontend_files() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        for case in [
            "malformed",
            "unknown",
            "hardlink",
            "symlink",
            "public",
            "nonempty-lock",
        ] {
            let temp = tempfile::tempdir().unwrap();
            let paths = fixture(temp.path().canonicalize().unwrap().join("data"));
            let storage = ExclusiveConfigurationRoot::frontend_preferences(&paths.root).unwrap();
            let valid =
                serde_json::to_vec(&kiki_core::frontend_preferences::Preferences::default())
                    .unwrap();
            storage.replace(&valid).unwrap();
            drop(storage);
            let path = paths.config.join("frontend.json");
            let lock = paths.config.join(".frontend-preferences.lock");
            match case {
                "malformed" => fs::write(&path, br#"{"format_version":2}"#).unwrap(),
                "unknown" => fs::write(paths.config.join("other"), b"retained").unwrap(),
                "hardlink" => fs::hard_link(&path, temp.path().join("frontend-link")).unwrap(),
                "symlink" => {
                    fs::remove_file(&path).unwrap();
                    symlink(&lock, &path).unwrap();
                }
                "public" => fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap(),
                "nonempty-lock" => fs::write(&lock, b"unexpected").unwrap(),
                _ => unreachable!(),
            }
            let writer = ExclusiveConfigurationRoot::try_acquire(&paths.root).unwrap();
            assert!(admit_existing(&paths, &writer).is_err(), "{case}");
            assert_eq!(
                inspect_identity(&paths).unwrap().status,
                IdentityStatus::Absent,
                "{case}"
            );
            assert!(fs::symlink_metadata(&path).is_ok(), "{case}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn frontend_first_interrupted_pair_requires_explicit_finish() {
        let temp = tempfile::tempdir().unwrap();
        let paths = fixture(temp.path().canonicalize().unwrap());
        let storage = ExclusiveConfigurationRoot::frontend_preferences(&paths.root).unwrap();
        let preferences =
            serde_json::to_vec(&kiki_core::frontend_preferences::Preferences::default()).unwrap();
        storage.replace(&preferences).unwrap();
        drop(storage);
        let (root, writer) = IdentityRoot::acquire(&paths.root).unwrap();
        assert!(root.allows_initial_identity(&writer).unwrap());
        let mut writes = 0;
        assert!(fresh_identity(&root, |record, bytes| {
            root.publish(&writer, record, bytes)?;
            writes += 1;
            if writes == 2 {
                return Err(IdentityError::Storage);
            }
            Ok(())
        })
        .is_err());
        let pending = inspect_identity(&paths).unwrap();
        assert_eq!(pending.status, IdentityStatus::Pending);
        assert!(admit_for_host(&root, &writer, true).is_err());
        drop(writer);
        drop(root);
        assert_eq!(
            Some(run_stopped_identity_action(&paths, IdentityAction::FinishPending).unwrap()),
            pending.observed_target
        );
        assert_eq!(
            fs::read(paths.config.join("frontend.json")).unwrap(),
            preferences
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_stopped_identity_initializes_and_finish_refuses_absent() {
        let temp = crate::configuration::test_fixture::storage_test_directory();
        let paths = fixture(temp.path().canonicalize().unwrap().join("absent"));
        assert!(matches!(
            run_stopped_identity_action(&paths, IdentityAction::FinishPending),
            Err(IdentityError::Unadmitted)
        ));
        assert!(!paths.root.exists());
        let target = run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).unwrap();
        assert_eq!(committed_identity(&paths).unwrap().target_id, target);
        assert!(run_stopped_identity_action(&paths, IdentityAction::InitializeLegacy).is_err());
    }
}
