//! Passive capture using the production BIOS parser and reconstruction layer.
use std::path::Path;
use std::time::{Duration, Instant};

use kiki_dcs::dcs_bios::{reconstruction::GaugeReconstructor, DcsBiosParser, UdpListener};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4 {
        return Err(
            "usage: gauge_capture <active Scripts/DCS-BIOS> <DCS install root> <seconds>".into(),
        );
    }
    let seconds: u64 = args[3].parse()?;
    if !(1..=3600).contains(&seconds) {
        return Err("seconds must be 1..3600".into());
    }
    let model = GaugeReconstructor::load(Path::new(&args[1]), Path::new(&args[2]))?;
    let mut parser = DcsBiosParser::new();
    let listener = UdpListener::start()?;
    let start = Instant::now();
    let mut last_snapshot = start;
    let mut packet_count = 0;
    println!(
        "{}",
        serde_json::json!({"kind":"session", "utc":chrono::Utc::now().to_rfc3339(), "bios_root":args[1], "dcs_root":args[2], "source_checks":model.source_checks(), "visual_observations":null, "independent_telemetry":null})
    );
    while start.elapsed() < Duration::from_secs(seconds) {
        for packet in listener.recv_all() {
            packet_count += 1;
            parser.parse_packet(&packet);
            println!(
                "{}",
                serde_json::json!({"kind":"packet", "elapsed_ms":start.elapsed().as_millis(), "utc":chrono::Utc::now().to_rfc3339(), "hex":hex::encode(packet)})
            );
        }
        if last_snapshot.elapsed() >= Duration::from_millis(500) {
            println!(
                "{}",
                serde_json::json!({"kind":"snapshot", "elapsed_ms":start.elapsed().as_millis(), "utc":chrono::Utc::now().to_rfc3339(), "outputs":model.observe(&parser)})
            );
            last_snapshot = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!(
        "{}",
        serde_json::json!({"kind":"end", "packets":packet_count, "elapsed_ms":start.elapsed().as_millis(), "outputs":model.observe(&parser)})
    );
    Ok(())
}
