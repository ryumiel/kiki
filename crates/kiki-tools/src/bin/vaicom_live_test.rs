//! VAICOM Live Test Utility
//!
//! This utility provides a way to test VAICOM PRO integration in real-time or via batch mode.
//! Batch checks correlate sent commands with radio traffic; simulator outcomes remain unconfirmed.
//!
//! # Usage
//!
//! ## REPL Mode (Interactive)
//! ```bash
//! cargo run --bin vaicom-live-test
//! ```
//!
//! ## Batch Mode
//! ```bash
//! cargo run --bin vaicom-live-test -- --batch --expect path/to/expectations.yaml
//! ```

use clap::Parser;
use kiki_tools::live_test::checks::{
    CommandCheck, CommandCheckConfig, ConnectionCheck, RadioFrequencyCheck, StateParsingCheck,
};
use kiki_tools::live_test::{
    capture_vaicom_state, capture_vaicom_state_debug, CheckResult, ExpectationsLoader,
    LiveTestExpectations, LiveTestRepl, LiveTestResult,
};
use kiki_tools::vaicom::intents::INTENT_TO_VAICOM;
use kiki_tools::vaicom::radio::VaicomRadioState;
use std::process::ExitCode;
use std::time::Duration;

/// VAICOM Live Test Utility
#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Run in batch mode
    #[arg(long)]
    batch: bool,

    /// Timeout in milliseconds
    #[arg(long, default_value_t = 5000)]
    timeout_ms: u64,

    /// Path to expectations YAML file
    #[arg(long)]
    expect: Option<String>,

    /// IP address to bind to
    #[arg(long, default_value = "127.0.0.1")]
    bind_ip: String,

    /// Enable debug output
    #[arg(long)]
    debug: bool,

    /// Send a comm intent directly (e.g. COMMS.GROUND_POWER_ON)
    #[arg(long)]
    send_intent: Option<String>,

    /// List all available intents
    #[arg(long)]
    list_intents: bool,

    /// Show current VAICOM state (theatre, callsign, radios, recipients)
    #[arg(long)]
    status: bool,
}

fn main() -> ExitCode {
    run(
        Args::parse(),
        #[cfg(test)]
        None,
    )
}

fn run(args: Args, #[cfg(test)] fixture_target: Option<std::net::SocketAddr>) -> ExitCode {
    if args.list_intents {
        println!("Available VAICOM intents:");
        for (id, dcsid, wmsg_id) in INTENT_TO_VAICOM {
            println!("  {:<40} dcsid={:<40} wmsg={}", id, dcsid, wmsg_id);
        }
        return ExitCode::SUCCESS;
    }

    if args.status {
        return run_status(args);
    }

    if args.send_intent.is_some() {
        return run_send_intent(
            args,
            #[cfg(test)]
            fixture_target,
        );
    }

    if args.batch {
        run_batch(args)
    } else {
        run_repl();
        ExitCode::SUCCESS
    }
}

fn run_status(args: Args) -> ExitCode {
    let timeout = Duration::from_millis(args.timeout_ms);

    let state = if args.debug {
        capture_vaicom_state_debug(&args.bind_ip, timeout)
    } else {
        capture_vaicom_state(&args.bind_ip, timeout)
    };

    match state {
        Some(s) => {
            println!("VAICOM Status: Connected");
            println!("  Theatre:  {}", s.theatre().unwrap_or("unknown"));
            println!("  Callsign: {}", s.player_callsign().unwrap_or("unknown"));
            if let Some(ref c2) = s.chunk2 {
                println!("  Airborne: {}", c2.airborne.unwrap_or(false));
                if let Some(ref radios) = c2.radios {
                    println!("  Radios:");
                    for r in radios {
                        println!("    {} @ {:.1} MHz", r.name, r.freq / 1_000_000.0);
                    }
                }
            }
            if let Some(ref c4) = s.chunk4 {
                if let Some(ref recipients) = c4.availablerecipients {
                    let total: usize = recipients.values().map(|v| v.len()).sum();
                    println!("  Recipients ({}):", total);
                    for (category, recs) in recipients {
                        for r in recs {
                            let freq_str = r
                                .freq
                                .map(|f| format!(" @ {:.1} MHz", f / 1_000_000.0))
                                .unwrap_or_default();
                            println!("    [{}] {}{}", category, r.callsign, freq_str);
                        }
                    }
                }
            }
            ExitCode::SUCCESS
        }
        None => {
            eprintln!(
                "VAICOM Status: Not connected (no state received within {}ms)",
                args.timeout_ms
            );
            ExitCode::from(1)
        }
    }
}

