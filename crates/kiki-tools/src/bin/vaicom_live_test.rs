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
    let args = Args::parse();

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
        return run_send_intent(args);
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

fn run_send_intent(args: Args) -> ExitCode {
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
        let client = kiki_dcs::vaicom::VaicomClient::new()
            .await
            .map_err(|e| e.to_string())?;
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
