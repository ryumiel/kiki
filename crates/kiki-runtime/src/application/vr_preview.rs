use std::fs::{self, File};
use std::io::{self, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use futures_util::future::BoxFuture;
use kiki_core::configuration_storage::IdentityRoot;
use kiki_core::paths::AppPaths;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    CreateJobObjectW, JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
    QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};

use super::settings_session::{
    LeaseResult, SettingsAdapters, SettingsSessionCode, TemporaryActivation, TemporaryDevice,
    TemporaryDeviceCompletion, TemporarySettingsKind, TemporarySettingsParameters,
};
use crate::configuration::validate_vr_preview_draft;
use crate::supervisor::process::windows_child::{self, Child};

const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(50);

pub(super) fn register(adapters: &mut SettingsAdapters) -> Result<(), SettingsSessionCode> {
    adapters.register_device(
        TemporarySettingsKind::VrPreview,
        |parameters| draft(parameters).map(|_| ()),
        |parameters| {
            let (draft_id, settings) = draft(parameters)?;
            let settings = kiki_vr::VrSettings::from(settings).into_preview_config();
            let bytes = serde_json::to_vec(&serde_json::json!({ "vr": settings }))
                .map_err(|_| SettingsSessionCode::InvalidRequest)?;
            Ok(Box::new(Preview {
                draft_id: draft_id.to_owned(),
                config: bytes,
                paths: None,
                job: None,
                child: None,
            }))
        },
    )
}

fn draft(
    parameters: &TemporarySettingsParameters,
) -> Result<(&str, crate::settings::VrSettingsCompat), SettingsSessionCode> {
    let TemporarySettingsParameters::VrPreview { draft_id, settings } = parameters else {
        return Err(SettingsSessionCode::InvalidRequest);
    };
    let settings =
        validate_vr_preview_draft(settings).map_err(|_| SettingsSessionCode::InvalidRequest)?;
    super::vr_colors::validate(&settings.style_overrides)?;
    Ok((draft_id, settings))
}

struct DraftPaths {
    directory: PathBuf,
    config: PathBuf,
    ready: PathBuf,
    _root: IdentityRoot,
}

impl DraftPaths {
    fn create(data_root: &Path) -> io::Result<Self> {
        // The validated Integration root rejects untrusted inheritable writes
        // and retains Windows namespace handles for the lifetime of the draft.
        let root = IdentityRoot::inspect(data_root)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        let (protected_path, _) = root.observe().map_err(io::Error::other)?;
        let directory = protected_path.join(format!("kiki-vr-preview-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory)?;
        Ok(Self {
            config: directory.join("draft.json"),
            ready: directory.join("displayed"),
            directory,
            _root: root,
        })
    }

    fn remove(&self) -> io::Result<()> {
        remove_if_present(&self.config)?;
        remove_if_present(&self.ready)?;
        match fs::remove_dir(&self.directory) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

struct Preview {
    draft_id: String,
    config: Vec<u8>,
    paths: Option<DraftPaths>,
    job: Option<OwnedHandle>,
    child: Option<Child>,
}

impl Preview {
    fn launch(&mut self, activation: &TemporaryActivation) -> io::Result<()> {
        let executable = std::env::current_exe()?.with_file_name("preview.exe");
        if !executable.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "preview.exe missing",
            ));
        }

        let paths = self
            .paths
            .insert(DraftPaths::create(&AppPaths::resolve()?.root)?);
        File::create_new(&paths.config)?.write_all(&self.config)?;

        let job = self.job.insert(create_job()?);
        let job = HANDLE(job.as_raw_handle());
        let mut command = Command::new(executable);
        command
            .arg("--standalone")
            .arg("--config")
            .arg(&paths.config)
            .arg("--ready-file")
            .arg(&paths.ready);

        let child = self
            .child
            .insert(windows_child::spawn_preview(&command, job)?);
        child.confirm_job(job)?;
        activation
            .activate(|| child.resume())
            .map_err(|_| io::Error::from(io::ErrorKind::Interrupted))??;
        Ok(())
    }

    fn stop(&mut self) -> io::Result<()> {
        if let Some(job) = &self.job {
            let job = HANDLE(job.as_raw_handle());
            if !job_is_empty(job)? {
                // SAFETY: Preview retains ownership of this lease's job until
                // both job accounting and the child handle confirm exit.
                unsafe { TerminateJobObject(job, 1) }.map_err(io::Error::other)?;
            } else if let Some(child) = &mut self.child {
                // A failed membership confirmation still leaves the original
                // suspended process handle under this worker's custody.
                if !child.has_exited()? {
                    child.kill()?;
                }
            }
        }
        Ok(())
    }

    fn confirm_stopped(&mut self) -> io::Result<bool> {
        if let Some(job) = &self.job {
            if !job_is_empty(HANDLE(job.as_raw_handle()))? {
                return Ok(false);
            }
        }
        if let Some(child) = &self.child {
            if !child.has_exited()? {
                return Ok(false);
            }
        }
        if let Some(paths) = &self.paths {
            paths.remove()?;
            self.paths = None;
        }
        self.child = None;
        self.job = None;
        Ok(true)
    }

    async fn retire(&mut self) -> io::Result<()> {
        self.stop()?;
        while !self.confirm_stopped()? {
            tokio::time::sleep(PROCESS_POLL_INTERVAL).await;
        }
        Ok(())
    }
}

impl TemporaryDevice for Preview {
    fn start(
        &mut self,
        activation: TemporaryActivation,
    ) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        Box::pin(async move {
            self.launch(&activation).map_err(|error| {
                log::warn!("VR draft renderer startup failed: {error}");
                if error.kind() == io::ErrorKind::NotFound {
                    SettingsSessionCode::Unavailable
                } else {
                    SettingsSessionCode::InvalidRequest
                }
            })
        })
    }

