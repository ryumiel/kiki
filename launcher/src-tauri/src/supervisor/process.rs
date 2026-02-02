use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::overlay::events::{emit_event, OverlayEvent};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, HANDLE};
#[cfg(windows)]
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
#[cfg(windows)]
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SET_QUOTA, PROCESS_TERMINATE};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ProcessState {
    Stopped,
    Starting,
    Running,
    Stopping,
    Failed(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessStatus {
    pub name: String,
    pub state: ProcessState,
    pub pid: Option<u32>,
    pub uptime_seconds: Option<u64>,
}

struct ManagedProcess {
    child: Child,
    started_at: Instant,
}

pub struct ProcessManager {
    core_process: Arc<Mutex<Option<ManagedProcess>>>,
    agent_process: Arc<Mutex<Option<ManagedProcess>>>,
    core_state: Arc<Mutex<ProcessState>>,
    agent_state: Arc<Mutex<ProcessState>>,
    workspace_path: PathBuf,
    shutdown_tx: broadcast::Sender<()>,
    #[cfg(windows)]
    job_handle: HANDLE,
}

unsafe impl Send for ProcessManager {}
unsafe impl Sync for ProcessManager {}

impl ProcessManager {
    pub fn new(workspace_path: PathBuf) -> Result<Self, String> {
        let (shutdown_tx, _) = broadcast::channel(1);

        #[cfg(windows)]
        let job_handle = unsafe {
            let job = CreateJobObjectW(None, None)
                .map_err(|e| format!("Failed to create job object: {}", e))?;

            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;

            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                &info as *const _ as *const std::ffi::c_void,
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
            .map_err(|e| {
                let _ = CloseHandle(job);
                format!("Failed to configure job object: {}", e)
            })?;

            job
        };

        Ok(Self {
            core_process: Arc::new(Mutex::new(None)),
            agent_process: Arc::new(Mutex::new(None)),
            core_state: Arc::new(Mutex::new(ProcessState::Stopped)),
            agent_state: Arc::new(Mutex::new(ProcessState::Stopped)),
            workspace_path,
            shutdown_tx,
            #[cfg(windows)]
            job_handle,
        })
    }

    #[cfg(windows)]
    fn assign_to_job(&self, pid: u32) -> Result<(), String> {
        unsafe {
            let process_handle =
                match OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) {
                    Ok(handle) => handle,
                    Err(error) => {
                        if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
                            println!(
                                "Warning: Access denied assigning process {} to job; continuing",
                                pid
                            );
                            return Ok(());
                        }

                        return Err(format!("Failed to open process {}: {}", pid, error));
                    }
                };

            let assign_result = AssignProcessToJobObject(self.job_handle, process_handle);
            let _ = CloseHandle(process_handle);

            if let Err(error) = assign_result {
                if error.code() == ERROR_ACCESS_DENIED.to_hresult() {
                    println!(
                        "Warning: Access denied assigning process {} to job; continuing",
                        pid
                    );
                    return Ok(());
                }

                return Err(format!("Failed to assign process to job: {}", error));
            }
        }

        Ok(())
    }

    #[cfg(not(windows))]
    fn assign_to_job(&self, _pid: u32) -> Result<(), String> {
        Ok(())
    }

    pub fn start_core(&self) -> Result<(), String> {
        {
            let mut state = self
                .core_state
                .lock()
                .map_err(|_| "Core state lock poisoned".to_string())?;
            if *state == ProcessState::Running {
                return Err("Core already running".to_string());
            }

            *state = ProcessState::Starting;
        }

        let core_path = self
            .workspace_path
            .join("target")
            .join("debug")
            .join("naval-aviation-core.exe");

        if !core_path.exists() {
            let mut state = self
                .core_state
                .lock()
                .map_err(|_| "Core state lock poisoned".to_string())?;
            *state = ProcessState::Failed("Binary not found".to_string());
            emit_event(OverlayEvent::Update {
                text: "Core binary not found".to_string(),
                duration: Some(5),
            });
            return Err(
                "naval-aviation-core binary not found. Run 'cargo build' first.".to_string(),
            );
        }

        let child = Command::new(&core_path)
            .current_dir(&self.workspace_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to start core: {}", e))?;

        let pid = child.id();
        self.assign_to_job(pid)?;

        {
            let mut process = self
                .core_process
                .lock()
                .map_err(|_| "Core process lock poisoned".to_string())?;
            *process = Some(ManagedProcess {
                child,
                started_at: Instant::now(),
            });
        }

        {
            let mut state = self
                .core_state
                .lock()
                .map_err(|_| "Core state lock poisoned".to_string())?;
            *state = ProcessState::Running;
            emit_event(OverlayEvent::Update {
                text: "Core started".to_string(),
                duration: Some(3),
            });
        }

        println!(
            "Started naval-aviation-core with PID {} (assigned to job)",
            pid
        );
        Ok(())
    }

    pub fn stop_core(&self) -> Result<(), String> {
        let mut process = self
            .core_process
            .lock()
            .map_err(|_| "Core process lock poisoned".to_string())?;

        if let Some(mut managed) = process.take() {
            {
                let mut state = self
                    .core_state
                    .lock()
                    .map_err(|_| "Core state lock poisoned".to_string())?;
                *state = ProcessState::Stopping;
            }

            managed
                .child
                .kill()
                .map_err(|e| format!("Failed to kill core: {}", e))?;
            managed
                .child
                .wait()
                .map_err(|e| format!("Failed to wait for core: {}", e))?;

            let mut state = self
                .core_state
                .lock()
                .map_err(|_| "Core state lock poisoned".to_string())?;
            *state = ProcessState::Stopped;
            emit_event(OverlayEvent::Update {
                text: "Core stopped".to_string(),
                duration: Some(3),
            });
            println!("Stopped naval-aviation-core");
        }

        Ok(())
    }

    pub fn start_agent(&self) -> Result<(), String> {
        {
            let mut state = self
                .agent_state
                .lock()
                .map_err(|_| "Agent state lock poisoned".to_string())?;
            if *state == ProcessState::Running {
                return Err("Agent already running".to_string());
            }

            *state = ProcessState::Starting;
        }

        let agent_path = self.workspace_path.join("agent-service");
        let child = Command::new("npm")
            .args(["run", "dev"])
            .current_dir(&agent_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Failed to start agent: {}", e))?;

        let pid = child.id();
        self.assign_to_job(pid)?;

        {
            let mut process = self
                .agent_process
                .lock()
                .map_err(|_| "Agent process lock poisoned".to_string())?;
            *process = Some(ManagedProcess {
                child,
                started_at: Instant::now(),
            });
        }

        {
            let mut state = self
                .agent_state
                .lock()
                .map_err(|_| "Agent state lock poisoned".to_string())?;
            *state = ProcessState::Running;
            emit_event(OverlayEvent::Update {
                text: "Agent started".to_string(),
                duration: Some(3),
            });
        }

        println!("Started agent-service with PID {} (assigned to job)", pid);
        Ok(())
    }

    pub fn stop_agent(&self) -> Result<(), String> {
        let mut process = self
            .agent_process
            .lock()
            .map_err(|_| "Agent process lock poisoned".to_string())?;

        if let Some(mut managed) = process.take() {
            {
                let mut state = self
                    .agent_state
                    .lock()
                    .map_err(|_| "Agent state lock poisoned".to_string())?;
                *state = ProcessState::Stopping;
            }

            managed
                .child
                .kill()
                .map_err(|e| format!("Failed to kill agent: {}", e))?;
            managed
                .child
                .wait()
                .map_err(|e| format!("Failed to wait for agent: {}", e))?;

            let mut state = self
                .agent_state
                .lock()
                .map_err(|_| "Agent state lock poisoned".to_string())?;
            *state = ProcessState::Stopped;
            emit_event(OverlayEvent::Update {
                text: "Agent stopped".to_string(),
                duration: Some(3),
            });
            println!("Stopped agent-service");
        }

        Ok(())
    }

    pub fn get_status(&self) -> Vec<ProcessStatus> {
        let core_state = match self.core_state.lock() {
            Ok(state) => state.clone(),
            Err(_) => ProcessState::Failed("Core state lock poisoned".to_string()),
        };
        let agent_state = match self.agent_state.lock() {
            Ok(state) => state.clone(),
            Err(_) => ProcessState::Failed("Agent state lock poisoned".to_string()),
        };

        let core_process = self.core_process.lock().ok();
        let agent_process = self.agent_process.lock().ok();

        vec![
            ProcessStatus {
                name: "naval-aviation-core".to_string(),
                state: core_state,
                pid: core_process
                    .as_ref()
                    .and_then(|process| process.as_ref().map(|m| m.child.id())),
                uptime_seconds: core_process
                    .as_ref()
                    .and_then(|process| process.as_ref().map(|m| m.started_at.elapsed().as_secs())),
            },
            ProcessStatus {
                name: "agent-service".to_string(),
                state: agent_state,
                pid: agent_process
                    .as_ref()
                    .and_then(|process| process.as_ref().map(|m| m.child.id())),
                uptime_seconds: agent_process
                    .as_ref()
                    .and_then(|process| process.as_ref().map(|m| m.started_at.elapsed().as_secs())),
            },
        ]
    }

    pub fn stop_all(&self) {
        let _ = self.stop_core();
        let _ = self.stop_agent();
    }
}

impl Drop for ProcessManager {
    fn drop(&mut self) {
        self.stop_all();

        #[cfg(windows)]
        unsafe {
            let _ = CloseHandle(self.job_handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_process_state_enum() {
        let stopped = ProcessState::Stopped;
        let failed = ProcessState::Failed("test error".to_string());

        assert!(matches!(stopped, ProcessState::Stopped));
        assert!(matches!(failed, ProcessState::Failed(_)));
    }

    #[test]
    fn test_process_status_serialization() {
        let status = ProcessStatus {
            name: "test".to_string(),
            state: ProcessState::Running,
            pid: Some(1234),
            uptime_seconds: Some(60),
        };
        let json = serde_json::to_string(&status).unwrap();
        assert!(json.contains("Running"));
        assert!(json.contains("1234"));
    }

    #[test]
    fn test_process_manager_status_initial() {
        let manager = ProcessManager::new(PathBuf::from(".")).unwrap();
        let status = manager.get_status();
        assert_eq!(status.len(), 2);
        assert_eq!(status[0].name, "naval-aviation-core");
        assert_eq!(status[1].name, "agent-service");
    }
}
