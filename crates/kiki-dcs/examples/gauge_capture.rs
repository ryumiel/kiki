//! Passive capture using production BIOS ingestion and reconstruction.
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use kiki_dcs::dcs_bios::{reconstruction::GaugeReconstructor, UdpListener};
use kiki_dcs::ingest::IngestCoordinator;

struct Capture {
    source_checks: (bool, bool),
    ingest: IngestCoordinator,
}

impl Capture {
    fn load(bios_root: &Path, dcs_root: &Path) -> anyhow::Result<Self> {
        // Keep load errors fatal before opening the listener or emitting a session.
        // configure_reconstruction alone intentionally falls back to diagnostics.
        let source_checks = GaugeReconstructor::load(bios_root, dcs_root)
            .with_context(|| {
                format!(
                    "load gauge sources from {} and {}",
                    bios_root.display(),
                    dcs_root.display()
                )
            })?
            .source_checks();
        let mut ingest =
            IngestCoordinator::for_aircraft("F-14B", &bios_root.join("doc/json"), None, None)
                .with_context(|| {
                    format!("initialize F-14B ingestion from {}", bios_root.display())
                })?;
        ingest.configure_reconstruction(bios_root, dcs_root);
        if let Some(reason) = ingest.reconstructed_gauges().unavailable_reason {
            bail!("{reason}");
        }
        Ok(Self {
            source_checks,
            ingest,
        })
    }

    fn process_packet(&mut self, packet: &[u8]) {
        self.ingest.process_dcs_bios_packet(packet);
    }

