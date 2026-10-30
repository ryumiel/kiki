use std::future::Future;
use std::sync::Arc;

use kiki_runtime::event_bus::{LoggingEventBus, RuntimeEventBus};
use kiki_runtime::headless::NullUxEventSink;
use kiki_runtime::runtime::simulation::SimulationScenario;
use kiki_runtime::ux_events::UxEventSink;
use kiki_runtime::wiring::RuntimeWiring;

fn main() -> anyhow::Result<()> {
    kiki_core::logging::init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    run(
        &args,
        start_normal,
        tokio::signal::ctrl_c(),
        |scenario| async move {
            kiki_runtime::runtime::simulation::run_simulation(
                kiki_core::config_registry::NetworkConfig::from_env(None),
                scenario,
            )
            .await
            .map_err(anyhow::Error::from_boxed)
        },
    )
}

// Keep the process boundary testable without constructing device-backed services.
fn run<Shutdown, Stop, Simulation>(
    args: &[String],
    start: impl FnOnce(tokio::runtime::Handle) -> anyhow::Result<Shutdown>,
    stop: Stop,
    simulate: impl FnOnce(SimulationScenario) -> Simulation,
) -> anyhow::Result<()>
where
    Shutdown: FnOnce(),
    Stop: Future<Output = std::io::Result<()>>,
    Simulation: Future<Output = anyhow::Result<()>>,
{
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    if args.first().map(String::as_str) == Some("--simulate") {
        let scenario =
            SimulationScenario::parse(args.get(1).map(String::as_str).unwrap_or("ready"))
                .map_err(anyhow::Error::msg)?;
        return runtime.block_on(async { simulate(scenario).await });
    }
    if !args.is_empty() {
        anyhow::bail!(
            "Usage: kiki-headless [--simulate ready|unavailable|stale|rejected|execution-timeout]"
        );
    }

    // ctrl_c installs its handler on first poll. Register before startup can
    // publish listeners, retaining the future so an early signal is not lost.
    let mut stop = std::pin::pin!(stop);
    let early_stop = runtime.block_on(std::future::poll_fn(|cx| {
        std::task::Poll::Ready(stop.as_mut().poll(cx))
    }));

    // Wiring construction and service startup synchronously block on this handle.
    // Keep them outside block_on, and retain the runtime through shutdown.
    let shutdown = start(runtime.handle().clone())?;
    let result = match early_stop {
        std::task::Poll::Ready(result) => result,
        std::task::Poll::Pending => runtime.block_on(stop),
    };
    log::info!("Shutting down...");
    shutdown();
    result.map_err(Into::into)
}

