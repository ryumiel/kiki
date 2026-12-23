use std::future::Future;

use kiki_runtime::application::{HeadlessApplication, HeadlessRetirement, HeadlessStartup};
use kiki_runtime::configuration::ConfigurationOwner;
use kiki_runtime::runtime::simulation::SimulationScenario;

#[cfg(all(test, windows))]
mod windows_interrupt;

#[derive(Debug)]
enum RunOutcome {
    Finished,
    CleanupUnconfirmed,
}

fn main() -> anyhow::Result<()> {
    kiki_core::logging::init_logging();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let outcome = runtime.block_on(run(&args, run_normal, |scenario| async move {
        kiki_runtime::runtime::simulation::run_simulation(
            kiki_core::config_registry::NetworkConfig::from_env(None),
            scenario,
        )
        .await
        .map_err(anyhow::Error::from_boxed)
    }))?;
    finish(outcome)
}

fn finish(outcome: RunOutcome) -> anyhow::Result<()> {
    match outcome {
        RunOutcome::Finished => Ok(()),
        RunOutcome::CleanupUnconfirmed => {
            // Dropping the runtime can block on the still-owned startup or
            // retirement worker. Let process exit apply the terminal policy.
            log::error!("Headless cleanup unconfirmed");
            std::process::exit(1)
        }
    }
}

async fn run<Normal, Simulation>(
    args: &[String],
    normal: impl FnOnce() -> Normal,
    simulate: impl FnOnce(SimulationScenario) -> Simulation,
) -> anyhow::Result<RunOutcome>
where
    Normal: Future<Output = anyhow::Result<RunOutcome>>,
    Simulation: Future<Output = anyhow::Result<()>>,
{
    if args.first().map(String::as_str) == Some("--simulate") {
        let scenario =
            SimulationScenario::parse(args.get(1).map(String::as_str).unwrap_or("ready"))
                .map_err(anyhow::Error::msg)?;
        simulate(scenario).await?;
        return Ok(RunOutcome::Finished);
    }
    if !args.is_empty() {
        anyhow::bail!(
            "Usage: kiki-headless [--simulate ready|unavailable|stale|rejected|execution-timeout]"
        );
    }
    normal().await
}

async fn run_normal() -> anyhow::Result<RunOutcome> {
    // Windows falls back to process termination if a repeat Ctrl+C finds no
    // subscriber. Keep the receiver in this scope through the entire Quit wait.
    #[cfg(windows)]
    let mut interrupts = tokio::signal::windows::ctrl_c()?;
    #[cfg(windows)]
    let stop = async {
        interrupts
            .recv()
            .await
            .ok_or_else(|| std::io::Error::other("Ctrl+C stream closed"))
    };
    #[cfg(not(windows))]
    let stop = tokio::signal::ctrl_c();
    let mut stop = std::pin::pin!(stop);
    // Install the handler before acquiring process configuration custody.
    if let std::task::Poll::Ready(result) =
        std::future::poll_fn(|cx| std::task::Poll::Ready(stop.as_mut().poll(cx))).await
    {
        result?;
        return Ok(RunOutcome::Finished);
    }

    let configuration = ConfigurationOwner::current()
        .map_err(|error| anyhow::anyhow!("Configuration unavailable: {}", error.code))?;
    let network = kiki_core::bootstrap::resolve_network_config();
    let application = HeadlessApplication::start(configuration, network);
    let result = tokio::select! {
        biased;
        signal = stop.as_mut() => signal.map_err(anyhow::Error::from),
        startup = application.startup() => match startup {
            HeadlessStartup::Ready if application.ready() => {
                log::info!("Headless mode ready. Press Ctrl+C to stop.");
                tokio::select! {
                    signal = stop.as_mut() => signal.map_err(anyhow::Error::from),
                    failure = application.runtime_failure() => failure
                        .map_or(Ok(()), |error| Err(anyhow::Error::new(error))),
                }
            }
            HeadlessStartup::Ready => Err(anyhow::anyhow!("Critical Core listener unavailable")),
            HeadlessStartup::Failed(error) => Err(anyhow::Error::new(error)),
            HeadlessStartup::Retiring => Ok(()),
        }
    };
    log::info!("Shutting down...");
    match application.quit().wait().await {
        HeadlessRetirement::Complete => result.map(|()| RunOutcome::Finished),
        HeadlessRetirement::Incomplete => {
            if let Err(error) = result {
                log::error!("{error:#}");
            }
            Ok(RunOutcome::CleanupUnconfirmed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn unconfirmed_cleanup_exits_nonzero() {
        const CHILD: &str = "KIKI_HEADLESS_UNCONFIRMED_EXIT_TEST";
        if std::env::var_os(CHILD).is_some() {
            kiki_core::logging::init_logging();
            finish(RunOutcome::CleanupUnconfirmed).unwrap();
            panic!("unconfirmed cleanup must terminate the process");
        }
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::unconfirmed_cleanup_exits_nonzero",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("RUST_LOG", "error")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).contains("Headless cleanup unconfirmed"));
    }

    #[tokio::test]
    async fn simulation_dispatch_awaits_each_scenario_without_normal_services() {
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
                || async { panic!("simulation must not start normal services") },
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
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn simulation_failure_from_existing_device_free_runner_propagates() {
        let error = run(
            &["--simulate".into()],
            || async { panic!("simulation must not start normal services") },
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
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "Invalid simulation bind address");
    }

    #[tokio::test]
    async fn usage_and_scenario_errors_bypass_startup_and_simulation() {
        for (args, expected) in [
            (vec!["--unknown".into()], "Usage: kiki-headless"),
            (
                vec!["--simulate".into(), "invalid".into()],
                "Unknown simulation scenario: invalid",
            ),
        ] {
            let error = run(
                &args,
                || async { panic!("invalid arguments must not start services") },
                |_| async { panic!("invalid arguments must not start simulation") },
            )
            .await
            .unwrap_err();
            assert!(error.to_string().starts_with(expected));
        }
    }
}
