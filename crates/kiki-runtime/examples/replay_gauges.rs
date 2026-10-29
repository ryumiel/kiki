//! Offline integration replay: BIOS root, DCS installation, capture.jsonl.
use kiki_api::{
    server::build_unified_state,
    world_model::{WorldModel, SOURCE_DCS_BIOS},
};
use kiki_runtime::runtime::CoreRuntime;
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader},
    path::PathBuf,
};
use tokio::sync::{broadcast, mpsc};

fn has_raw_evidence(output: &serde_json::Value, outputs: &[serde_json::Value]) -> bool {
    if !output["raw"].is_null() {
        return match output["output_spec"]["type"].as_str() {
            Some("integer") => output["raw"].is_u64(),
            Some("string") => output["raw"].is_string(),
            _ => false,
        };
    }
    // Counter composites can reconstruct from fresh drums without the old getter.
    // Missing raw is accepted only with every published primary dependency.
    let dependencies: &[&str] = match output["identifier"].as_str() {
        Some("PLT_FUEL_TOTAL_DISP") => &[
            "PLT_FUEL_TOTAL_10K",
            "PLT_FUEL_TOTAL_1K",
            "PLT_FUEL_TOTAL_100",
        ],
        Some("RIO_FUEL_TOTAL_DISP") => &[
            "RIO_FUEL_TOTAL_10K",
            "RIO_FUEL_TOTAL_1K",
            "RIO_FUEL_TOTAL_100",
        ],
        Some("PLT_FUEL_BINGO_DISP") => &[
            "PLT_FUEL_BINGO_10K",
            "PLT_FUEL_BINGO_1K",
            "PLT_FUEL_BINGO_100",
        ],
        Some("PLT_FUEL_LEFT_DISP") => &["PLT_FUEL_LEFT_1K", "PLT_FUEL_LEFT_100"],
        Some("PLT_FUEL_RIGHT_DISP") => &["PLT_FUEL_RIGHT_1K", "PLT_FUEL_RIGHT_100"],
        Some("RIO_CMDS_CHAFFCNT_DISPLAY") => &["RIO_CMDS_CHAFF_COUNT_10", "RIO_CMDS_CHAFF_COUNT_1"],
        Some("RIO_CMDS_FLARECNT_DISPLAY") => &["RIO_CMDS_FLARE_COUNT_10", "RIO_CMDS_FLARE_COUNT_1"],
        Some("RIO_CMDS_JAMMCNT_DISPLAY") => &["RIO_CMDS_JAMM_COUNT_10", "RIO_CMDS_JAMM_COUNT_1"],
        Some("PLT_AMMO_DISP") => &["PLT_AMMO_100", "PLT_AMMO_10", "PLT_AMMO_1"],
        Some("PLT_GUN_LEAD_DISP") => &[
            "PLT_GUN_LEAD_100",
            "PLT_GUN_LEAD_10",
            "PLT_GUN_LEAD_1",
            "PLT_GUN_LEAD_PLUSMINUS",
        ],
        _ => return false,
    };
    dependencies.iter().all(|id| {
        outputs
            .iter()
            .any(|dependency| dependency["identifier"] == *id && dependency["raw"].is_u64())
    })
}

fn capture_record(line: &str, first_line: bool) -> serde_json::Result<serde_json::Value> {
    let line = if first_line {
        line.strip_prefix('\u{feff}').unwrap_or(line)
    } else {
        line
    };
    serde_json::from_str(line)
}

