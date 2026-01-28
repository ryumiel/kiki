use clap::Parser;
use naval_aviation_core::runtime;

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