    fn observe<'a>(
        &'a mut self,
        report: &'a mut (dyn FnMut(LeaseResult) + Send),
    ) -> BoxFuture<'a, Result<TemporaryDeviceCompletion, SettingsSessionCode>> {
        Box::pin(async {
            let child = self.child.as_ref().expect("started preview child");
            let paths = self.paths.as_ref().expect("started preview files");
            let mut rendered = false;
            loop {
                if child
                    .has_exited()
                    .map_err(|_| SettingsSessionCode::InvalidRequest)?
                {
                    return match child.exit_code() {
                        Ok(0) => Ok(TemporaryDeviceCompletion::Cancelled),
                        _ => Err(SettingsSessionCode::InvalidRequest),
                    };
                }

                if !rendered {
                    match fs::metadata(&paths.ready) {
                        Ok(metadata) if metadata.is_file() => {
                            rendered = true;
                            report(LeaseResult::Vr {
                                draft_id: self.draft_id.clone(),
                                rendered: true,
                            });
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        _ => return Err(SettingsSessionCode::InvalidRequest),
                    }
                }
                tokio::time::sleep(PROCESS_POLL_INTERVAL).await;
            }
        })
    }

    fn cleanup(&mut self) -> BoxFuture<'_, Result<(), SettingsSessionCode>> {
        Box::pin(async {
            self.retire().await.map_err(|error| {
                log::warn!("VR draft renderer cleanup unconfirmed: {error}");
                SettingsSessionCode::CleanupUnconfirmed
            })
        })
    }

    fn confirm_retirement(&mut self) -> BoxFuture<'_, ()> {
        Box::pin(async {
            while self.retire().await.is_err() {
                tokio::time::sleep(PROCESS_POLL_INTERVAL).await;
            }
        })
    }
}

fn create_job() -> io::Result<OwnedHandle> {
    // SAFETY: CreateJobObjectW returns a fresh owned handle on success.
    let job = unsafe { CreateJobObjectW(None, None) }.map_err(io::Error::other)?;
    let owned = unsafe { OwnedHandle::from_raw_handle(job.0) };
    let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: The job and the backing storage for the structure are live.
    unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&info).cast(),
            size_of_val(&info) as u32,
        )
    }
    .map_err(io::Error::other)?;
    Ok(owned)
}

fn job_is_empty(job: HANDLE) -> io::Result<bool> {
    let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
    // SAFETY: The caller owns the live job and info is a correctly-sized output.
    unsafe {
        QueryInformationJobObject(
            job,
            JobObjectBasicAccountingInformation,
            std::ptr::from_mut(&mut info).cast(),
            size_of_val(&info) as u32,
            None,
        )
    }
    .map_err(io::Error::other)?;
    Ok(info.ActiveProcesses == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::integration::windows_tests::fixture;

    #[test]
    fn preview_draft_validates_optional_colors() {
        crate::application::vr_colors::check_draft_colors(|settings| {
            let request = TemporarySettingsParameters::VrPreview {
                draft_id: "preview".into(),
                settings,
            };
            let (id, settings) = draft(&request)?;
            assert_eq!(id, "preview");
            Ok(serde_json::to_value(settings.style_overrides).unwrap())
        });
    }

    #[tokio::test]
    async fn retirement_accepts_an_already_removed_draft_directory() {
        let appdata = std::env::var_os("APPDATA").expect("Windows roaming data path");
        let temp = tempfile::tempdir_in(appdata).expect("create test directory");
        let root = temp.path().join("Kiki");
        fixture::dir(&root);
        let paths = DraftPaths::create(&root).expect("create draft in protected data root");
        assert_eq!(
            paths.directory.parent(),
            Some(root.canonicalize().unwrap().as_path())
        );
        fs::remove_dir(&paths.directory).expect("remove draft directory before retirement");
        let mut preview = Preview {
            draft_id: "draft".into(),
            config: Vec::new(),
            paths: Some(paths),
            job: None,
            child: None,
        };

        assert_eq!(preview.cleanup().await, Ok(()));
        assert!(preview.paths.is_none());
    }
}
