//! Windows Integration's existing-instance command path; never constructs a GUI owner.
use crate::bootstrap::ApplicationRole;
use kiki_runtime::{
    application::integration::{connect_lifecycle, LifecycleControl, LifecycleDispatcher},
    IntegrationAdminError,
};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    sync::{
        atomic::{AtomicBool, AtomicU8, Ordering},
        Arc,
    },
};
use tauri::Manager;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Show,
    Hide,
    Quit,
    Status,
}
#[derive(Debug, PartialEq, Eq)]
struct Invocation {
    action: Action,
    wait: bool,
    json: bool,
}

fn parse(args: &[OsString]) -> Result<Invocation, &'static str> {
    let mut action = None;
    let (mut wait, mut json) = (false, false);
    for arg in args {
        let next = match arg.to_str() {
            Some("--show") => Some(Action::Show),
            Some("--hide") => Some(Action::Hide),
            Some("--quit") => Some(Action::Quit),
            Some("--status") => Some(Action::Status),
            Some("--wait") if !wait => {
                wait = true;
                None
            }
            Some("--json") if !json => {
                json = true;
                None
            }
            _ => return Err("unsupported or repeated Integration command argument"),
        };
        if let Some(next) = next {
            if action.replace(next).is_some() {
                return Err("select exactly one Integration action");
            }
        }
    }
    let action = action.ok_or("select --show, --hide, --quit or --status")?;
    if wait && action != Action::Quit {
        return Err("--wait requires --quit");
    }
    if json && action != Action::Status {
        return Err("--json requires --status");
    }
    Ok(Invocation { action, wait, json })
}

/// None preserves ordinary launch and the existing stopped identity actions.
pub(crate) fn run_if_requested() -> Option<u8> {
    if ApplicationRole::from_target(env!("CARGO_BIN_NAME")) != Some(ApplicationRole::Integration) {
        return None;
    }
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty()
        || matches!(args.as_slice(), [flag] if flag == "--initialize-identity" || flag == "--finish-pending-identity")
    {
        return None;
    }
    Some(match parse(&args) {
        Err(error) => {
            eprintln!("{error}");
            2
        }
        Ok(invocation) => {
            let result = (|| {
                let paths = kiki_core::paths::AppPaths::resolve()
                    .map_err(|_| (4, "local application paths unavailable".to_owned()))?;
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| (4, "command runtime unavailable".to_owned()))?;
                runtime.block_on(execute(&paths, &invocation))
            })();
            match result {
                Ok(output) => {
                    println!("{output}");
                    0
                }
                Err((code, error)) => {
                    eprintln!("{error}");
                    code
                }
            }
        }
    })
}

/// Source authority for the CLI's format-1 output, separate from wire envelopes.
#[derive(serde::Serialize)]
struct StatusOutput<'a> {
    format_version: u8,
    running: bool,
    target_id: &'a str,
    instance_id: Option<&'a str>,
    process_id: Option<u32>,
    runtime_instance_id: Option<&'a str>,
    runtime_state: Option<&'a str>,
    presentation_state: Option<&'a str>,
    retirement_state: Option<&'a str>,
}

fn status_json(target: String, reply: Option<&Value>) -> Value {
    let text = |key| reply.and_then(|value| value[key].as_str());
    serde_json::to_value(StatusOutput {
        format_version: 1,
        running: reply.is_some(),
        target_id: &target,
        instance_id: text("instance_id"),
        process_id: reply
            .and_then(|value| value["process_id"].as_u64())
            .and_then(|id| u32::try_from(id).ok()),
        runtime_instance_id: text("runtime_instance_id"),
        runtime_state: text("runtime_state"),
        presentation_state: text("presentation_state"),
        retirement_state: text("retirement_state"),
    })
    .expect("CLI status contains only JSON scalar fields")
}

