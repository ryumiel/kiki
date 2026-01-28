use clap::Parser;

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
    run(args);
}

fn run(args: Args) {
    println!("VAICOM Live Test Skeleton");
    println!("Arguments: {:?}", args);
    // TODO: Implement actual logic
}
