use clap::{Parser, Subcommand};
use naval_aviation_core::dcs_bios::replay::{CapturedMessage, ReplayHarness};
use naval_aviation_core::runtime;
use naval_aviation_core::vaicom::patcher::{
    detect_dcs_installation, detect_vaicom_source, PatchOperation, PatchStatus, PatcherConfig,
};
use std::fs;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket as TokioUdpSocket;

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Enable VAICOM integration
    #[arg(long, default_value_t = false)]
    vaicom: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    Doctor,
    /// Record DCS-BIOS UDP multicast traffic to JSON
    Trace {
        /// Output JSON file path
        #[arg(long, value_name = "FILE", required = true)]
        out: PathBuf,
        /// Begin recording
        #[arg(long, default_value_t = false)]
        start: bool,
        /// Stop after N seconds
        #[arg(long, value_name = "SECONDS")]
        duration_secs: Option<u64>,
    },
    /// Replay a captured DCS-BIOS JSON trace
    Replay {
        /// JSON file path to replay
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    match args.command {
        Some(Commands::Doctor) => {
            run_doctor();
        }
        Some(Commands::Trace {
            out,
            start,
            duration_secs,
        }) => {
            if let Err(e) = run_trace(out, start, duration_secs).await {
                eprintln!("[Core] Trace failed: {}", e);
                std::process::exit(1);
            }
        }
        Some(Commands::Replay { file }) => {
            if let Err(e) = run_replay(file) {
                eprintln!("[Core] Replay failed: {}", e);
                std::process::exit(1);
            }
        }
        None => {
            if let Err(e) = runtime::run(args.vaicom).await {
                eprintln!("[Core] Fatal error: {}", e);
                std::process::exit(1);
            }
        }
    }
}

fn run_doctor() {
    println!("naval-aviation-core doctor");
    println!("Port checks:");
    println!("  tcp 7200: {}", check_tcp_port(7200));
    println!("  tcp 7201: {}", check_tcp_port(7201));
    println!("  udp 33491: {}", check_udp_port(33491));
    println!("  udp 33492: {}", check_udp_port(33492));

    println!("VAICOM patch status: {}", check_vaicom_patch_status());
    println!("DCS-BIOS probe: {}", probe_dcs_bios());
}

async fn run_trace(
    out: PathBuf,
    start: bool,
    duration_secs: Option<u64>,
) -> Result<(), String> {
    if !start {
        return Err("trace requires --start".to_string());
    }

    let socket = TokioUdpSocket::bind("0.0.0.0:5010")
        .await
        .map_err(|e| format!("bind failed: {}", e))?;

    let multicast = Ipv4Addr::new(239, 255, 50, 10);
    socket
        .join_multicast_v4(multicast, Ipv4Addr::UNSPECIFIED)
        .map_err(|e| format!("join multicast failed: {}", e))?;

    println!("[Trace] Listening on 239.255.50.10:5010");

    let start_time = Instant::now();
    let mut buffer = [0u8; 4096];
    let mut messages: Vec<CapturedMessage> = Vec::new();
    let mut packet_count: u64 = 0;

    if let Some(duration_secs) = duration_secs {
        let duration_sleep = tokio::time::sleep(Duration::from_secs(duration_secs));
        tokio::pin!(duration_sleep);

        loop {
            tokio::select! {
                result = socket.recv_from(&mut buffer) => {
                    match result {
                        Ok((len, _)) => {
                            let timing = start_time.elapsed().as_secs_f64();
                            messages.push(CapturedMessage {
                                timing,
                                data: hex::encode(&buffer[..len]),
                            });
                            packet_count += 1;
                        }
                        Err(e) => {
                            return Err(format!("receive error: {}", e));
                        }
                    }
                }
                _ = &mut duration_sleep => {
                    println!("[Trace] Duration reached, stopping.");
                    break;
                }
                _ = tokio::signal::ctrl_c() => {
                    println!("\n[Trace] Stopping on Ctrl+C.");
                    break;
                }
            }
        }
    } else {
        loop {
            tokio::select! {
                result = socket.recv_from(&mut buffer) => {
                    match result {
                        Ok((len, _)) => {
                            let timing = start_time.elapsed().as_secs_f64();
                            messages.push(CapturedMessage {
                                timing,
                                data: hex::encode(&buffer[..len]),
                            });
                            packet_count += 1;
                        }
                        Err(e) => {
                            return Err(format!("receive error: {}", e));
                        }
                    }
                }
                _ = tokio::signal::ctrl_c() => {
                    println!("\n[Trace] Stopping on Ctrl+C.");
                    break;
                }
            }
        }
    }

    let json = serde_json::to_string_pretty(&messages).map_err(|e| e.to_string())?;
    fs::write(&out, json).map_err(|e| e.to_string())?;

    println!(
        "[Trace] Wrote {} packets to {}",
        packet_count,
        out.display()
    );
    Ok(())
}