fn run_send_intent(
    args: Args,
    #[cfg(test)] fixture_target: Option<std::net::SocketAddr>,
) -> ExitCode {
    let intent_id = args.send_intent.as_ref().unwrap();

    let rt = match tokio::runtime::Runtime::new() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("Failed to create async runtime: {}", e);
            return ExitCode::from(2);
        }
    };

    let result = rt.block_on(async {
        let catalog =
            kiki_core::intents::IntentCatalog::load_default().map_err(|e| e.to_string())?;
        use kiki_dcs::vaicom::VaicomClient;
        #[cfg(test)]
        let client = match fixture_target {
            Some(target) => VaicomClient::with_target(target).await,
            None => VaicomClient::new().await,
        };
        #[cfg(not(test))]
        let client = VaicomClient::new().await;
        let client = client.map_err(|e| e.to_string())?;
        kiki_dcs::vaicom::send_intent_direct(&client, &catalog, intent_id)
            .await
            .map_err(|e| format!("{}", e))
    });

    match result {
        Ok(kiki_dcs::vaicom::CommResult::Executed) => {
            println!("Sent {} via VAICOM", intent_id);
            ExitCode::SUCCESS
        }
        Ok(kiki_dcs::vaicom::CommResult::Blocked { reason, .. }) => {
            eprintln!("Intent {} blocked: {}", intent_id, reason);
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("Failed to send {}: {}", intent_id, e);
            ExitCode::from(1)
        }
    }
}

fn run_batch(args: Args) -> ExitCode {
    let mut checks: Vec<CheckResult> = Vec::new();

    let expectations: Option<LiveTestExpectations> = if let Some(ref path) = args.expect {
        match ExpectationsLoader::load_from_file(path) {
            Ok(exp) => Some(exp),
            Err(e) => {
                eprintln!("Failed to load expectations from '{}': {}", path, e);
                return ExitCode::from(2);
            }
        }
    } else {
        None
    };

    let timeout = Duration::from_millis(args.timeout_ms);

    let conn_check = ConnectionCheck {
        timeout,
        bind_ip: args.bind_ip.clone(),
        ..Default::default()
    };
    let conn_result = conn_check.run();
    let connection_ok = conn_result.success;
    checks.push(conn_result);

    if !connection_ok || (expectations.is_none() && !args.debug) {
        return finish_batch(checks);
    }

    let state = if args.debug {
        capture_vaicom_state_debug(&args.bind_ip, timeout)
    } else {
        capture_vaicom_state(&args.bind_ip, timeout)
    };

    if let Some(ref exp) = expectations {
        if let Some(ref vaicom_state) = state {
            let state_result = StateParsingCheck::perform(vaicom_state, exp);
            checks.push(state_result);

            if let Some(radio_state) = VaicomRadioState::from_state(vaicom_state) {
                let radio_result =
                    RadioFrequencyCheck::check(&radio_state, exp.expected_radio_freq);
                checks.push(radio_result);
            } else {
                checks.push(CheckResult {
                    name: "Radio Frequency".to_string(),
                    success: false,
                    message: Some("No radio state available (missing Chunk2)".to_string()),
                });
            }
        } else {
            checks.push(CheckResult {
                name: "State Parsing".to_string(),
                success: false,
                message: Some("Failed to capture VAICOM state within timeout".to_string()),
            });
            checks.push(CheckResult {
                name: "Radio Frequency".to_string(),
                success: false,
                message: Some("Skipped (no state captured)".to_string()),
            });
        }

        if !exp.command_tests.is_empty() {
            let rt = match tokio::runtime::Runtime::new() {
                Ok(r) => r,
                Err(e) => {
                    checks.push(CheckResult {
                        name: "Command Tests".to_string(),
                        success: false,
                        message: Some(format!("Failed to create async runtime: {}", e)),
                    });
                    return finish_batch(checks);
                }
            };

            let cmd_config = CommandCheckConfig {
                response_timeout: timeout,
                ..Default::default()
            };
            let cmd_check = CommandCheck::with_config(cmd_config).with_state(state.as_ref());
            let cmd_results = rt.block_on(cmd_check.run_all(&exp.command_tests));
            checks.extend(cmd_results);
        }
    }

    finish_batch(checks)
}

