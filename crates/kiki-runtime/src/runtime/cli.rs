use std::time::Duration;

use kiki_core::config_registry::NetworkConfig;
use log::info;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

use super::{CoreRuntime, CoreRuntimeConfig, RequiredTasks, StartupListeners};

// Preserve the original target for existing runtime log filters.
const LOG_TARGET: &str = "kiki_runtime::runtime";

/// Runtime entrypoint used by the standalone `kiki-cli` binary.
///
/// `data_dir: None` is intentional: the headless path has no writable data directory,
/// so no IPC token file is written and IPC auth is disabled. There is therefore no
/// token file to clean up on shutdown. The GUI path (RuntimeWiring) provides a
/// data_dir and calls RuntimeWiring::shutdown() which removes the token file.
///
/// # Parameters
/// * `network` — the process-scoped `NetworkConfig` snapshot. Caller
///   resolves this via `kiki_core::bootstrap::resolve_network_config()`
///   at the process edge so every listener and handshake in this
///   process observes the same bind address and ports. `NetworkConfig`
///   is not re-resolved below this call and network env vars
///   (`CORE_BIND_ADDR`, `CORE_HTTP_PORT`, …) are not re-read past the
///   process edge. Other env-driven subsystems (IPC token, DCS-BIOS
///   dir, …) still read their own env vars legitimately.
pub async fn run(network: NetworkConfig) -> Result<(), Box<dyn std::error::Error>> {
    let (shutdown_tx, shutdown_rx) = broadcast::channel(1);
    // Windows invokes its default termination handler if a repeat interrupt
    // finds no Tokio subscriber. Keep the receiver alive through cleanup.
    #[cfg(windows)]
    let mut interrupts = tokio::signal::windows::ctrl_c();
    #[cfg(windows)]
    let stop = async {
        let receiver = interrupts
            .as_mut()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        receiver
            .recv()
            .await
            .ok_or_else(|| std::io::Error::other("Ctrl+C stream closed"))
    };
    #[cfg(not(windows))]
    let stop = tokio::signal::ctrl_c();

    // Keep custody until the last join, including when startup is cancelled.
    let mut owner = None;
    supervise_cli(shutdown_tx, stop, async |tasks| {
        owner = Some(crate::configuration::ConfigurationOwner::current()?);
        start_cli(network, shutdown_rx, tasks).await
    })
    .await
}

async fn start_cli(
    network: NetworkConfig,
    shutdown_rx: broadcast::Receiver<()>,
    tasks: &mut Vec<JoinHandle<()>>,
) -> Result<RequiredTasks, Box<dyn std::error::Error>> {
    info!(target: LOG_TARGET, "Starting Naval Aviation Core...");
    let settings = crate::settings::get_settings().ok();
    let dcs_bios_dir = kiki_dcs::resolve_dcs_bios_dir(
        settings
            .as_ref()
            .and_then(|s| s.dcs.saved_games_path.as_deref()),
        settings.as_ref().is_none_or(|s| s.dcs.auto_detect),
    );

    let (control, http) = crate::application::bind_core_listeners(&network).await?;
    let (handles, required) = CoreRuntime::start_core(
        CoreRuntimeConfig {
            vaicom_mode: true,
            session_dir: None,
            data_dir: None,
            dcs_bios_dir,
            dcs_install_dir: settings.and_then(|s| s.dcs.install_path).map(Into::into),
            network,
        },
        shutdown_rx,
        StartupListeners::Standalone { control, http },
        tasks,
    )
    .await;
    *tasks = handles.task_handles;
    Ok(required)
}

async fn supervise_cli(
    shutdown_tx: broadcast::Sender<()>,
    stop: impl std::future::Future<Output = std::io::Result<()>>,
    start: impl std::ops::AsyncFnOnce(
        &mut Vec<JoinHandle<()>>,
    ) -> Result<RequiredTasks, Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    use futures_util::{stream::FuturesUnordered, StreamExt};

    let mut handles = Vec::new();
    tokio::pin!(stop);
    // Poll first to install Ctrl+C before acquiring any resources.
    let startup = tokio::select! {
        biased;
        signal = &mut stop => signal.map(|_| None).map_err(|e| format!("Ctrl+C failed: {e}")),
        result = start(&mut handles) => result.map(Some).map_err(|e| e.to_string()),
    };
    let outcome = match startup {
        Ok(Some(required)) => wait_for_cli_stop(required, &mut handles, stop).await,
        Ok(None) => Ok(()),
        Err(error) => Err(error),
    };
    info!(target: LOG_TARGET, "Shutting down...");
    let _ = shutdown_tx.send(());

    let mut failures: Vec<_> = outcome.err().into_iter().collect();
    let mut pending: FuturesUnordered<_> = handles.into_iter().collect();
    let deadline = Duration::from_secs(5);
    if tokio::time::timeout(deadline, async {
        while let Some(result) = pending.next().await {
            if let Err(error) = result {
                failures.push(format!("Core task join failed: {error}"));
            }
        }
    })
    .await
    .is_err()
    {
        for task in pending.iter() {
            task.abort();
        }
        failures.push(format!("Core shutdown timed out after {deadline:?}"));
    }
    if !failures.is_empty() {
        return Err(failures.join("; ").into());
    }

    info!(target: LOG_TARGET, "Shutdown complete.");
    Ok(())
}