fn run_replay(file: PathBuf) -> Result<(), String> {
    let mut harness = ReplayHarness::from_json_file(&file)?;
    let total = harness.message_count();
    println!("[Replay] Loaded {} messages", total);

    let first = harness.step().ok_or("No messages")?;
    println!("[Replay] First: {}", first.describe());

    let remaining = harness.step_all();
    let last = remaining
        .last()
        .cloned()
        .unwrap_or_else(|| first.clone());
    println!("[Replay] Last: {}", last.describe());
    println!("[Replay] Replay complete: {} frames", total);
    Ok(())
}

fn check_tcp_port(port: u16) -> String {
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            drop(listener);
            "available".to_string()
        }
        Err(err) => match err.kind() {
            std::io::ErrorKind::AddrInUse => "in use".to_string(),
            _ => format!("unavailable: {}", err),
        },
    }
}

fn check_udp_port(port: u16) -> String {
    match UdpSocket::bind(("0.0.0.0", port)) {
        Ok(socket) => {
            drop(socket);
            "available".to_string()
        }
        Err(err) => match err.kind() {
            std::io::ErrorKind::AddrInUse => "in use".to_string(),
            _ => format!("unavailable: {}", err),
        },
    }
}

fn check_vaicom_patch_status() -> String {
    let dcs = match detect_dcs_installation() {
        Some(dcs) => dcs,
        None => return "UNKNOWN (DCS installation not detected)".to_string(),
    };

    let vaicom_source = match detect_vaicom_source() {
        Some(source) => source,
        None => return "UNKNOWN (VAICOM source not detected)".to_string(),
    };

    let config = PatcherConfig {
        dcs,
        vaicom_source,
        dry_run: false,
        verbose: false,
    };

    if let Err(err) = config.validate() {
        return format!("UNKNOWN ({})", err);
    }

    let op = PatchOperation::new(config);
    match op.check_status() {
        PatchStatus::Patched => "PATCHED".to_string(),
        PatchStatus::Vanilla => "VANILLA".to_string(),
        PatchStatus::Unknown => "UNKNOWN".to_string(),
    }
}

fn probe_dcs_bios() -> String {
    let socket = match UdpSocket::bind("0.0.0.0:5010") {
        Ok(socket) => socket,
        Err(err) => return format!("probe not available (bind failed: {})", err),
    };

    let multicast = Ipv4Addr::new(239, 255, 50, 10);
    if let Err(err) = socket.join_multicast_v4(&multicast, &Ipv4Addr::UNSPECIFIED) {
        return format!("probe not available (join failed: {})", err);
    }

    if let Err(err) = socket.set_read_timeout(Some(Duration::from_millis(200))) {
        return format!("probe not available (timeout setup failed: {})", err);
    }

    let mut buffer = [0u8; 2048];
    match socket.recv_from(&mut buffer) {
        Ok((size, from)) => format!("received {} bytes from {}", size, from),
        Err(err)
            if err.kind() == std::io::ErrorKind::WouldBlock
                || err.kind() == std::io::ErrorKind::TimedOut =>
        {
            "no packets received".to_string()
        }
        Err(err) => format!("probe not available ({})", err),
    }
}
