//! Attachment-scoped saved device work. Only the caller can publish or send a reply.
use super::{
    saved_catalogs::SavedCatalogs, saved_program_catalog, saved_programs::ProgramError,
    saved_shortcut_catalog,
};
use kiki_desktop_contracts::device_capabilities::{DeviceCapabilities, SavedProgramCall};
use parking_lot::Mutex;
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

pub(super) enum Outcome {
    Program(Value),
    Shortcut(Value),
    Refresh(Value),
}

pub(super) struct Owner {
    catalog_root: Option<PathBuf>,
    workers: Arc<Semaphore>,
    catalogs: SavedCatalogs,
    catalog_load: Option<mpsc::Receiver<(SavedCatalogs, bool)>>,
    next_catalog_scan: Instant,
    catalog_refresh: Option<(i32, String)>,
    refresh_needs_read: bool,
    shortcut_outcome: Option<PendingShortcut>,
    saved_outcome: Option<PendingProgram>,
    program_preparation: Arc<Semaphore>,
    #[cfg(test)]
    before_program_launch: Option<ProgramLaunchPause>,
}

enum ProgramLaunch {
    Pending,
    Committed,
    Withdrawn,
    Retired,
}

impl ProgramLaunch {
    fn cancel(&mut self, reason: Self) {
        if matches!(self, Self::Pending) {
            *self = reason;
        }
    }
}

struct PendingProgram {
    reply: mpsc::Receiver<Value>,
    launch: Arc<Mutex<ProgramLaunch>>,
}

impl Drop for PendingProgram {
    fn drop(&mut self) {
        self.launch.lock().cancel(ProgramLaunch::Retired);
    }
}

#[cfg(test)]
struct ProgramLaunchPause {
    entered: mpsc::Sender<()>,
    resume: Option<mpsc::Receiver<()>>,
}

type Preparation = Result<saved_shortcut_catalog::CheckedShortcut, ProgramError>;

struct PendingShortcut {
    call: SavedProgramCall,
    result: mpsc::Receiver<Preparation>,
    deadline: Instant,
}