fn packet_bytes(record: &serde_json::Value, line_number: usize) -> Result<Vec<u8>, String> {
    let hex = record["hex"]
        .as_str()
        .ok_or_else(|| format!("capture line {line_number}: missing packet hex string"))?;
    if !hex.bytes().all(|digit| digit.is_ascii_hexdigit()) || hex.len() % 2 != 0 {
        return Err(format!(
            "capture line {line_number}: packet hex must contain an even number of ASCII hex digits"
        ));
    }
    hex.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| {
            let digits = std::str::from_utf8(pair).map_err(|error| {
                format!("capture line {line_number}: invalid packet hex: {error}")
            })?;
            u8::from_str_radix(digits, 16)
                .map_err(|error| format!("capture line {line_number}: invalid packet hex: {error}"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{capture_record, has_raw_evidence, packet_bytes};
    use serde_json::json;

    #[test]
    fn packet_hex_rejects_malformed_input_without_panicking() {
        for hex in ["0", "000", "0é0", "💥", "gg", " 0", "0\n", "+f", "55+0"] {
            let error = packet_bytes(&json!({"hex": hex}), 7).unwrap_err();
            assert!(error.contains("capture line 7"), "{error}");
        }
        for record in [json!({}), json!({"hex": null}), json!({"hex": 55})] {
            assert!(packet_bytes(&record, 3)
                .unwrap_err()
                .contains("capture line 3"));
        }
    }

    #[test]
    fn packet_hex_preserves_bytes_and_initial_bom_compatibility() {
        let record =
            capture_record("\u{feff}{\"kind\":\"packet\",\"hex\":\"0055fFaA\"}", true).unwrap();
        assert_eq!(packet_bytes(&record, 1).unwrap(), [0, 0x55, 0xff, 0xaa]);
        assert!(packet_bytes(&json!({"hex": ""}), 2).unwrap().is_empty());
    }

    #[test]
    fn capture_record_accepts_initial_utf8_bom() {
        assert_eq!(
            capture_record("\u{feff}{\"kind\":\"session\"}", true).unwrap()["kind"],
            "session"
        );
    }

    #[test]
    fn capture_record_accepts_lf_and_crlf_without_hiding_later_boms() {
        for ending in ["\n", "\r\n"] {
            let line = format!("{{\"kind\":\"packet\",\"hex\":\"55ff\"}}{ending}");
            assert_eq!(capture_record(&line, false).unwrap()["hex"], "55ff");
        }
        assert!(capture_record("\u{feff}{}", false).is_err());
    }

    #[test]
    fn raw_validation_keeps_catalog_types_and_composite_dependencies() {
        let scalar =
            json!({"identifier":"PLT_ENGINE_RPM_L","raw":40682,"output_spec":{"type":"integer"}});
        assert!(has_raw_evidence(&scalar, &[]));
        let mut missing = scalar.clone();
        missing["raw"] = json!(null);
        assert!(!has_raw_evidence(&missing, &[]));
        missing["raw"] = json!("40682");
        assert!(!has_raw_evidence(&missing, &[]));

        let fuel = json!({"identifier":"PLT_FUEL_RIGHT_DISP","raw":null});
        let mut dependencies = vec![
            json!({"identifier":"PLT_FUEL_RIGHT_1K","raw":25000}),
            json!({"identifier":"PLT_FUEL_RIGHT_100","raw":30000}),
            json!({"identifier":"PLT_FUEL_QUANT_SEL","raw":0}),
        ];
        assert!(has_raw_evidence(&fuel, &dependencies));
        // Selector supplies optional selected-tank context, not drum validity.
        dependencies.pop();
        assert!(has_raw_evidence(&fuel, &dependencies));
        dependencies[1]["raw"] = json!(null);
        assert!(!has_raw_evidence(&fuel, &dependencies));
        dependencies.remove(1);
        assert!(!has_raw_evidence(&fuel, &dependencies));

        let rio = json!({"identifier":"RIO_FUEL_TOTAL_DISP","raw":null});
        assert!(!has_raw_evidence(&rio, &dependencies));
        let mut rio_drums = vec![
            json!({"identifier":"RIO_FUEL_TOTAL_10K","raw":0}),
            json!({"identifier":"RIO_FUEL_TOTAL_1K","raw":52428}),
            json!({"identifier":"RIO_FUEL_TOTAL_100","raw":5832}),
        ];
        assert!(has_raw_evidence(&rio, &rio_drums));
        rio_drums.pop();
        assert!(!has_raw_evidence(&rio, &rio_drums));
        for group in ["CHAFF", "FLARE", "JAMM"] {
            let counter = json!({"identifier":format!("RIO_CMDS_{group}CNT_DISPLAY"),"raw":null});
            assert!(!has_raw_evidence(&counter, &rio_drums));
            let mut drums = vec![
                json!({"identifier":format!("RIO_CMDS_{group}_COUNT_10"),"raw":0}),
                json!({"identifier":format!("RIO_CMDS_{group}_COUNT_1"),"raw":0}),
            ];
            assert!(has_raw_evidence(&counter, &drums));
            drums.pop();
            assert!(!has_raw_evidence(&counter, &drums));
        }
        for group in ["AMMO", "GUN_LEAD"] {
            let counter = json!({"identifier":format!("PLT_{group}_DISP"),"raw":null});
            let mut drums: Vec<_> = ["100", "10", "1"]
                .iter()
                .map(|part| json!({"identifier":format!("PLT_{group}_{part}"),"raw":0}))
                .collect();
            if group == "GUN_LEAD" {
                assert!(!has_raw_evidence(&counter, &drums));
                drums.push(json!({"identifier":"PLT_GUN_LEAD_PLUSMINUS","raw":0}));
            }
            assert!(has_raw_evidence(&counter, &drums));
            drums.remove(0);
            assert!(!has_raw_evidence(&counter, &drums));
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len() != 3 {
        return Err("expected BIOS root, DCS root, capture.jsonl".into());
    }
    let (tx, _) = mpsc::channel(8);
    let (overlay, _) = broadcast::channel(8);
    let mut runtime = CoreRuntime::new(
        tx,
        false,
        overlay,
        None,
        Some(&args[0].join("doc/json")),
        None,
    );
    runtime.configure_gauge_reconstruction(&args[0], &args[1]);
    let mut world = WorldModel::default();
    let mut packets = 0;
    let mut readings = BTreeMap::new();
    let mut last_packet = Vec::new();
    for (line_index, line) in BufReader::new(std::fs::File::open(&args[2])?)
        .lines()
        .enumerate()
    {
        let record = capture_record(&line?, line_index == 0)?;
        if record["kind"] != "packet" {
            continue;
        }
        let bytes = packet_bytes(&record, line_index + 1)?;
        let (bios, gauges) = runtime.process_telemetry_with_gauges(&bytes);
        world.update_from_reconstructed_telemetry(&bios, gauges);
        let wire = build_unified_state(&world, false, None);
        let outputs = wire["gauges"]["outputs"]
            .as_array()
            .ok_or("missing outputs")?;
        for output in outputs {
            if let Some(value) = output["reading"].as_f64() {
                assert!(value.is_finite());
                assert!(
                    has_raw_evidence(output, outputs),
                    "missing or incompatible raw evidence for {}: raw={}, spec={}",
                    output["identifier"],
                    output["raw"],
                    output["output_spec"]
                );
                assert!(output["units"].is_string());
                readings.insert(output["identifier"].as_str().unwrap().to_owned(), value);
            }
            if output["status"] == "source-derived-control-position" {
                assert!(output["reading"].is_null());
                assert!(output["categorical_state"]
                    .as_str()
                    .is_some_and(|value| value.starts_with("selected_")));
                assert!(has_raw_evidence(output, outputs));
            }
            // Engine selectors also use PLT_ENGINE_; only numeric instruments
            // carry the empirical/model estimate qualifications checked here.
            if output["identifier"]
                .as_str()
                .unwrap()
                .starts_with("PLT_ENGINE_")
                && output["units"].is_string()
            {
                if output["reading"].is_number() {
                    assert!(matches!(
                        output["status"].as_str(),
                        Some(
                            "empirical-display-estimate"
                                | "extrapolated-display-estimate"
                                | "source-model-display-estimate"
                        )
                    ));
                } else {
                    assert_eq!(output["status"], "unavailable");
                    assert!(output["reason"]
                        .as_str()
                        .is_some_and(|reason| !reason.is_empty()));
                }
            }
        }
        packets += 1;
        last_packet = bytes;
    }
    assert!(packets > 0);
    let source = world.snapshot_v2.gauges.source.clone();
    let raw_outputs = world
        .snapshot_v2
        .gauges
        .outputs
        .iter()
        .filter(|o| o.raw.is_some())
        .count();
    let trusted = source
        .as_ref()
        .is_some_and(|s| s.exporter_matches && s.aircraft_matches);
    if trusted {
        assert!(!readings.is_empty(), "trusted replay must produce readings");
    } else {
        assert!(
            readings.is_empty(),
            "untrusted sources must not produce readings"
        );
    }
    // No packet arrives: HTTP publication must withdraw readings immediately.
    world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at =
        Some(std::time::Instant::now() - std::time::Duration::from_secs(3));
    let stale = build_unified_state(&world, false, None);
    assert!(stale["gauges"]["outputs"]
        .as_array()
        .unwrap()
        .iter()
        .all(|o| o["reading"].is_null() && o["status"] == "unavailable"));
    assert!(world.expire_gauges());
    assert!(world
        .snapshot_v2
        .gauges
        .outputs
        .iter()
        .all(|o| o.reading.is_none()));
    // No-gauge legacy updates must not retain old indication validity.
    let (bios, gauges) = runtime.process_telemetry_with_gauges(&last_packet);
    world.update_from_reconstructed_telemetry(&bios, gauges);
    world.update_from_telemetry(&bios);
    assert!(world
        .snapshot_v2
        .gauges
        .outputs
        .iter()
        .all(|o| o.reading.is_none()));
    println!(
        "{}",
        serde_json::to_string_pretty(
            &serde_json::json!({"packets":packets,"trusted_sources":trusted,"raw_outputs":raw_outputs,"readings":readings,"source":source,"silent_stream_expiry":"passed","legacy_update_withdrawal":"passed"})
        )?
    );
    Ok(())
}