fn start_normal(rt: tokio::runtime::Handle) -> anyhow::Result<impl FnOnce()> {
    // Resolve the single process-scoped NetworkConfig at the edge.
    // Threaded into `RuntimeWiring::new` so every listener and handshake
    // in this headless process observes the same bind address and ports.
    let network = kiki_core::bootstrap::resolve_network_config();
    let wiring = RuntimeWiring::new(rt, network)?;
    wiring.restore_settings();

    #[cfg(windows)]
    {
        let _ = wiring.wire_vr();
    }

    let event_sink: Arc<dyn UxEventSink> = Arc::new(NullUxEventSink);
    let event_bus: Arc<dyn RuntimeEventBus> = Arc::new(LoggingEventBus);
    wiring.start_services(event_sink, event_bus);

    if let Some(msg) = wiring.startup_speech_error_for_ui() {
        log::warn!("Speech pipeline warning: {msg}");
    }

    log::info!("Headless mode ready. Press Ctrl+C to stop.");
    Ok(move || wiring.shutdown())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Duration;

    fn blocking_start(
        handle: tokio::runtime::Handle,
        stages: Arc<Mutex<Vec<&'static str>>>,
    ) -> anyhow::Result<impl FnOnce()> {
        handle.block_on(async { stages.lock().unwrap().push("construct") });
        handle.block_on(async { stages.lock().unwrap().push("services") });
        Ok(move || {
            handle.block_on(async { stages.lock().unwrap().push("shutdown") });
        })
    }

    #[test]
    fn normal_lifecycle_supports_sync_blocking_and_async_wait() {
        let stages = Arc::new(Mutex::new(Vec::new()));
        let startup_stages = stages.clone();
        let wait_stages = stages.clone();
        run(
            &[],
            move |handle| blocking_start(handle, startup_stages),
            async move {
                tokio::time::timeout(Duration::from_secs(1), async {
                    tokio::spawn(async { tokio::time::sleep(Duration::from_millis(1)).await })
                        .await
                        .unwrap();
                })
                .await
                .unwrap();
                wait_stages.lock().unwrap().push("signal");
                Ok(())
            },
            |_| async { panic!("normal startup must not enter simulation") },
        )
        .unwrap();
        assert_eq!(
            *stages.lock().unwrap(),
            ["construct", "services", "signal", "shutdown"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn sigint_during_startup_is_retained_until_shutdown() {
        const CHILD: &str = "KIKI_HEADLESS_EARLY_SIGNAL_TEST";
        if std::env::var_os(CHILD).is_some() {
            let stopped = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let shutdown_stopped = stopped.clone();
            run(
                &[],
                move |handle| {
                    // Exercise the synchronous startup boundary before returning
                    // control to the process runner's signal wait.
                    handle.block_on(async {});
                    let status = std::process::Command::new("kill")
                        .args(["-INT", &std::process::id().to_string()])
                        .status()
                        .unwrap();
                    assert!(status.success());
                    Ok(move || {
                        shutdown_stopped.store(true, std::sync::atomic::Ordering::SeqCst);
                    })
                },
                async {
                    tokio::time::timeout(Duration::from_secs(1), tokio::signal::ctrl_c())
                        .await
                        .expect("startup SIGINT must remain available")
                },
                |_| async { panic!("normal startup must not enter simulation") },
            )
            .unwrap();
            assert!(stopped.load(std::sync::atomic::Ordering::SeqCst));
            return;
        }

        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::sigint_during_startup_is_retained_until_shutdown",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            if child.try_wait().unwrap().is_some() {
                break;
            }
            if std::time::Instant::now() >= deadline {
                child.kill().unwrap();
                let output = child.wait_with_output().unwrap();
                panic!("early-signal subprocess exceeded deadline: {output:?}");
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "early-signal subprocess failed: {output:?}"
        );
    }

    #[tokio::test]
    #[should_panic(expected = "Cannot start a runtime from within a runtime")]
    async fn same_startup_inside_async_context_is_invalid() {
        let _ = blocking_start(
            tokio::runtime::Handle::current(),
            Arc::new(Mutex::new(Vec::new())),
        );
    }

    #[test]
    fn startup_failure_propagates_without_waiting() {
        let polls = std::cell::Cell::new(0);
        let result = run(
            &[],
            |_| Err::<fn(), _>(std::io::Error::other("startup failed").into()),
            std::future::poll_fn(|_| {
                polls.set(polls.get() + 1);
                std::task::Poll::Pending
            }),
            |_| async { panic!("normal startup must not enter simulation") },
        );
        let error = result.unwrap_err();
        assert_eq!(
            polls.get(),
            1,
            "register once without waiting after failure"
        );
        assert_eq!(error.to_string(), "startup failed");
        assert!(error.downcast_ref::<std::io::Error>().is_some());
    }

    #[test]
    fn signal_failure_propagates_after_synchronous_shutdown() {
        let stages = Arc::new(Mutex::new(Vec::new()));
        let startup_stages = stages.clone();
        let result = run(
            &[],
            move |handle| blocking_start(handle, startup_stages),
            async { Err(std::io::Error::other("signal failed")) },
            |_| async { panic!("normal startup must not enter simulation") },
        );
        let error = result.unwrap_err();
        assert_eq!(error.to_string(), "signal failed");
        assert!(error.downcast_ref::<std::io::Error>().is_some());
        assert_eq!(
            *stages.lock().unwrap(),
            ["construct", "services", "shutdown"]
        );
    }

    #[test]
    fn simulation_dispatch_awaits_each_scenario_without_normal_services() {
        for (argument, expected) in [
            (None, SimulationScenario::Ready),
            (Some("ready"), SimulationScenario::Ready),
            (Some("unavailable"), SimulationScenario::Unavailable),
            (Some("stale"), SimulationScenario::Stale),
            (Some("rejected"), SimulationScenario::Rejected),
            (
                Some("execution-timeout"),
                SimulationScenario::ExecutionTimeout,
            ),
        ] {
            let mut args = vec!["--simulate".into()];
            args.extend(argument.map(String::from));
            run(
                &args,
                |_| -> anyhow::Result<fn()> { panic!("simulation must not start normal services") },
                async { panic!("simulation owns its signal wait") },
                |scenario| async move {
                    assert_eq!(scenario, expected);
                    tokio::time::timeout(
                        Duration::from_secs(1),
                        tokio::spawn(async {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }),
                    )
                    .await
                    .unwrap()
                    .unwrap();
                    Ok(())
                },
            )
            .unwrap();
        }
    }

    #[test]
    fn simulation_failure_from_existing_device_free_runner_propagates() {
        let error = run(
            &["--simulate".into()],
            |_| -> anyhow::Result<fn()> { panic!("simulation must not start normal services") },
            async { panic!("simulation owns its signal wait") },
            |scenario| async move {
                let network = kiki_core::config_registry::NetworkConfig {
                    bind_host: "invalid".into(),
                    ..Default::default()
                };
                kiki_runtime::runtime::simulation::run_simulation(network, scenario)
                    .await
                    .map_err(anyhow::Error::from_boxed)
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "Invalid simulation bind address");
    }

    #[test]
    fn usage_and_scenario_errors_bypass_startup_and_simulation() {
        for (args, expected) in [
            (vec!["--unknown".into()], "Usage: kiki-headless"),
            (
                vec!["--simulate".into(), "invalid".into()],
                "Unknown simulation scenario: invalid",
            ),
        ] {
            let error = run(
                &args,
                |_| -> anyhow::Result<fn()> { panic!("invalid arguments must not start services") },
                async { panic!("invalid arguments must not wait for a signal") },
                |_| async { panic!("invalid arguments must not start simulation") },
            )
            .unwrap_err();
            assert!(error.to_string().starts_with(expected));
        }
    }
}