async fn execute(
    paths: &kiki_core::paths::AppPaths,
    invocation: &Invocation,
) -> Result<String, (u8, String)> {
    let failure = |error: IntegrationAdminError| (4, error.to_string());
    let (target, client) = connect_lifecycle(paths).await.map_err(failure)?;
    let Some(client) = client else {
        if invocation.action != Action::Status {
            return Err((3, "Integration is not running.".into()));
        }
        return Ok(if invocation.json {
            status_json(target.to_string(), None).to_string()
        } else {
            "Integration is not running.".into()
        });
    };
    // This is the same retained native observer admitted through authenticated hello.
    let process = client.peer_process();
    let result = match invocation.action {
        Action::Status => {
            let reply = client
                .request("lifecycle_status", json!({}))
                .await
                .map_err(failure)?;
            if reply["process_id"].as_u64() != Some(u64::from(process.id())) {
                return Err((4, "Integration process identity mismatch".into()));
            }
            if invocation.json {
                status_json(target.to_string(), Some(&reply)).to_string()
            } else {
                format!(
                    "Integration {} (PID {}): runtime {}, window {}, retirement {}.",
                    reply["instance_id"].as_str().unwrap_or("unavailable"),
                    process.id(),
                    reply["runtime_state"].as_str().unwrap_or("unavailable"),
                    reply["presentation_state"]
                        .as_str()
                        .unwrap_or("unavailable"),
                    reply["retirement_state"].as_str().unwrap_or("unavailable")
                )
            }
        }
        action => {
            let operation = match action {
                Action::Show => "show",
                Action::Hide => "hide",
                _ => "quit",
            };
            client
                .request(operation, json!({}))
                .await
                .map_err(failure)?;
            if invocation.wait {
                // Start exactly once after known acknowledgement. Releasing client must not
                // hold a pipe handle open and obstruct the owner's endpoint retirement.
                let started = tokio::time::Instant::now();
                let closing = client.begin_retirement();
                drop(client);
                let _ =
                    tokio::time::timeout_at(started + std::time::Duration::from_secs(5), closing)
                        .await;
                let remaining = (started + std::time::Duration::from_secs(5))
                    .saturating_duration_since(tokio::time::Instant::now());
                return match process.wait(remaining).await.map_err(failure)? {
                    Some(0) => Ok("Integration retired and exited.".into()),
                    Some(code) => Err((6, format!("Integration exited unsuccessfully ({code}); cleanup is not confirmed."))),
                    None => Err((5, "Integration retirement/exit was not confirmed within five seconds; owned cleanup continues.".into())),
                };
            }
            match action {
                Action::Show => "Integration window shown.",
                Action::Hide => "Integration window hidden.",
                _ => "Quit request accepted.",
            }
            .into()
        }
    };
    let _ = client.close().await;
    Ok(result)
}

/// Observation of the existing desktop cleanup owner, never permission to exit.
#[derive(Default)]
pub(crate) struct ExitObservation {
    phase: AtomicU8,
    confirmed: AtomicBool,
}
impl ExitObservation {
    // Tauri can call process::exit with the requested code when posting its
    // ExitRequested event fails. Before owned cleanup, zero must therefore be
    // represented by a nonzero request; the existing cleanup owner interprets
    // that request as an ordinary successful Quit only after retirement.
    pub(crate) const RETIREMENT_REQUEST: i32 = 125;

    pub(crate) fn request_code(&self, code: i32) -> i32 {
        if code == 0 && !self.confirmed.load(Ordering::Acquire) {
            Self::RETIREMENT_REQUEST
        } else {
            code
        }
    }

    pub(crate) fn completion_code(code: i32) -> i32 {
        if code == Self::RETIREMENT_REQUEST {
            0
        } else {
            code
        }
    }

    pub(crate) fn phase(&self, phase: u8) {
        self.phase.store(phase, Ordering::Release);
    }
    pub(crate) fn confirm(&self) {
        self.confirmed.store(true, Ordering::Release);
        self.phase(4);
    }
    pub(crate) fn successful(&self, native_code: i32) -> bool {
        native_code == 0 && self.confirmed.load(Ordering::Acquire)
    }
    fn retirement(&self) -> &'static str {
        match self.phase.load(Ordering::Acquire) {
            1 => "retiring",
            2 => "incomplete",
            3 => "failed",
            4 => "complete",
            _ => "not_requested",
        }
    }
}