impl Owner {
    pub(super) fn new() -> Self {
        Self {
            catalog_root: std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("Kiki").join("SavedPrograms")),
            workers: Arc::new(Semaphore::new(2)),
            catalogs: Default::default(),
            catalog_load: None,
            next_catalog_scan: Instant::now(),
            catalog_refresh: None,
            refresh_needs_read: false,
            shortcut_outcome: None,
            saved_outcome: None,
            program_preparation: Arc::new(Semaphore::new(1)),
            #[cfg(test)]
            before_program_launch: None,
        }
    }

    // Drop the old result channels even if the same conversation reconnects.
    // Keep the permit pool so retiring work still counts against the limit.
    pub(super) fn retire(&mut self) {
        self.saved_outcome = None;
        self.catalogs = Default::default();
        self.catalog_load = None;
        self.next_catalog_scan = Instant::now();
        self.catalog_refresh = None;
        self.refresh_needs_read = false;
        self.shortcut_outcome = None;
    }

    pub(super) fn retire_program_authority(&mut self) {
        if let Some(pending) = &self.saved_outcome {
            pending.launch.lock().cancel(ProgramLaunch::Retired);
        }
    }

    pub(super) fn extend_catalog(&self, publication: &mut Value) {
        if let Some(device) = self.catalogs.device() {
            publication["context"]["device"] = json!(device);
        }
        if let Some(items) = publication["capabilities"].as_array_mut() {
            if let Some(catalog) = &self.catalogs.programs {
                items.extend_from_slice(catalog.descriptions());
            }
            if let Some(catalog) = &self.catalogs.shortcuts {
                items.extend_from_slice(catalog.descriptions());
            }
        }
    }

    pub(super) fn request_refresh(
        &mut self,
        request: i32,
        conversation: &str,
        current: Option<&str>,
    ) -> Option<Outcome> {
        if self.catalog_refresh.is_some() || current != Some(conversation) {
            return Some(refresh_reply(request, None));
        }
        self.catalog_refresh = Some((request, conversation.to_owned()));
        // A read already in progress cannot satisfy a newer request.
        self.refresh_needs_read = true;
        None
    }

    fn fail_refresh(&mut self) -> Option<Outcome> {
        self.catalog_refresh
            .take()
            .map(|(id, _)| refresh_reply(id, None))
    }

    pub(super) fn finish_refresh(
        &mut self,
        capabilities: &DeviceCapabilities,
        current: Option<&str>,
    ) -> Option<Outcome> {
        if self.refresh_needs_read
            || self.catalog_load.is_some()
            || capabilities.publication_pending()
        {
            return None;
        }
        let (request, conversation) = self.catalog_refresh.take()?;
        let revision = capabilities
            .accepted_revision()
            .filter(|_| current == Some(conversation.as_str()));
        Some(refresh_reply(request, revision))
    }

    pub(super) fn poll_catalogs(
        &mut self,
        capabilities: &mut DeviceCapabilities,
        conversation: &str,
    ) -> CatalogProgress {
        let Some(receiver) = &self.catalog_load else {
            return CatalogProgress::default();
        };
        let result = match receiver.try_recv() {
            Err(mpsc::TryRecvError::Empty) => return CatalogProgress::default(),
            other => other,
        };
        self.catalog_load = None;
        let Ok((next, valid)) = result else {
            return CatalogProgress {
                publish: false,
                reply: self.fail_refresh(),
            };
        };
        let previous = self.catalogs.revisions();
        let revisions = next.revisions();
        let publish = previous != revisions;
        if publish {
            if previous.0 != revisions.0 {
                if let Some(pending) = &self.saved_outcome {
                    pending.launch.lock().cancel(ProgramLaunch::Withdrawn);
                }
            }
            self.catalogs = next;
            capabilities.invalidate_local_catalog();
        }
        // A changed catalog must be published and acknowledged before "current".
        let reply = if self.refresh_needs_read {
            None
        } else if !valid {
            self.fail_refresh()
        } else if publish {
            None
        } else {
            self.finish_refresh(capabilities, Some(conversation))
        };
        CatalogProgress { publish, reply }
    }

    pub(super) fn start_scan(&mut self, capabilities: &DeviceCapabilities) -> Option<Outcome> {
        if self.catalog_load.is_some()
            || (!self.refresh_needs_read && Instant::now() < self.next_catalog_scan)
        {
            return None;
        }
        let Some(root) = self.catalog_root.clone() else {
            self.refresh_needs_read = false;
            return self.fail_refresh();
        };
        let work = self.workers.clone().try_acquire_owned().ok()?;
        let catalogs = self.catalogs.clone();
        let shortcuts = capabilities.saved_shortcuts();
        let (send, receive) = mpsc::sync_channel(1);
        self.next_catalog_scan = Instant::now() + Duration::from_secs(1);
        self.refresh_needs_read = false;
        if thread::Builder::new()
            .name("kiki-saved-catalogs".into())
            .spawn(move || {
                let _work = work;
                let _ = send.send(catalogs.reload(&root, shortcuts));
            })
            .is_ok()
        {
            self.catalog_load = Some(receive);
            None
        } else {
            self.fail_refresh()
        }
    }

    pub(super) fn execute(
        &mut self,
        call: SavedProgramCall,
        attachment_active: impl FnOnce() -> bool + Send + 'static,
    ) -> Option<Outcome> {
        if let Some(catalog) = self
            .catalogs
            .shortcuts
            .as_ref()
            .filter(|catalog| catalog.contains(&call.id))
            .cloned()
        {
            self.run_shortcut(catalog, call)
        } else {
            self.run_saved_program(call, attachment_active)
        }
    }

    fn run_saved_program(
        &mut self,
        call: SavedProgramCall,
        attachment_active: impl FnOnce() -> bool + Send + 'static,
    ) -> Option<Outcome> {
        let unavailable = |reply| {
            Outcome::Program(saved_program_catalog::settle(
                reply,
                Err(ProgramError::Unavailable),
            ))
        };
        if self.saved_outcome.is_some() {
            return Some(unavailable(call.reply));
        }
        let Some(catalog) = self.catalogs.programs.clone() else {
            return Some(unavailable(call.reply));
        };
        // The old attachment can still be validating. Keep one preparation
        // slot across replacement, independently of process observation.
        let Ok(preparation) = self.program_preparation.clone().try_acquire_owned() else {
            return Some(unavailable(call.reply));
        };
        let deadline = Instant::now() + Duration::from_secs(4);
        let launch = Arc::new(Mutex::new(ProgramLaunch::Pending));
        let launch_on_thread = launch.clone();
        let (send, reply) = mpsc::sync_channel(1);
        let failure_reply = call.reply.clone();
        #[cfg(test)]
        let mut pause = self.before_program_launch.take();
        if thread::Builder::new()
            .name("kiki-saved-program".into())
            .spawn(move || {
                #[cfg(test)]
                if let Some(pause) = &mut pause {
                    pause.entered.send(()).unwrap();
                    let _ = pause
                        .resume
                        .take()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(2));
                }
                let mut withdrawn = false;
                let invocation = catalog.launch(&call.id, &call.arguments, deadline, || {
                    if !attachment_active() {
                        return false;
                    }
                    // The original publication and this launch compete only here.
                    // The filesystem checks and spawn run outside the lock.
                    let mut launch = launch_on_thread.lock();
                    match *launch {
                        ProgramLaunch::Pending => {
                            *launch = ProgramLaunch::Committed;
                            true
                        }
                        ProgramLaunch::Withdrawn => {
                            withdrawn = true;
                            false
                        }
                        ProgramLaunch::Committed | ProgramLaunch::Retired => false,
                    }
                });
                drop(preparation);
                let result = if withdrawn {
                    Err(ProgramError::DefinitionChanged)
                } else {
                    invocation.map(|child| child.observe())
                };
                let _ = send.send(saved_program_catalog::settle(call.reply, result));
                #[cfg(test)]
                drop(pause);
            })
            .is_err()
        {
            return Some(unavailable(failure_reply));
        }
        self.saved_outcome = Some(PendingProgram { reply, launch });
        None
    }

    pub(super) fn poll_program(&mut self, conversation: Option<&str>) -> Option<Outcome> {
        let outcome = self.saved_outcome.as_ref()?.reply.try_recv();
        if matches!(outcome, Err(mpsc::TryRecvError::Empty)) {
            return None;
        }
        self.saved_outcome = None;
        let reply = outcome.ok()?;
        (reply["conversation_id"] == conversation?).then_some(Outcome::Program(reply))
    }

    fn run_shortcut(
        &mut self,
        catalog: Arc<saved_shortcut_catalog::ShortcutCatalog>,
        call: SavedProgramCall,
    ) -> Option<Outcome> {
        let unavailable = |reply| {
            Outcome::Shortcut(saved_program_catalog::settle(
                reply,
                Err(ProgramError::Unavailable),
            ))
        };
        if self.shortcut_outcome.is_some() {
            return Some(unavailable(call.reply));
        }
        let Ok(work) = self.workers.clone().try_acquire_owned() else {
            return Some(unavailable(call.reply));
        };
        let deadline = Instant::now() + Duration::from_secs(4);
        let (send, result) = mpsc::sync_channel(1);
        let id = call.id.clone();
        let arguments = call.arguments.clone();
        if thread::Builder::new()
            .name("kiki-saved-shortcut".into())
            .spawn(move || {
                let _work = work;
                let prepared = catalog
                    .prepare(&id, &arguments, deadline)
                    .map(saved_shortcut_catalog::ShortcutInvocation::verify_for_dispatch);
                let _ = send.send(prepared);
            })
            .is_ok()
        {
            self.shortcut_outcome = Some(PendingShortcut {
                call,
                result,
                deadline,
            });
            None
        } else {
            Some(unavailable(call.reply))
        }
    }

    pub(super) fn poll_shortcut(
        &mut self,
        capabilities: &DeviceCapabilities,
        conversation: Option<&str>,
    ) -> Option<Outcome> {
        let pending = self.shortcut_outcome.as_ref()?;
        let ready = if Instant::now() >= pending.deadline {
            Err(ProgramError::DeadlineElapsed)
        } else {
            match pending.result.try_recv() {
                Ok(result) => result,
                Err(mpsc::TryRecvError::Empty) => return None,
                Err(mpsc::TryRecvError::Disconnected) => Err(ProgramError::Unavailable),
            }
        };

        let PendingShortcut { call, .. } = self.shortcut_outcome.take()?;
        let conversation = conversation?;
        if call.reply["conversation_id"] != conversation {
            return None;
        }
        let current = capabilities.shortcut_call_current(&call, conversation)
            && self
                .catalogs
                .shortcuts
                .as_ref()
                .is_some_and(|catalog| catalog.contains(&call.id));
        let reply = match ready {
            Ok(prepared) if current => {
                saved_shortcut_catalog::settle(call.reply, prepared.dispatch())
            }
            Ok(_) if capabilities.saved_call_definition_changed(&call, conversation) => {
                saved_program_catalog::settle(call.reply, Err(ProgramError::DefinitionChanged))
            }
            Ok(_) => saved_program_catalog::settle(call.reply, Err(ProgramError::Unavailable)),
            Err(error) => saved_program_catalog::settle(call.reply, Err(error)),
        };

        Some(Outcome::Shortcut(reply))
    }
}

