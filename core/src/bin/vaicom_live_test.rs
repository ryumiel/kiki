//! VAICOM Live Test Utility
//!
//! This utility provides a way to test VAICOM PRO integration in real-time or via batch mode.
//! It can be used to verify that comm intents are correctly recognized and executed by DCS.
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
use naval_aviation_core::vaicom::live_test::checks::{
    CommandCheck, CommandCheckConfig, ConnectionCheck, RadioFrequencyCheck, StateParsingCheck,
};
use naval_aviation_core::vaicom::live_test::{
    capture_vaicom_state, capture_vaicom_state_debug, CheckResult, ExpectationsLoader,
    LiveTestExpectations, LiveTestRepl, LiveTestResult,
};
use naval_aviation_core::vaicom::radio::VaicomRadioState;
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
}

fn main() -> ExitCode {
    let args = Args::parse();
    if args.batch {
        run_batch(args)
    } else {
        run_repl();
        ExitCode::SUCCESS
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

    if !connection_ok {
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
            let cmd_check = CommandCheck::with_config(cmd_config);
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