pub(crate) fn dispatcher(
    app: tokio::sync::watch::Receiver<Option<tauri::AppHandle>>,
    observation: Arc<ExitObservation>,
) -> LifecycleDispatcher {
    Arc::new(move |action| {
        let app = app.borrow().clone();
        let observation = observation.clone();
        Box::pin(async move {
            let app = app.ok_or(IntegrationAdminError::Unavailable)?;
            let target = app.clone();
            let (send, receive) = tokio::sync::oneshot::channel();
            app.run_on_main_thread(move || {
                // An admitted Quit is owned even if its caller has gone away.
                if send.is_closed() && !matches!(action, LifecycleControl::Quit) {
                    return;
                }
                let _ = send.send(control_on_main(&target, action, &observation));
            })
            .map_err(|_| IntegrationAdminError::Unavailable)?;
            receive
                .await
                .map_err(|_| IntegrationAdminError::Unavailable)?
        })
    })
}

fn control_on_main(
    app: &tauri::AppHandle,
    action: LifecycleControl,
    observation: &ExitObservation,
) -> Result<Value, IntegrationAdminError> {
    match action {
        LifecycleControl::Hide if observation.phase.load(Ordering::Acquire) == 0 => {
            let hidden = crate::commands::process::set_main_visibility(app, false)
                && app
                    .get_webview_window("main")
                    .and_then(|window| window.is_visible().ok())
                    == Some(false);
            if hidden {
                Ok(json!({}))
            } else {
                Err(IntegrationAdminError::Unavailable)
            }
        }
        LifecycleControl::Hide => Err(IntegrationAdminError::Rejected("shutting_down".into())),
        LifecycleControl::Quit => {
            crate::request_product_exit(app, 0);
            Ok(json!({}))
        }
        LifecycleControl::Status => {
            let presentation = app
                .get_webview_window("main")
                .and_then(|window| window.is_visible().ok())
                .map_or(
                    "unavailable",
                    |visible| if visible { "visible" } else { "hidden" },
                );
            Ok(
                json!({"presentation_state":presentation,"retirement_state":observation.retirement()}),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn args(items: &[&str]) -> Vec<OsString> {
        items.iter().map(OsString::from).collect()
    }
    #[test]
    fn validates_the_complete_invocation_before_any_effect() {
        for items in [
            vec![],
            vec!["--wait"],
            vec!["--status", "--wait"],
            vec!["--quit", "--json"],
            vec!["--show", "--hide"],
            vec!["--quit", "--wait", "--wait"],
            vec!["--status", "--status"],
            vec!["--initialize-identity", "--status"],
            vec!["--unknown"],
        ] {
            assert!(parse(&args(&items)).is_err(), "{items:?}");
        }
        assert_eq!(
            parse(&args(&["--wait", "--quit"])).unwrap(),
            Invocation {
                action: Action::Quit,
                wait: true,
                json: false
            }
        );
        assert!(parse(&args(&["--status", "--json"])).unwrap().json);
    }
    #[test]
    fn zero_exit_requires_confirmed_cleanup_not_just_permission_or_loop_return() {
        let observation = ExitObservation::default();
        assert!(!observation.successful(0));
        for phase in 1..=3 {
            observation.phase(phase);
            assert!(!observation.successful(0));
        }
        observation.confirm();
        assert!(observation.successful(0));
        for code in [1, 256, -1, i32::MIN] {
            assert!(!observation.successful(code));
        }
    }
    #[test]
    fn framework_fallback_cannot_report_zero_before_owned_cleanup() {
        let observation = ExitObservation::default();
        for phase in 0..=3 {
            observation.phase(phase);
            let fallback = observation.request_code(0);
            assert_ne!(fallback, 0);
            assert!(!observation.successful(fallback));
            assert_eq!(ExitObservation::completion_code(fallback), 0);
        }
        observation.confirm();
        assert_eq!(observation.request_code(0), 0);
        for code in [1, 6, -1] {
            assert_eq!(observation.request_code(code), code);
            assert_eq!(ExitObservation::completion_code(code), code);
        }
    }
    #[test]
    fn not_running_json_does_not_invent_runtime_or_presentation() {
        let value = status_json("target".into(), None);
        assert_eq!(value["format_version"], 1);
        assert_eq!(value["running"], false);
        assert_eq!(value.as_object().unwrap().len(), 9);
        for key in [
            "instance_id",
            "process_id",
            "runtime_instance_id",
            "runtime_state",
            "presentation_state",
            "retirement_state",
        ] {
            assert!(value[key].is_null());
        }
    }
}