fn finish_batch(checks: Vec<CheckResult>) -> ExitCode {
    let overall_success = checks.iter().all(|c| c.success);

    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| format!("{}", d.as_secs()))
        .unwrap_or_else(|_| "0".to_string());

    let result = LiveTestResult {
        timestamp,
        checks,
        overall_success,
    };

    match serde_json::to_string_pretty(&result) {
        Ok(json) => println!("{}", json),
        Err(e) => eprintln!("Failed to serialize result: {}", e),
    }

    if overall_success {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_repl() {
    match LiveTestRepl::new() {
        Ok(mut repl) => repl.run(),
        Err(e) => eprintln!("Failed to start REPL: {}", e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{SocketAddr, UdpSocket};
    use std::process::Command;

    const TEST_INTENT: &str = "KIKI_TEST_UNSUPPORTED_VAICOM_INTENT";
    const TEST_TARGET: &str = "KIKI_TEST_UNSUPPORTED_VAICOM_TARGET";

    #[test]
    fn unsupported_direct_intents_report_failure() {
        let capture = UdpSocket::bind("127.0.0.1:0").unwrap();
        let capture =
            if capture.local_addr().unwrap().port() == kiki_dcs::vaicom::VAICOM_DEFAULT_PORT {
                // Hold the first socket until another port has been assigned.
                UdpSocket::bind("127.0.0.1:0").unwrap()
            } else {
                capture
            };
        capture.set_nonblocking(true).unwrap();
        let target = capture.local_addr().unwrap().to_string();
        let catalog =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contracts/intents");
        for intent in [
            "COMMS.CARRIER_BOLTER",
            "COMMS.CARRIER_WAVEOFF",
            "COMMS.CARRIER_DECLARE_EMERGENCY",
            "COMMS.CARRIER_REQUEST_TAXI_TO_CAT",
        ] {
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "tests::unsupported_direct_intent_child",
                    "--nocapture",
                ])
                .env("INTENT_DEFINITIONS_DIR", &catalog)
                .env(TEST_INTENT, intent)
                .env(TEST_TARGET, &target)
                .output()
                .unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert_eq!(output.status.code(), Some(1), "{intent}: {stderr}");
            assert!(stderr.contains("NOT_IMPLEMENTED"), "{intent}: {stderr}");
            assert!(!String::from_utf8_lossy(&output.stdout).contains("Sent"));
            let mut packet = [0; 2048];
            assert!(matches!(
                capture.recv(&mut packet),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock
            ));
        }
    }

    #[test]
    #[ignore = "subprocess for the unsupported VAICOM intent fixture"]
    fn unsupported_direct_intent_child() {
        let Ok(intent) = std::env::var(TEST_INTENT) else {
            return;
        };
        let target: SocketAddr = std::env::var(TEST_TARGET).unwrap().parse().unwrap();
        assert!(target.ip().is_loopback());
        assert_ne!(target.port(), kiki_dcs::vaicom::VAICOM_DEFAULT_PORT);
        let args = Args::parse_from(["vaicom-live-test", "--send-intent", &intent]);
        assert_eq!(run(args, Some(target)), ExitCode::from(1));
        std::process::exit(1);
    }
}