    fn outputs(&self) -> Vec<kiki_core::gauges::ReconstructedOutput> {
        self.ingest.reconstructed_gauges().outputs
    }
}

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 4 {
        bail!("usage: gauge_capture <active Scripts/DCS-BIOS> <DCS install root> <seconds>");
    }
    let seconds: u64 = args[3]
        .parse()
        .context("parse capture seconds as an unsigned integer")?;
    if !(1..=3600).contains(&seconds) {
        bail!("seconds must be 1..3600");
    }
    let mut capture = Capture::load(Path::new(&args[1]), Path::new(&args[2]))?;
    let listener = UdpListener::start().context("start DCS-BIOS UDP listener")?;
    let start = Instant::now();
    let mut last_snapshot = start;
    let mut packet_count = 0;
    println!(
        "{}",
        serde_json::json!({"kind":"session", "utc":chrono::Utc::now().to_rfc3339(), "bios_root":args[1], "dcs_root":args[2], "source_checks":capture.source_checks, "visual_observations":null, "independent_telemetry":null})
    );
    while start.elapsed() < Duration::from_secs(seconds) {
        for packet in listener.recv_all() {
            packet_count += 1;
            capture.process_packet(&packet);
            println!(
                "{}",
                serde_json::json!({"kind":"packet", "elapsed_ms":start.elapsed().as_millis(), "utc":chrono::Utc::now().to_rfc3339(), "hex":hex::encode(packet)})
            );
        }
        if last_snapshot.elapsed() >= Duration::from_millis(500) {
            println!(
                "{}",
                serde_json::json!({"kind":"snapshot", "elapsed_ms":start.elapsed().as_millis(), "utc":chrono::Utc::now().to_rfc3339(), "outputs":capture.outputs()})
            );
            last_snapshot = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!(
        "{}",
        serde_json::json!({"kind":"end", "packets":packet_count, "elapsed_ms":start.elapsed().as_millis(), "outputs":capture.outputs()})
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_dcs::dcs_bios::{json_loader, DcsBiosParser, OutputDef};

    const GAUGE: &str = "PLT_HYD_PRESS_COMB";

    fn bios_root() -> std::path::PathBuf {
        std::env::current_dir()
            .expect("test package directory")
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS")
    }

    fn fixture() -> (tempfile::TempDir, Capture) {
        // Only required load inputs: deliberately incompatible DCS sources keep
        // calibration separate from the receipt lifecycle under test.
        let dcs = tempfile::tempdir().unwrap();
        let cockpit = dcs.path().join("Mods/aircraft/F14/Cockpit");
        std::fs::create_dir_all(&cockpit).unwrap();
        std::fs::write(dcs.path().join("autoupdate.cfg"), r#"{"version":"test"}"#).unwrap();
        std::fs::write(cockpit.join("draw_args.lua"), "-- incompatible test source").unwrap();
        let capture = Capture::load(&bios_root(), dcs.path()).unwrap();
        (dcs, capture)
    }

    fn record(address: u16, data: &[u8]) -> Vec<u8> {
        let mut bytes = address.to_le_bytes().to_vec();
        bytes.extend((data.len() as u16).to_le_bytes());
        bytes.extend(data);
        bytes
    }

    fn packet(records: &[Vec<u8>]) -> Vec<u8> {
        let mut bytes = vec![0x55; 4];
        bytes.extend(records.iter().flatten());
        bytes
    }

    fn identity(name: &str) -> Vec<u8> {
        let controls =
            json_loader::load_aircraft_controls("F-14B", &bios_root().join("doc/json")).unwrap();
        let OutputDef::Str {
            address,
            max_length,
        } = controls["_ACFT_NAME"].outputs[0]
        else {
            panic!("identity must be a string");
        };
        let mut data = vec![0; max_length as usize];
        data[..name.len()].copy_from_slice(name.as_bytes());
        record(address, &data)
    }

    fn gauge(raw: u16) -> Vec<u8> {
        let controls =
            json_loader::load_aircraft_controls("F-14B", &bios_root().join("doc/json")).unwrap();
        let OutputDef::Integer { address, .. } = controls[GAUGE].outputs[0] else {
            panic!("gauge must be an integer");
        };
        record(address, &raw.to_le_bytes())
    }

    fn observed(capture: &Capture) -> kiki_core::gauges::ReconstructedOutput {
        capture
            .outputs()
            .into_iter()
            .find(|output| output.identifier == GAUGE)
            .unwrap()
    }

    #[test]
    fn steady_capture_preserves_observations_and_output_array() {
        let (_dcs, mut capture) = fixture();
        capture.process_packet(&packet(&[identity("F-14B"), gauge(1234)]));
        assert_eq!(observed(&capture).raw, Some(1234.into()));
        capture.process_packet(&packet(&[identity("F-14B")]));
        assert_eq!(observed(&capture).raw, Some(1234.into()));
        let outputs = serde_json::to_value(capture.outputs()).unwrap();
        assert!(outputs.is_array());
        assert!(!outputs.as_array().unwrap().is_empty());
        let expected_checks = GaugeReconstructor::load(&bios_root(), _dcs.path())
            .unwrap()
            .source_checks();
        assert_eq!(capture.source_checks, expected_checks);
        assert_eq!(
            serde_json::to_value(capture.source_checks)
                .unwrap()
                .as_array()
                .unwrap()
                .len(),
            2
        );
        let model = GaugeReconstructor::load(&bios_root(), _dcs.path()).unwrap();
        let mut parser = DcsBiosParser::new();
        parser.parse_packet(&packet(&[identity("F-14B"), gauge(1234)]));
        assert_eq!(capture.outputs(), model.observe(&parser));
        // These synthetic DCS sources must never imply a calibrated reading.
        assert!(observed(&capture).reading.is_none());
    }

    #[test]
    fn aircraft_roundtrip_requires_fresh_capture_receipts() {
        let (_dcs, mut capture) = fixture();
        capture.process_packet(&packet(&[identity("F-14B"), gauge(1234)]));
        assert_eq!(observed(&capture).raw, Some(1234.into()));
        capture.process_packet(&packet(&[identity("F-16C")]));
        capture.process_packet(&packet(&[identity("F-14B")]));
        let output = observed(&capture);
        assert!(
            output.raw.is_none(),
            "previous cockpit receipt survived the roundtrip"
        );
        assert!(output.reading.is_none());
        assert!(output.reason.contains("unreceived"));
        let address = output.output_spec["address"].as_u64().unwrap() as usize;
        assert_eq!(
            &capture.ingest.parser_memory()[address..address + 2],
            &1234u16.to_le_bytes()
        );
        capture.process_packet(&packet(&[gauge(2345)]));
        assert_eq!(observed(&capture).raw, Some(2345.into()));
    }

    #[test]
    fn capture_drops_records_before_identity_but_keeps_following_records() {
        let (_dcs, mut capture) = fixture();
        capture.process_packet(&packet(&[identity("F-16C")]));
        capture.process_packet(&packet(&[gauge(1234), identity("F-14B")]));
        assert!(observed(&capture).raw.is_none());
        capture.process_packet(&packet(&[identity("F-16C")]));
        capture.process_packet(&packet(&[identity("F-14B"), gauge(2345)]));
        assert_eq!(observed(&capture).raw, Some(2345.into()));
    }

    #[test]
    fn capture_does_not_complete_partial_receipt_across_identity_boundary() {
        let (_dcs, mut capture) = fixture();
        capture.process_packet(&packet(&[identity("F-16C")]));
        let mut partial = gauge(1234);
        let last = partial.pop().unwrap();
        capture.process_packet(&packet(&[identity("F-14B"), partial]));
        capture.process_packet(&[last]);
        assert!(observed(&capture).raw.is_none());
        capture.process_packet(&packet(&[gauge(2345)]));
        assert_eq!(observed(&capture).raw, Some(2345.into()));
    }

    #[test]
    fn capture_load_errors_remain_fatal() {
        let missing = tempfile::tempdir().unwrap();
        let error = Capture::load(missing.path(), missing.path()).err().unwrap();
        assert!(format!("{error:#}").contains("F-14.lua"));
        assert!(error.chain().nth(1).is_some());

        let (dcs, _capture) = fixture();
        std::fs::write(dcs.path().join("autoupdate.cfg"), "invalid JSON").unwrap();
        assert!(Capture::load(&bios_root(), dcs.path()).is_err());
    }

    #[test]
    fn capture_uses_runtime_receipt_timeout_and_recovers_with_fresh_updates() {
        let (_dcs, mut capture) = fixture();
        capture.process_packet(&packet(&[identity("F-14B"), gauge(1234)]));
        assert_eq!(observed(&capture).raw, Some(1234.into()));
        let received = Instant::now();
        let runtime_timeout =
            Duration::from_secs(kiki_core::world_model_types::SOURCE_STALE_AFTER_SECS);
        assert_eq!(runtime_timeout, Duration::from_secs(2));
        std::thread::sleep(runtime_timeout + Duration::from_millis(500));
        assert!(
            received.elapsed() < Duration::from_secs(5),
            "test exceeded the former standalone timeout"
        );
        assert!(
            observed(&capture).raw.is_none(),
            "capture retained receipts beyond the runtime timeout"
        );
        assert!(observed(&capture).reading.is_none());
        capture.process_packet(&packet(&[identity("F-14B"), gauge(2345)]));
        assert_eq!(observed(&capture).raw, Some(2345.into()));
        capture.process_packet(&packet(&[identity("F-14B")]));
        assert_eq!(observed(&capture).raw, Some(2345.into()));
    }
}
