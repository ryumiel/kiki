mod checklists;
mod comms;
mod context;
mod contracts;
mod dcs_bios;
mod dcs_lua;
mod ingest;
mod jester;
mod logging;
mod messages;
mod mission;
mod overlay;
mod rules;
mod runtime;
mod sim;
mod tool_bridge;
mod transport;
mod vaicom;

use clap::Parser;

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    /// Enable VAICOM integration
    #[arg(long, default_value_t = false)]
    vaicom: bool,
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    if let Err(e) = runtime::run(args.vaicom).await {
        eprintln!("[Core] Fatal error: {}", e);
        std::process::exit(1);
    }
}