async fn wait_for_cli_stop(
    RequiredTasks {
        mut control,
        mut http,
    }: RequiredTasks,
    handles: &mut Vec<JoinHandle<()>>,
    stop: impl std::future::Future<Output = std::io::Result<()>>,
) -> Result<(), String> {
    tokio::pin!(stop);
    // A stop may have arrived during the final synchronous startup work.
    let mut ready = false;
    let (listener, result) = loop {
        tokio::select! {
            biased;
            result = &mut control => {
                handles.push(http);
                break ("Core control WebSocket", result);
            }
            result = &mut http => {
                handles.push(control);
                break ("HTTP", result);
            }
            signal = &mut stop => {
                handles.extend([control, http]);
                return signal.map_err(|e| format!("Ctrl+C failed: {e}"));
            }
            () = std::future::ready(()), if !ready => {
                info!(target: LOG_TARGET, "Ready. Press Ctrl+C to stop.");
                ready = true;
            }
        }
    };
    let reason = match result {
        Ok(()) => "returned unexpectedly",
        Err(error) if error.is_panic() => "panicked",
        Err(_) => "was cancelled",
    };
    Err(format!("{listener} listener {reason}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::sync::mpsc;

    async fn wait_for_completion(task: tokio::task::AbortHandle) {
        tokio::time::timeout(Duration::from_secs(1), async {
            while !task.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn cli_stop_during_acquisition_joins_partial_tasks_once() {
        let (shutdown, mut worker) = broadcast::channel(2);
        let mut observed = shutdown.subscribe();
        let (request, mut signal) = mpsc::channel(2);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mut joined = None;
        let run = supervise_cli(
            shutdown,
            async { signal.recv().await.unwrap() },
            async |tasks| {
                let task = tokio::spawn(async move {
                    worker.recv().await.unwrap();
                    drop(listener);
                });
                joined = Some(task.abort_handle());
                tasks.push(task);
                std::future::pending().await
            },
        );
        let mut run = Box::pin(run);
        assert!(futures_util::poll!(&mut run).is_pending());
        request.try_send(Ok(())).unwrap();
        request.try_send(Ok(())).unwrap();
        tokio::time::timeout(Duration::from_secs(1), run)
            .await
            .unwrap()
            .unwrap();
        observed.try_recv().unwrap();
        assert!(observed.try_recv().is_err());
        assert!(joined.unwrap().is_finished());
        tokio::net::TcpListener::bind(address).await.unwrap();
    }

    #[tokio::test]
    async fn cli_signal_registration_failure_skips_acquisition() {
        let (shutdown, mut observed) = broadcast::channel(1);
        let error = supervise_cli(
            shutdown,
            std::future::ready(Err(std::io::Error::other("registration"))),
            async |_| panic!("startup after signal error"),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "Ctrl+C failed: registration");
        observed.try_recv().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn cli_clean_signal_cannot_mask_a_failed_or_stuck_join() {
        for timeout in [false, true] {
            let (shutdown, mut control_stop) = broadcast::channel(1);
            let mut http_stop = shutdown.subscribe();
            let (request, signal) = tokio::sync::oneshot::channel();
            let result = supervise_cli(shutdown, async { signal.await.unwrap() }, async |tasks| {
                tasks.push(tokio::spawn(async move {
                    if timeout {
                        std::future::pending::<()>().await;
                    }
                    panic!("injected task failure");
                }));
                // The stop becomes observable during the final startup poll.
                request.send(Ok(())).unwrap();
                Ok(RequiredTasks {
                    control: tokio::spawn(async move { control_stop.recv().await.unwrap() }),
                    http: tokio::spawn(async move { http_stop.recv().await.unwrap() }),
                })
            })
            .await
            .unwrap_err()
            .to_string();
            if timeout {
                assert_eq!(result, "Core shutdown timed out after 5s");
            } else {
                assert!(result.starts_with("Core task join failed:"), "{result}");
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn cli_shutdown_preserves_signal_and_join_errors_through_timeout() {
        let (shutdown, mut observed) = broadcast::channel(2);
        let mut peer = shutdown.subscribe();
        let (request, signal) = tokio::sync::oneshot::channel();
        let stuck = tokio::spawn(std::future::pending());
        let aborted = stuck.abort_handle();
        let run = supervise_cli(shutdown, async { signal.await.unwrap() }, async |tasks| {
            tasks.push(stuck);
            Ok(RequiredTasks {
                control: tokio::spawn(async move {
                    peer.recv().await.unwrap();
                    panic!("injected task failure");
                }),
                http: tokio::spawn(std::future::pending()),
            })
        });
        tokio::pin!(run);
        assert!(futures_util::poll!(&mut run).is_pending());
        let start = tokio::time::Instant::now();
        request
            .send(Err(std::io::Error::other("signal lost")))
            .unwrap();
        let error = run.await.unwrap_err().to_string();
        assert_eq!(start.elapsed(), Duration::from_secs(5));
        assert!(
            error.starts_with("Ctrl+C failed: signal lost; Core task join failed:"),
            "{error}"
        );
        assert!(error.contains("timed out after 5s"), "{error}");
        observed.try_recv().unwrap();
        assert!(observed.try_recv().is_err());
        tokio::task::yield_now().await;
        assert!(aborted.is_finished());
    }

    #[tokio::test]
    async fn cli_required_listener_loss_at_and_after_ready() {
        for listener in ["HTTP", "Core control WebSocket"] {
            for panic in [false, true] {
                for already_finished in [false, true] {
                    let (shutdown, mut peer) = broadcast::channel(1);
                    let mut requested = shutdown.subscribe();
                    let (inject, trigger) = tokio::sync::oneshot::channel();
                    let failed = tokio::spawn(async move {
                        trigger.await.unwrap();
                        assert!(!panic, "injected listener panic");
                    });
                    let task = failed.abort_handle();
                    let sibling = tokio::spawn(async move { peer.recv().await.unwrap() });
                    let drained = sibling.abort_handle();
                    let (control, http) = if listener == "HTTP" {
                        (sibling, failed)
                    } else {
                        (failed, sibling)
                    };
                    let run = supervise_cli(shutdown, std::future::pending(), async |_| {
                        Ok(RequiredTasks { control, http })
                    });
                    tokio::pin!(run);
                    if !already_finished {
                        assert!(futures_util::poll!(&mut run).is_pending());
                    }
                    inject.send(()).unwrap();
                    if already_finished {
                        // Simulate a task finishing between spawn and the first select.
                        wait_for_completion(task).await;
                    }
                    let error = tokio::time::timeout(Duration::from_secs(1), run)
                        .await
                        .expect("CLI waited for operator input")
                        .unwrap_err();
                    let reason = if panic {
                        "panicked"
                    } else {
                        "returned unexpectedly"
                    };
                    assert_eq!(error.to_string(), format!("{listener} listener {reason}"));
                    requested.try_recv().expect("shutdown was not requested");
                    assert!(drained.is_finished());
                }
            }
        }
    }

    #[tokio::test]
    async fn cli_audio_loss_keeps_core_available_until_intentional_stop() {
        let (shutdown, mut control_stop) = broadcast::channel(1);
        let mut http_stop = shutdown.subscribe();
        let control = tokio::spawn(async move { control_stop.recv().await.unwrap() });
        let http = tokio::spawn(async move { http_stop.recv().await.unwrap() });
        let audio = tokio::spawn(async {});
        let audio_task = audio.abort_handle();
        let tasks = [control.abort_handle(), http.abort_handle()];
        let (stop, signal) = tokio::sync::oneshot::channel();
        let run = supervise_cli(
            shutdown,
            async {
                signal.await.unwrap();
                Ok(())
            },
            async |tasks| {
                tasks.push(audio);
                Ok(RequiredTasks { control, http })
            },
        );
        tokio::pin!(run);
        assert!(futures_util::poll!(&mut run).is_pending());
        wait_for_completion(audio_task).await;
        assert!(futures_util::poll!(&mut run).is_pending());
        assert!(tasks.iter().all(|task| !task.is_finished()));
        stop.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(1), run)
            .await
            .unwrap()
            .unwrap();
        assert!(tasks.iter().all(|task| task.is_finished()));
    }
}