#[derive(Default)]
pub(super) struct CatalogProgress {
    pub(super) publish: bool,
    pub(super) reply: Option<Outcome>,
}

fn refresh_reply(request: i32, revision: Option<&str>) -> Outcome {
    let mut reply =
        json!({"type":"saved_catalog_refresh_reply","request_id":request,"result":"unavailable"});
    if let Some(revision) = revision {
        reply["result"] = json!("current");
        reply["publication_id"] = json!(revision);
    }

    Outcome::Refresh(reply)
}

#[cfg(test)]
impl Owner {
    pub(super) fn set_catalog_root(&mut self, root: &std::path::Path) {
        self.catalog_root = Some(root.to_owned());
    }

    pub(super) fn scan_now(&mut self) {
        self.next_catalog_scan = Instant::now();
    }

    pub(super) fn reading(&self) -> bool {
        self.catalog_load.is_some() || self.refresh_needs_read
    }

    pub(super) fn pause_program_launch(&mut self) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
        let (entered, started) = mpsc::channel();
        let (resume, paused) = mpsc::channel();
        self.before_program_launch = Some(ProgramLaunchPause {
            entered,
            resume: Some(paused),
        });
        (started, resume)
    }

    pub(super) fn program_preparing(&self) -> bool {
        self.program_preparation.available_permits() == 0
    }

    pub(super) fn program_pending(&self) -> bool {
        self.saved_outcome.is_some()
    }

    pub(super) fn shortcut_pending(&self) -> bool {
        self.shortcut_outcome.is_some()
    }

    pub(super) fn pending_shortcut(
        &mut self,
        conversation: &str,
        deadline: Instant,
    ) -> mpsc::SyncSender<Preparation> {
        let (send, result) = mpsc::sync_channel(1);
        self.shortcut_outcome = Some(PendingShortcut {
            call: SavedProgramCall {
                id: "test-shortcut".into(),
                arguments: serde_json::Map::new(),
                reply: json!({"type":"capability_result","conversation_id":conversation,"call_id":"1",
                    "provider_id":"22222222222222222222222222222222","publication_id":"33333333333333333333333333333333","result":"rejected"}),
            },
            result,
            deadline,
        });
        send
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retirement_drops_program_and_catalog_results_but_keeps_the_work_limit() {
        let mut owner = Owner::new();
        let (program, result) = mpsc::sync_channel(1);
        let launch = Arc::new(Mutex::new(ProgramLaunch::Pending));
        owner.saved_outcome = Some(PendingProgram {
            reply: result,
            launch: launch.clone(),
        });
        let (scan, catalog) = mpsc::sync_channel(1);
        owner.catalog_load = Some(catalog);
        let _permit = owner.workers.clone().try_acquire_owned().unwrap();
        assert!(owner.request_refresh(1, "same", Some("same")).is_none());
        program.send(json!({"conversation_id":"same"})).unwrap();

        owner.retire();
        assert!(matches!(*launch.lock(), ProgramLaunch::Retired));
        assert_eq!(owner.workers.available_permits(), 1);
        assert!(!owner.reading());
        assert!(scan.send((SavedCatalogs::default(), true)).is_err());
        assert!(owner.poll_program(Some("same")).is_none());
        assert!(owner.request_refresh(2, "same", Some("same")).is_none());
    }
}
