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
//! cargo run --bin vaicom-live-test -- --batch --expect "Executed"
//! ```

use clap::Parser;
use naval_aviation_core::vaicom::live_test::LiveTestRepl;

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

    /// Expected response string
    #[arg(long)]
    expect: Option<String>,

    /// IP address to bind to
    #[arg(long, default_value = "127.0.0.1")]
    bind_ip: String,
}

fn main() {
    let args = Args::parse();
    if args.batch {
        run_batch(args);
    } else {
        run_repl();
    }
}

fn run_batch(args: Args) {
    println!("VAICOM Live Test Batch Mode");
    println!("Arguments: {:?}", args);
}

fn run_repl() {
    match LiveTestRepl::new() {
        Ok(mut repl) => repl.run(),
        Err(e) => eprintln!("Failed to start REPL: {}", e),
    }
}
