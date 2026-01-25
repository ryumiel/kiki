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

#[tokio::main]
async fn main() {
    if let Err(e) = runtime::run().await {
        eprintln!("[Core] Fatal error: {}", e);
        std::process::exit(1);
    }
}
