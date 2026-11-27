use super::*;
use serde_json::json;

#[test]
fn runtime_semantics_match_before_evidence_split() {
    let profile: super::Profile = serde_json::from_str(super::PROFILE).unwrap();
    // Captured from the typed v1 profile before separating evidence. This
    // covers resolved reasons, mappings, domains, catalog outputs and guards.
    assert_eq!(
        super::normalized_fingerprint(&serde_json::to_string(&profile).unwrap()),
        16165593798827321022
    );
}

#[test]
fn runtime_profile_rejects_unknown_qualification_and_evidence_fields() {
    let original: serde_json::Value = serde_json::from_str(super::PROFILE).unwrap();
    for (field, value) in [
        ("qualification_id", serde_json::json!("missing")),
        ("validation", serde_json::json!("investigation text")),
    ] {
        let mut profile = original.clone();
        profile["channels"]["PLT_ENGINE_RPM_L"][field] = value;
        assert!(serde_json::from_value::<super::Profile>(profile).is_err());
    }
    let mut profile = original;
    profile["version"] = serde_json::json!(1);
    assert!(serde_json::from_value::<super::Profile>(profile).is_err());
}

#[test]
fn evidence_records_and_shared_definitions_cover_runtime_channels() {
    let runtime: serde_json::Value = serde_json::from_str(super::PROFILE).unwrap();
    let evidence: serde_json::Value = serde_json::from_str(super::EVIDENCE).unwrap();
    let channels = runtime["channels"].as_object().unwrap();
    let records = evidence["channels"].as_object().unwrap();
    assert_eq!(
        channels.keys().collect::<Vec<_>>(),
        records.keys().collect::<Vec<_>>()
    );
    let mut qualifications = std::collections::BTreeSet::new();
    let mut validations = std::collections::BTreeSet::new();
    for (id, channel) in channels {
        let q = channel["qualification_id"].as_str().unwrap();
        let v = records[id]["validation_id"].as_str().unwrap();
        assert!(runtime["qualifications"][q].is_string());
        assert!(evidence["validations"][v].is_string());
        qualifications.insert(q);
        validations.insert(v);
        assert!(channel.get("validation").is_none());
        assert!(channel.get("geometry_evidence").is_none());
        if let Some(empirical) = channel.get("empirical_evidence") {
            assert_eq!(empirical.as_object().unwrap().len(), 1);
            assert!(empirical["raw_domain"].is_array());
        }
    }
    assert_eq!(
        qualifications.len(),
        runtime["qualifications"].as_object().unwrap().len()
    );
    assert_eq!(
        validations.len(),
        evidence["validations"].as_object().unwrap().len()
    );
}

#[test]
fn source_dependencies_must_be_declared_even_when_empty() {
    let mut profile: serde_json::Value = serde_json::from_str(super::PROFILE).unwrap();
    profile["channels"]["PLT_ENGINE_RPM_L"]
        .as_object_mut()
        .unwrap()
        .remove("required_sources");
    assert!(serde_json::from_value::<super::Profile>(profile).is_err());
}

fn packet(parser: &mut DcsBiosParser, address: u16, data: &[u8]) {
    let mut bytes = vec![0x55; 4];
    bytes.extend(address.to_le_bytes());
    bytes.extend((data.len() as u16).to_le_bytes());
    bytes.extend(data);
    parser.parse_packet(&bytes);
}

fn fixture() -> (GaugeReconstructor, DcsBiosParser) {
    let profile: Profile = serde_json::from_str(PROFILE).unwrap();
    let outputs = profile
        .channels
        .iter()
        .map(|(id, c)| (id.clone(), c.outputs.clone()))
        .collect();
    let model = GaugeReconstructor {
        source_matches: profile
            .sources
            .keys()
            .map(|id| (id.clone(), true))
            .collect(),
        profile,
        outputs,
        exporter_matches: true,
        aircraft_matches: true,
        observed_fingerprints: BTreeMap::new(),
        aircraft_control: Some(ControlDef {
            identifier: "_ACFT_NAME".into(),
            category: String::new(),
            description: String::new(),
            outputs: vec![super::super::OutputDef::Str {
                address: 0,
                max_length: 6,
            }],
        }),
    };
    let mut parser = DcsBiosParser::new();
    packet(&mut parser, 0, b"F-14B\0");
    (model, parser)
}

fn write_raw(model: &GaugeReconstructor, parser: &mut DcsBiosParser, id: &str, raw: u16) {
    let output = &model.outputs[id][0];
    packet(
        parser,
        output["address"].as_u64().unwrap() as u16,
        &raw.to_le_bytes(),
    );
}

#[test]
fn optional_getter_catalog_does_not_gate_complete_bingo_drums() {
    for mode in 0..3 {
        let (mut model, mut parser) = fixture();
        for (id, value) in [
            ("PLT_FUEL_BINGO_10K", 0),
            ("PLT_FUEL_BINGO_1K", 39321),
            ("PLT_FUEL_BINGO_100", 26214),
        ] {
            write_raw(&model, &mut parser, id, value);
        }
        match mode {
            0 => {
                model.outputs.remove("PLT_FUEL_BINGO_DISP");
            }
            1 => {
                model
                    .outputs
                    .get_mut("PLT_FUEL_BINGO_DISP")
                    .unwrap()
                    .clear();
            }
            _ => {
                model.outputs.get_mut("PLT_FUEL_BINGO_DISP").unwrap()[0]["suffix"] =
                    json!("changed");
            }
        }
        assert_eq!(
            reading(&model, &parser, "PLT_FUEL_BINGO_DISP"),
            Some(6400.0)
        );
        model.outputs.get_mut("PLT_FUEL_BINGO_1K").unwrap()[0]["suffix"] = json!("changed");
        assert_eq!(reading(&model, &parser, "PLT_FUEL_BINGO_DISP"), None);
    }
}

#[test]
fn setting_outputs_decode_packed_fields_and_preserve_guards() {
    fn set(model: &GaugeReconstructor, parser: &mut DcsBiosParser, id: &str, value: u16) {
        let spec = &model.outputs[id][0];
        let address = spec["address"].as_u64().unwrap() as u16;
        let offset = usize::from(address);
        let previous = u16::from_le_bytes([parser.memory()[offset], parser.memory()[offset + 1]]);
        let mask = spec["mask"].as_u64().unwrap() as u16;
        let word = (previous & !mask) | (value << spec["shift_by"].as_u64().unwrap());
        packet(parser, address, &word.to_le_bytes());
    }
    let (base, _) = fixture();
    let profiled: std::collections::BTreeSet<_> = base
        .profile
        .channels
        .iter()
        .filter(|(_, channel)| channel.method == "setting")
        .map(|(id, _)| id.as_str())
        .collect();
    assert_eq!(profiled, settings::IDENTIFIERS.iter().copied().collect());
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|output| output.identifier == id)
            .unwrap()
    };
    for id in settings::IDENTIFIERS {
        let (mut model, mut parser) = fixture();
        assert!(
            !requires_reconstruction(id),
            "legacy selector enum must remain available: {id}"
        );
        assert!(read(&model, &parser, id).reading.is_none());
        // Different packed fields share words. Populate every setting with
        // a valid nonzero index without overwriting neighboring selections.
        for dependency in settings::IDENTIFIERS {
            set(&model, &mut parser, dependency, 1);
        }
        let output = read(&model, &parser, id);
        assert_eq!(output.raw, Some(json!(1)), "{id}");
        assert!(output.reading.is_some(), "{id}: {}", output.reason);
        assert_eq!(output.status, "source-derived-selected-setting");
        assert_eq!(
            output.units.as_deref(),
            settings::spec(id).map(|(_, unit)| unit)
        );
        for matches in model.source_matches.values_mut() {
            *matches = false;
        }
        assert!(read(&model, &parser, id).reading.is_some());
        let spec = model.outputs[*id][0].clone();
        model.outputs.get_mut(*id).unwrap()[0]["suffix"] = json!("changed");
        assert!(read(&model, &parser, id).reading.is_none());
        model.outputs.get_mut(*id).unwrap()[0] = spec;
        model.exporter_matches = false;
        assert!(read(&model, &parser, id).reading.is_none());
        model.exporter_matches = true;
        model.aircraft_matches = false;
        assert!(read(&model, &parser, id).reading.is_none());
        model.aircraft_matches = true;
        packet(&mut parser, 0, b"F-14A\0");
        assert!(read(&model, &parser, id).reading.is_none());
        packet(&mut parser, 0, b"F-14B\0");
        parser.invalidate_receipts();
        assert!(read(&model, &parser, id).reading.is_none());
    }
    for (id, values, expected) in [
        (
            "RIO_CMDS_JAMM_INTER_100",
            vec![
                ("RIO_CMDS_JAMM_INTER_100", 9),
                ("RIO_CMDS_JAMM_INTER_10", 8),
                ("RIO_CMDS_JAMM_INTER_UNIT", 7),
            ],
            987.,
        ),
        (
            "RIO_WEAPON_INTER_100",
            vec![("RIO_WEAPON_INTER_100", 9), ("RIO_WEAPON_INTER_10", 8)],
            980.,
        ),
        (
            "RIO_WEAPON_QUANT_10",
            vec![("RIO_WEAPON_QUANT_10", 9), ("RIO_WEAPON_QUANTR_1", 8)],
            98.,
        ),
        (
            "RIO_IFF_M1_10",
            vec![("RIO_IFF_M1_10", 7), ("RIO_IFF_M1_1", 3)],
            73.,
        ),
        (
            "RIO_IFF_M3_1000",
            vec![
                ("RIO_IFF_M3_1000", 7),
                ("RIO_IFF_M3_100", 6),
                ("RIO_IFF_M3_10", 5),
                ("RIO_IFF_M3_1", 4),
            ],
            7654.,
        ),
        (
            "RIO_DATALINK_ADDR_HI",
            vec![("RIO_DATALINK_ADDR_HI", 9), ("RIO_DATALINK_ADDR_LO", 8)],
            98.,
        ),
        (
            "RIO_DATALINK_FREQ_10",
            vec![
                ("RIO_DATALINK_FREQ_10", 9),
                ("RIO_DATALINK_FREQ_1", 8),
                ("RIO_DATALINK_FREQ_100", 7),
            ],
            398.7,
        ),
    ] {
        let (mut model, mut parser) = fixture();
        for (dependency, value) in &values {
            set(&model, &mut parser, dependency, *value);
        }
        assert!(
            (read(&model, &parser, id).reading.unwrap() - expected).abs() < 1e-9,
            "{id}"
        );
        let peer = values
            .iter()
            .find(|(dependency, _)| *dependency != id)
            .unwrap()
            .0;
        let spec = model.outputs[peer][0].clone();
        model.outputs.get_mut(peer).unwrap()[0]["suffix"] = json!("changed");
        assert!(
            read(&model, &parser, id).reading.is_none(),
            "{id} must guard {peer}"
        );
        model.outputs.get_mut(peer).unwrap()[0] = spec;
        // Refresh all inputs except the primary after expiry: even if some
        // peers share its word, the unreceived primary address stays gated.
        parser.invalidate_receipts();
        assert!(read(&model, &parser, id).reading.is_none());
        packet(&mut parser, 0, b"F-14B\0");
        let primary_address = model.outputs[id][0]["address"].as_u64().unwrap();
        for (dependency, value) in &values {
            if model.outputs[*dependency][0]["address"].as_u64() != Some(primary_address) {
                set(&model, &mut parser, dependency, *value);
            }
        }
        assert!(read(&model, &parser, id).reading.is_none());
    }
}

#[test]
fn setting_profiles_require_reviewed_domains_and_units() {
    for alteration in 0..4 {
        let (mut model, _) = fixture();
        let id = "RIO_DATALINK_FREQ_10";
        match alteration {
            0 => model.profile.channels.get_mut(id).unwrap().outputs[0]["max_value"] = json!(10),
            1 => model.profile.channels.get_mut(id).unwrap().units = None,
            2 => model.profile.channels.get_mut(id).unwrap().outputs[0]["type"] = json!("string"),
            _ => {
                let channel = model.profile.channels.remove(id).unwrap();
                model
                    .profile
                    .channels
                    .insert("UNREVIEWED_SETTING".into(), channel);
            }
        }
        assert!(model.profile.validate().is_err());
    }
}

#[test]
fn radio_preset_displays_require_numeric_text_and_fresh_compatible_modes() {
    fn set(model: &GaugeReconstructor, parser: &mut DcsBiosParser, id: &str, value: u16) {
        let spec = &model.outputs[id][0];
        let address = spec["address"].as_u64().unwrap() as u16;
        let mask = spec["mask"].as_u64().unwrap() as u16;
        let offset = usize::from(address);
        let previous = u16::from_le_bytes([parser.memory()[offset], parser.memory()[offset + 1]]);
        let word = (previous & !mask) | (value << spec["shift_by"].as_u64().unwrap());
        packet(parser, address, &word.to_le_bytes());
    }
    fn display(model: &GaugeReconstructor, parser: &mut DcsBiosParser, id: &str, text: &str) {
        let mut bytes = [b' '; 7];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        packet(
            parser,
            model.outputs[id][0]["address"].as_u64().unwrap() as u16,
            &bytes,
        );
    }
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|output| output.identifier == id)
            .unwrap()
    };
    for (id, mode, preset_mode, function, maximum) in [
        (
            "PLT_UHF_DISP",
            "PLT_UHF1_FREQ_MODE",
            0,
            "PLT_UHF1_FUNCTION",
            20,
        ),
        (
            "RIO_VUHF_DISP",
            "RIO_VUHF_FREQ_MODE",
            3,
            "RIO_VUHF_MODE",
            30,
        ),
    ] {
        let (mut model, mut parser) = fixture();
        assert!(
            !requires_reconstruction(id),
            "legacy display string must remain available"
        );
        display(&model, &mut parser, id, "     1 ");
        assert!(read(&model, &parser, id).reading.is_none());
        set(&model, &mut parser, mode, preset_mode);
        set(&model, &mut parser, function, 1);
        if id == "PLT_UHF_DISP" {
            set(&model, &mut parser, "PLT_UHF1_SHOW_PRESET_FREQ", 0);
        }
        for selected in [1, maximum] {
            display(&model, &mut parser, id, &format!("  {selected:02}   "));
            let output = read(&model, &parser, id);
            assert_eq!(output.reading, Some(f64::from(selected)));
            assert_eq!(output.status, "source-derived-displayed-preset");
            assert_eq!(output.units.as_deref(), Some("channel"));
            assert!(output.raw.as_ref().unwrap().is_string());
        }
        for invalid in [
            "", "       ", "243.000", "243000", "  1 2  ", "ERR", "00", "001", "31", "\t1",
        ] {
            display(&model, &mut parser, id, invalid);
            assert!(
                read(&model, &parser, id).reading.is_none(),
                "{id}: {invalid:?}"
            );
        }
        if maximum == 20 {
            display(&model, &mut parser, id, "21");
            assert!(read(&model, &parser, id).reading.is_none());
        }
        display(&model, &mut parser, id, "     1 ");
        set(&model, &mut parser, function, 0);
        assert!(read(&model, &parser, id).reading.is_none());
        set(&model, &mut parser, function, 1);
        set(&model, &mut parser, mode, 1);
        assert!(read(&model, &parser, id).reading.is_none());
        set(&model, &mut parser, mode, preset_mode);
        if id == "PLT_UHF_DISP" {
            set(&model, &mut parser, "PLT_UHF1_SHOW_PRESET_FREQ", 1);
            assert!(read(&model, &parser, id).reading.is_none());
            set(&model, &mut parser, "PLT_UHF1_SHOW_PRESET_FREQ", 0);
        } else {
            for excluded in [4, 5] {
                // READ and LOAD can show other content or edits.
                set(&model, &mut parser, mode, excluded);
                assert!(read(&model, &parser, id).reading.is_none());
            }
            set(&model, &mut parser, mode, preset_mode);
            set(&model, &mut parser, function, 4); // Radio self-test.
            assert!(read(&model, &parser, id).reading.is_none());
            set(&model, &mut parser, function, 1);
        }
        let spec = model.outputs[mode][0].clone();
        model.outputs.get_mut(mode).unwrap()[0]["suffix"] = json!("changed");
        assert!(read(&model, &parser, id).reading.is_none());
        model.outputs.get_mut(mode).unwrap()[0] = spec;
        let display_spec = model.outputs[id][0].clone();
        model.outputs.get_mut(id).unwrap()[0]["max_length"] = json!(6);
        assert!(read(&model, &parser, id).reading.is_none());
        model.outputs.get_mut(id).unwrap()[0] = display_spec;
        model.exporter_matches = false;
        assert!(read(&model, &parser, id).reading.is_none());
        model.exporter_matches = true;
        model.aircraft_matches = false;
        assert!(read(&model, &parser, id).reading.is_none());
        model.aircraft_matches = true;
        parser.invalidate_receipts();
        packet(&mut parser, 0, b"F-14B\0");
        set(&model, &mut parser, mode, preset_mode);
        set(&model, &mut parser, function, 1);
        if id == "PLT_UHF_DISP" {
            set(&model, &mut parser, "PLT_UHF1_SHOW_PRESET_FREQ", 0);
        }
        // Fresh mode words do not recertify the pre-expiry display bytes.
        assert!(read(&model, &parser, id).reading.is_none());
        display(&model, &mut parser, id, "     1 ");
        assert_eq!(read(&model, &parser, id).reading, Some(1.0));
        packet(&mut parser, 0, b"F-14A\0");
        assert!(read(&model, &parser, id).reading.is_none());
    }
}

#[test]
fn radio_preset_profiles_require_reviewed_display_domains() {
    for id in ["PLT_UHF_DISP", "RIO_VUHF_DISP"] {
        for alteration in 0..4 {
            let (mut model, _) = fixture();
            match alteration {
                0 => {
                    model.profile.channels.get_mut(id).unwrap().outputs[0]["max_length"] = json!(8)
                }
                1 => {
                    model.profile.channels.get_mut(id).unwrap().outputs[0]["type"] =
                        json!("integer")
                }
                2 => model.profile.channels.get_mut(id).unwrap().units = None,
                _ => {
                    let channel = model.profile.channels.remove(id).unwrap();
                    model
                        .profile
                        .channels
                        .insert("UNREVIEWED_RADIO_DISPLAY".into(), channel);
                }
            }
            assert!(model.profile.validate().is_err());
        }
    }
}

#[test]
fn selected_navigation_channels_preserve_full_selector_domains_and_guards() {
    fn set(model: &GaugeReconstructor, parser: &mut DcsBiosParser, id: &str, value: u16) {
        let spec = &model.outputs[id][0];
        let mask = spec["mask"].as_u64().unwrap() as u16;
        let word = (value << spec["shift_by"].as_u64().unwrap()) | !mask;
        packet(
            parser,
            spec["address"].as_u64().unwrap() as u16,
            &word.to_le_bytes(),
        );
    }
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|output| output.identifier == id)
            .unwrap()
    };
    let (mut model, mut parser) = fixture();
    let ara = "PLT_ARA63_CHAN";
    assert!(!requires_reconstruction(ara));
    for raw in [0, 9, 19] {
        set(&model, &mut parser, ara, raw);
        let output = read(&model, &parser, ara);
        assert_eq!(output.reading, Some(f64::from(raw + 1)));
        assert_eq!(output.units.as_deref(), Some("channel"));
        assert_eq!(output.status, "source-derived-selected-channel");
    }
    set(&model, &mut parser, ara, 20);
    assert!(read(&model, &parser, ara).reading.is_none());
    set(&model, &mut parser, ara, 19);
    model.outputs.get_mut(ara).unwrap()[0]["max_value"] = json!(20);
    assert!(read(&model, &parser, ara).reading.is_none());

    for station in ["PLT", "RIO"] {
        let (mut model, mut parser) = fixture();
        let tens = format!("{station}_TACAN_DIAL_TENS");
        let ones = format!("{station}_TACAN_DIAL_ONES");
        assert!(!requires_reconstruction(&tens));
        set(&model, &mut parser, &tens, 12);
        assert!(read(&model, &parser, &tens).reading.is_none());
        // Digit boundaries and the full installed selector domain remain
        // readable without inferring operating validity or reception.
        for selected in [0u16, 9, 10, 99, 100, 126, 127, 129] {
            set(&model, &mut parser, &tens, selected / 10);
            set(&model, &mut parser, &ones, selected % 10);
            let output = read(&model, &parser, &tens);
            assert_eq!(output.reading, Some(f64::from(selected)), "{tens}");
            assert_eq!(output.units.as_deref(), Some("channel"));
            assert_eq!(output.status, "source-derived-selected-channel");
        }
        set(&model, &mut parser, &ones, 10);
        assert!(read(&model, &parser, &tens).reading.is_none());
        set(&model, &mut parser, &ones, 9);
        set(&model, &mut parser, &tens, 13);
        assert!(read(&model, &parser, &tens).reading.is_none());
        set(&model, &mut parser, &tens, 12);
        let spec = model.outputs[&ones][0].clone();
        model.outputs.get_mut(&ones).unwrap()[0]["suffix"] = json!("changed");
        assert!(read(&model, &parser, &tens).reading.is_none());
        model.outputs.get_mut(&ones).unwrap()[0] = spec;
        model.exporter_matches = false;
        assert!(read(&model, &parser, &tens).reading.is_none());
        model.exporter_matches = true;
        model.aircraft_matches = false;
        assert!(read(&model, &parser, &tens).reading.is_none());
        model.aircraft_matches = true;
        parser.invalidate_receipts();
        packet(&mut parser, 0, b"F-14B\0");
        set(&model, &mut parser, &tens, 12);
        assert!(read(&model, &parser, &tens).reading.is_none());
    }
}

#[test]
fn channel_profiles_require_reviewed_integer_domains_and_units() {
    for id in [
        "PLT_ARA63_CHAN",
        "PLT_TACAN_DIAL_TENS",
        "RIO_TACAN_DIAL_TENS",
    ] {
        for alteration in 0..4 {
            let (mut model, _) = fixture();
            match alteration {
                0 => {
                    model.profile.channels.get_mut(id).unwrap().outputs[0]["max_value"] = json!(99)
                }
                1 => model.profile.channels.get_mut(id).unwrap().units = None,
                2 => {
                    model.profile.channels.get_mut(id).unwrap().outputs[0]["type"] = json!("string")
                }
                _ => {
                    let channel = model.profile.channels.remove(id).unwrap();
                    model
                        .profile
                        .channels
                        .insert("UNREVIEWED_CHANNEL".into(), channel);
                }
            }
            assert!(model.profile.validate().is_err());
        }
    }
}

const CONTROL_ABSENT_FROM_PINNED_CATALOG: &str = "RIO_ICS_UHF_UPR_LWR";

#[test]
fn reviewed_control_positions_and_lamps_match_the_pinned_catalog() {
    let path = std::env::current_dir()
        .expect("test package directory")
        .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json/F-14.json");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("read pinned F-14 catalog {}: {error}", path.display()));
    let categories: BTreeMap<String, BTreeMap<String, serde_json::Value>> =
        serde_json::from_str(&text).expect("parse pinned F-14 catalog");
    let catalog: BTreeMap<_, _> = categories.values().flatten().collect();
    let profile: Profile =
        serde_json::from_str(PROFILE).expect("parse F-14 reconstruction profile");

    for (id, channel) in &profile.channels {
        if !matches!(channel.method.as_str(), "control" | "lamp") {
            continue;
        }
        if id == CONTROL_ABSENT_FROM_PINNED_CATALOG {
            // This profile control is present in the inspected source profile
            // but has no entry in the pinned DCS-BIOS catalog.
            assert!(
                !catalog.contains_key(id),
                "{id}: expected missing catalog entry"
            );
            continue;
        }
        let outputs = catalog
            .get(id)
            .and_then(|control| control["outputs"].as_array())
            .unwrap_or_else(|| panic!("{id}[0]: missing catalog output"));
        assert_eq!(
            channel.outputs.len(),
            outputs.len(),
            "{id}: catalog output count"
        );
        for (index, (expected, actual)) in channel.outputs.iter().zip(outputs).enumerate() {
            // Compare the packed fields and the rest of the spec. The
            // evaluator's compatibility check uses the complete output spec.
            let expected_fields = expected.as_object().expect("profile output object");
            let actual_fields = actual.as_object().expect("catalog output object");
            let fields: std::collections::BTreeSet<_> =
                expected_fields.keys().chain(actual_fields.keys()).collect();
            for field in fields {
                assert_eq!(
                    expected_fields.get(field),
                    actual_fields.get(field),
                    "{id}[{index}].{field}: profile vs pinned catalog"
                );
            }
        }
    }
}

#[test]
fn reviewed_control_without_catalog_output_stays_unavailable() {
    let (mut model, mut parser) = fixture();
    let id = CONTROL_ABSENT_FROM_PINNED_CATALOG;
    let spec = model.outputs.remove(id).unwrap().remove(0);
    let address = spec["address"].as_u64().unwrap() as u16;
    let word = spec["mask"].as_u64().unwrap() as u16;
    packet(&mut parser, address, &word.to_le_bytes());

    let output = model
        .observe(&parser)
        .into_iter()
        .find(|output| output.identifier == id)
        .unwrap();
    assert_eq!(output.output_index, 0);
    assert_eq!(output.output_spec, spec);
    assert_eq!(output.status, "unavailable");
    assert!(output.raw.is_none());
    assert!(output.categorical_state.is_none());
}

fn evaluate_first_output(
    model: &GaugeReconstructor,
    parser: &DcsBiosParser,
    id: &str,
) -> ReconstructedOutput {
    model.evaluate_output(
        parser,
        model.received_f14b(parser),
        id,
        &model.profile.channels[id],
        0,
        model.outputs.get(id).and_then(|outputs| outputs.first()),
    )
}

#[test]
fn reviewed_control_positions_decode_packed_enums_and_preserve_guards() {
    let (base, _) = fixture();
    let profiled: std::collections::BTreeSet<_> = base
        .profile
        .channels
        .iter()
        .filter(|(_, channel)| channel.method == "control")
        .map(|(id, _)| id.as_str())
        .collect();
    let reviewed: std::collections::BTreeSet<_> =
        controls::POSITIONS.iter().map(|(id, _)| *id).collect();
    assert_eq!(profiled, reviewed);
    for (id, labels) in controls::POSITIONS {
        let (mut model, mut parser) = fixture();
        let state = |m: &GaugeReconstructor, p: &DcsBiosParser| evaluate_first_output(m, p, id);
        assert!(state(&model, &parser).categorical_state.is_none());
        assert!(
            !requires_reconstruction(id),
            "legacy decoded control enum: {id}"
        );
        let spec = model.outputs[*id][0].clone();
        let address = spec["address"].as_u64().unwrap() as u16;
        let mask = spec["mask"].as_u64().unwrap() as u16;
        let shift = spec["shift_by"].as_u64().unwrap();
        for (raw, expected) in labels.iter().enumerate() {
            // Fill neighboring packed fields to detect unmasked extraction.
            let word = ((raw as u16) << shift) | !mask;
            packet(&mut parser, address, &word.to_le_bytes());
            let output = state(&model, &parser);
            assert_eq!(output.raw, Some(json!(raw)), "{id}");
            assert_eq!(output.categorical_state.as_deref(), Some(*expected), "{id}");
            assert_eq!(output.status, "source-derived-control-position");
            assert!(output.reading.is_none());
            assert!(output.draw_argument.is_none());
        }
        // Non-power-of-two enums have spare packed patterns, which must
        // remain unavailable rather than clamping to the final position.
        if (mask >> shift) as usize >= labels.len() {
            let invalid = (labels.len() as u16) << shift;
            packet(&mut parser, address, &invalid.to_le_bytes());
            assert!(state(&model, &parser).categorical_state.is_none());
        }
        let word = ((labels.len() - 1) as u16) << shift;
        packet(&mut parser, address, &word.to_le_bytes());
        for matches in model.source_matches.values_mut() {
            *matches = false;
        }
        if !model.profile.channels[*id].required_sources.is_empty() {
            assert!(state(&model, &parser).categorical_state.is_none());
            for source in &model.profile.channels[*id].required_sources {
                model.source_matches.insert(source.clone(), true);
            }
        }
        assert_eq!(
            state(&model, &parser).categorical_state.as_deref(),
            labels.last().copied()
        );
        model.outputs.get_mut(*id).unwrap()[0]["suffix"] = json!("changed");
        assert!(state(&model, &parser).categorical_state.is_none());
        model.outputs.get_mut(*id).unwrap()[0] = spec;
        model.exporter_matches = false;
        assert!(state(&model, &parser).categorical_state.is_none());
        model.exporter_matches = true;
        model.aircraft_matches = false;
        assert!(state(&model, &parser).categorical_state.is_none());
        model.aircraft_matches = true;
        packet(&mut parser, 0, b"F-14A\0");
        assert!(state(&model, &parser).categorical_state.is_none());
        packet(&mut parser, 0, b"F-14B\0");
        parser.invalidate_receipts();
        assert!(state(&model, &parser).categorical_state.is_none());
    }
}

#[test]
fn selected_buttons_preserve_independent_selection_evidence() {
    for [off, both] in [
        ["PLT_AIR_SOURCE_OFF", "PLT_AIR_SOURCE_BOTH"],
        ["PLT_HUD_MODE_TAKEOFF", "PLT_HUD_MODE_LAND"],
        ["PLT_NAV_STEER_TACAN", "PLT_NAV_STEER_MAN"],
    ] {
        let (model, mut parser) = fixture();
        let off_spec = &model.outputs[off][0];
        let both_spec = &model.outputs[both][0];
        assert_eq!(
            off_spec["address"], both_spec["address"],
            "{off} and {both}"
        );
        let address = off_spec["address"].as_u64().unwrap() as u16;
        // Both bits set in one word. Keep the conflicting values literal.
        let word =
            (off_spec["mask"].as_u64().unwrap() | both_spec["mask"].as_u64().unwrap()) as u16;
        packet(&mut parser, address, &word.to_le_bytes());
        let observed = model.observe(&parser);
        for id in [off, both] {
            let output = observed
                .iter()
                .find(|output| output.identifier == id)
                .unwrap();
            assert_eq!(output.output_index, 0, "{id}");
            assert_eq!(
                output.categorical_state.as_deref(),
                Some("selected_YES"),
                "{id}"
            );
        }
        packet(&mut parser, address, &0u16.to_le_bytes());
        let observed = model.observe(&parser);
        let off_output = observed
            .iter()
            .find(|output| output.identifier == off)
            .unwrap();
        assert_eq!(off_output.categorical_state.as_deref(), Some("selected_NO"));
        assert!(!model.profile.channels.contains_key("PLT_AIR_SOURCE_MODE"));
        assert!(!model.profile.channels.contains_key("PLT_HUD_MODE"));
        parser.invalidate_receipts();
        assert!(model
            .observe(&parser)
            .into_iter()
            .find(|output| output.identifier == off)
            .unwrap()
            .categorical_state
            .is_none());
    }
}

#[test]
fn control_profile_rejects_unreviewed_ids_and_incompatible_domains() {
    for alteration in 0..4 {
        let (mut model, _) = fixture();
        let id = "PLT_L_GEN_SW";
        match alteration {
            0 => model.profile.channels.get_mut(id).unwrap().outputs[0]["max_value"] = json!(3),
            1 => model.profile.channels.get_mut(id).unwrap().outputs[0]["type"] = json!("string"),
            2 => {
                let output = model.profile.channels[id].outputs[0].clone();
                model
                    .profile
                    .channels
                    .get_mut(id)
                    .unwrap()
                    .outputs
                    .push(output);
            }
            _ => {
                let channel = model.profile.channels.remove(id).unwrap();
                model
                    .profile
                    .channels
                    .insert("UNREVIEWED_CONTROL".into(), channel);
            }
        }
        assert!(model.profile.validate().is_err());
    }
}

#[test]
fn reviewed_lamps_decode_packed_bits_and_preserve_guards() {
    let (base, _) = fixture();
    let ids: Vec<_> = base
        .profile
        .channels
        .iter()
        .filter(|(_, c)| c.method == "lamp")
        .map(|(id, _)| id.clone())
        .collect();
    assert_eq!(ids.len(), 161);
    for id in ids {
        let (mut model, mut parser) = fixture();
        let state = |m: &GaugeReconstructor, p: &DcsBiosParser| evaluate_first_output(m, p, &id);
        assert!(state(&model, &parser).categorical_state.is_none());
        let spec = model.outputs[&id][0].clone();
        let address = spec["address"].as_u64().unwrap() as u16;
        let mask = spec["mask"].as_u64().unwrap() as u16;
        for (word, expected) in [(!mask, "lamp_unlit"), (mask, "lamp_lit")] {
            packet(&mut parser, address, &word.to_le_bytes());
            let output = state(&model, &parser);
            assert_eq!(output.categorical_state.as_deref(), Some(expected), "{id}");
            assert!(output.reading.is_none());
        }
        for matches in model.source_matches.values_mut() {
            *matches = false;
        }
        assert_eq!(
            state(&model, &parser).categorical_state.as_deref(),
            Some("lamp_lit")
        );
        model.outputs.get_mut(&id).unwrap()[0]["suffix"] = json!("changed");
        assert!(state(&model, &parser).categorical_state.is_none());
        model.outputs.get_mut(&id).unwrap()[0] = spec;
        model.exporter_matches = false;
        assert!(state(&model, &parser).categorical_state.is_none());
        model.exporter_matches = true;
        parser.invalidate_receipts();
        assert!(state(&model, &parser).categorical_state.is_none());
    }
    let mut profile = base.profile;
    let lamp = profile
        .channels
        .values_mut()
        .find(|c| c.method == "lamp")
        .unwrap();
    lamp.outputs[0]["max_value"] = json!(65535);
    assert!(profile.validate().is_err());
}

#[test]
fn radar_scale_accepts_only_the_export_bin_overlapping_5000_feet() {
    let (model, mut parser) = fixture();
    write_raw(&model, &mut parser, "PLT_RADARALTI_FLAG", 0);
    write_raw(&model, &mut parser, "PLT_RADAR_ALT_TEST_LIGHT", 0);
    write_raw(&model, &mut parser, "PLT_RADARALTI_NEEDLE", 10207);
    assert_eq!(
        reading(&model, &parser, "PLT_RADARALTI_NEEDLE"),
        Some(5000.0)
    );
    write_raw(&model, &mut parser, "PLT_RADARALTI_NEEDLE", 10206);
    assert_eq!(reading(&model, &parser, "PLT_RADARALTI_NEEDLE"), None);
}

#[test]
fn selector_and_rio_off_states_require_source_catalog_and_receipts() {
    for (id, raw, expected) in [
        ("PLT_FUEL_QUANT_SEL", 1, "selected_FEED"),
        ("PLT_AHRS_MODE", 2, "selected_DG"),
        ("PLT_AHRS_HEMISPHERE", 1, "selected_S"),
        ("PLT_BIT_SWITCH", 10, "selected_STICK_SW"),
        ("PLT_BIT_SWITCH_PUSH", 1, "selector_pulled_out"),
        ("RIO_HCU_TCS", 1, "TCS_selected"),
        ("RIO_HCU_RADAR", 1, "RADAR_selected"),
        ("RIO_COMP_FLAG", 65535, "range_OFF_source_asserted"),
    ] {
        let (mut model, mut parser) = fixture();
        let observe = |m: &GaugeReconstructor, p: &DcsBiosParser| {
            m.observe(p)
                .into_iter()
                .find(|o| o.identifier == id)
                .unwrap()
        };
        assert!(observe(&model, &parser).categorical_state.is_none());
        let spec = model.outputs[id][0].clone();
        let word = ((raw as u64) << spec["shift_by"].as_u64().unwrap()) as u16;
        packet(
            &mut parser,
            spec["address"].as_u64().unwrap() as u16,
            &word.to_le_bytes(),
        );
        for matches in model.source_matches.values_mut() {
            *matches = false;
        }
        let output = observe(&model, &parser);
        assert_eq!(output.categorical_state.as_deref(), Some(expected), "{id}");
        assert!(output.reading.is_none());
        if id == "RIO_COMP_FLAG" {
            assert_eq!(output.status, "source-declared-transferred-OFF-context");
            assert!(output.reason.contains("not renderer-confirmed"));
        }
        model.outputs.get_mut(id).unwrap()[0]["suffix"] = json!("changed");
        assert!(observe(&model, &parser).categorical_state.is_none());
        model.outputs.get_mut(id).unwrap()[0] = spec;
        model.exporter_matches = false;
        assert!(observe(&model, &parser).categorical_state.is_none());
        model.exporter_matches = true;
        model.aircraft_matches = false;
        assert!(observe(&model, &parser).categorical_state.is_none());
        model.aircraft_matches = true;
        parser.invalidate_receipts();
        assert!(observe(&model, &parser).categorical_state.is_none());
    }
}

#[test]
fn new_readings_require_guarded_dependencies_and_qualify_non_neutral_trim() {
    let (mut model, mut parser) = fixture();
    for (id, value) in [
        ("PLT_AIRSPEED_NEEDLE", 21783),
        ("PLT_STDBYAI_PITCH", 32767),
        ("PLT_STDBYAI_ROLL", 32767),
        ("PLT_STDBYAI_OFF_FLAG", 65535),
        ("KIKI_PLT_STDBYAI_PITCH_TRIM", 32767),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let find = |id: &str| {
        model
            .observe(&parser)
            .into_iter()
            .find(|o| o.identifier == id)
            .unwrap()
    };
    assert_eq!(
        find("PLT_AIRSPEED_NEEDLE").reading_bracket,
        Some([200.0, 210.0])
    );
    assert!(find("PLT_AIRSPEED_INNER").reading.is_none());
    assert!(find("PLT_STDBYAI_PITCH").reading.unwrap().abs() < 0.01);
    assert!(find("PLT_STDBYAI_ROLL").reading.unwrap().abs() < 0.01);
    assert!(find("PLT_STDBYAI_OFF_FLAG").categorical_state.is_some());
    write_raw(&model, &mut parser, "KIKI_PLT_STDBYAI_PITCH_TRIM", 16383);
    let output = model.observe(&parser);
    let pitch = output
        .iter()
        .find(|o| o.identifier == "PLT_STDBYAI_PITCH")
        .unwrap();
    assert!((-3.0..-2.0).contains(&pitch.reading.unwrap()));
    assert_eq!(pitch.status, "source-model-orthographic-trim-estimate");
    assert_eq!(pitch.categorical_state.as_deref(), Some("trim_non_neutral"));
    model.outputs.get_mut("PLT_STDBYAI_OFF_FLAG").unwrap()[0]["max_value"] = 32767.into();
    let output = model.observe(&parser);
    assert!(output
        .iter()
        .find(|o| o.identifier == "PLT_STDBYAI_ROLL")
        .unwrap()
        .reading
        .is_none());
    model.exporter_matches = false;
    assert!(model.observe(&parser).iter().all(|o| o.reading.is_none()
        && o.categorical_state.is_none()
        && o.reading_bracket.is_none()));
}

#[test]
fn standby_trim_compensation_keeps_optional_context_and_off_guards() {
    let (mut model, mut parser) = fixture();
    for (id, value) in [
        ("PLT_STDBYAI_PITCH", 49151),
        ("PLT_STDBYAI_OFF_FLAG", 65535),
        ("KIKI_PLT_STDBYAI_PITCH_TRIM", 65535),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser| {
        model
            .observe(parser)
            .into_iter()
            .find(|o| o.identifier == "PLT_STDBYAI_PITCH")
            .unwrap()
    };
    let missing_roll = read(&model, &parser);
    assert_eq!(
        missing_roll.status,
        "source-derived-neutral-reference-pitch"
    );
    assert!((missing_roll.reading.unwrap() - 35.0).abs() < 0.01);
    write_raw(&model, &mut parser, "PLT_STDBYAI_ROLL", 40959);
    let compensated = read(&model, &parser);
    assert_eq!(
        compensated.status,
        "source-model-orthographic-trim-estimate"
    );
    assert!((compensated.reading.unwrap() - 37.4875).abs() < 0.01);
    model.outputs.get_mut("PLT_STDBYAI_ROLL").unwrap()[0]["max_value"] = 32767.into();
    assert_eq!(read(&model, &parser).reading, missing_roll.reading);
    write_raw(&model, &mut parser, "PLT_STDBYAI_OFF_FLAG", 0);
    assert!(read(&model, &parser).reading.is_none());
    write_raw(&model, &mut parser, "PLT_STDBYAI_OFF_FLAG", 65535);
    parser.invalidate_receipts();
    assert!(read(&model, &parser).reading.is_none());
}

#[test]
fn carry_estimates_require_every_matching_dependency() {
    let (mut model, mut parser) = fixture();
    for (id, value) in [
        ("PLT_ALT_METER_SMALL_1", 16820),
        ("PLT_ALT_METER_SMALL_2", 59516),
        ("PLT_ALT_METER_SMALL_3", 58981),
        ("PLT_ALT_METER_SMALL_4", 6553),
        ("PLT_ALT_METER_10000", 0),
        ("PLT_ALT_METER_1000", 4295),
        ("PLT_ALT_METER_100", 65083),
        ("PLT_ALTIMETER_NEEDLE", 65083),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let outputs = model.observe(&parser);
    let pressure = outputs
        .iter()
        .find(|o| o.identifier == "PLT_ALT_METER_SMALL_1")
        .unwrap();
    assert_eq!(pressure.reading, Some(29.91));
    assert_eq!(pressure.status, "source-derived-display-estimate");
    let altitude = outputs
        .iter()
        .find(|o| o.identifier == "PLT_ALT_METER_10000")
        .unwrap();
    assert!((altitude.reading.unwrap() - 993.1).abs() < 0.1);
    assert_eq!(altitude.status, "source-derived-display-estimate");
    model.outputs.get_mut("PLT_ALT_METER_SMALL_4").unwrap()[0]["max_value"] = 32767.into();
    model.outputs.get_mut("PLT_ALT_METER_1000").unwrap()[0]["max_value"] = 32767.into();
    for value in model.observe(&parser) {
        if matches!(
            value.identifier.as_str(),
            "PLT_ALT_METER_SMALL_1" | "PLT_ALT_METER_10000"
        ) {
            assert!(value.reading.is_none());
        }
    }
}

#[test]
fn transferred_carry_quality_requires_success_and_all_dependencies() {
    let (mut model, mut parser) = fixture();
    let inputs = [
        ("PLT_ALT_METER_10000", 3276),
        ("PLT_ALT_METER_1000", 62258),
        ("PLT_ALT_METER_100", 64879),
        ("PLT_ALTIMETER_NEEDLE", 64879),
        ("PLT_COMP_ROLLER3", 62258),
        ("PLT_COMP_ROLLER2", 3276),
        ("PLT_COMP_ROLLER1", 3276),
        ("PLT_COMP_FLAG", 0),
    ];
    let targets = ["PLT_ALT_METER_10000", "PLT_COMP_ROLLER3"];
    for (id, value) in inputs {
        write_raw(&model, &mut parser, id, value);
    }
    for output in model.observe(&parser) {
        if targets.contains(&output.identifier.as_str()) {
            assert!(output.reading.is_some());
            assert_eq!(output.status, "source-derived-transferred-carry-estimate");
        }
    }
    write_raw(&model, &mut parser, "PLT_COMP_FLAG", 65535);
    let off = model
        .observe(&parser)
        .into_iter()
        .find(|o| o.identifier == targets[1])
        .unwrap();
    assert!(off.reading.is_none());
    assert_eq!(off.status, "unavailable");
    write_raw(&model, &mut parser, "PLT_COMP_FLAG", 0);
    for (dependency, _) in inputs {
        let original = model.outputs[dependency][0].clone();
        model.outputs.get_mut(dependency).unwrap()[0]["max_value"] = 32767.into();
        let target = if dependency.starts_with("PLT_COMP") {
            targets[1]
        } else {
            targets[0]
        };
        let output = model
            .observe(&parser)
            .into_iter()
            .find(|o| o.identifier == target)
            .unwrap();
        if dependency == "PLT_ALTIMETER_NEEDLE" {
            assert!(output.reading.is_some());
            assert_eq!(output.status, "source-derived-drum-altitude-estimate");
            assert!(output
                .reason
                .contains("source-derived-transferred-carry-estimate"));
        } else {
            assert!(output.reading.is_none(), "{dependency}");
            assert_eq!(output.status, "unavailable");
        }
        model.outputs.get_mut(dependency).unwrap()[0] = original;
    }
    // The new qualifier applies only when transferred carry is used.
    for (id, raw) in [
        ("PLT_ALT_METER_10000", 6553),
        ("PLT_COMP_ROLLER3", 58981),
        ("PLT_COMP_ROLLER2", 0),
    ] {
        write_raw(&model, &mut parser, id, raw);
    }
    for output in model.observe(&parser) {
        if targets.contains(&output.identifier.as_str()) {
            assert!(output.reading.is_some());
            assert_eq!(output.status, "source-derived-display-estimate");
        }
    }
    model.exporter_matches = false;
    assert!(model
        .observe(&parser)
        .iter()
        .filter(|o| targets.contains(&o.identifier.as_str()))
        .all(|o| o.reading.is_none()));
    model.exporter_matches = true;
    parser.set_reset_gap(std::time::Duration::ZERO);
    assert!(model
        .observe(&parser)
        .iter()
        .filter(|o| targets.contains(&o.identifier.as_str()))
        .all(|o| o.reading.is_none()));
}

#[test]
fn bingo_reconstructs_the_display_from_drums_and_retains_raw_getter() {
    let (model, mut parser) = fixture();
    write_raw(&model, &mut parser, "PLT_FUEL_BINGO_DISP", 6400);
    for (id, value) in [
        ("PLT_FUEL_BINGO_10K", 0),
        ("PLT_FUEL_BINGO_1K", 39321),
        ("PLT_FUEL_BINGO_100", 26214),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let outputs = model.observe(&parser);
    let value = outputs
        .iter()
        .find(|v| v.identifier == "PLT_FUEL_BINGO_DISP")
        .unwrap();
    assert_eq!(value.reading, Some(6400.0));
    assert_eq!(value.units.as_deref(), Some("lb"));
    assert_eq!(value.role, "user-selected reference/setpoint");
    assert_eq!(value.export_fraction, None);
    assert_eq!(value.draw_argument, None);
    assert_eq!(value.status, "source-derived-display-estimate");
}

#[test]
fn bingo_correction_preserves_raw_and_requires_matching_fresh_drums() {
    let (mut model, mut parser) = fixture();
    let inputs = [
        ("PLT_FUEL_BINGO_10K", 0),
        ("PLT_FUEL_BINGO_1K", 25262),
        ("PLT_FUEL_BINGO_100", 60652),
        ("PLT_FUEL_BINGO_DISP", 4900),
    ];
    for (id, raw) in inputs {
        write_raw(&model, &mut parser, id, raw);
    }
    let output = model
        .observe(&parser)
        .into_iter()
        .find(|o| o.identifier == "PLT_FUEL_BINGO_DISP")
        .unwrap();
    assert_eq!(output.raw, Some(json!(4900)));
    assert_eq!(output.reading, Some(3900.0));
    assert_eq!(output.status, "source-derived-display-estimate");
    assert!(output.reason.contains("4900 lb") && output.reason.contains("3900 lb"));
    for (id, _) in inputs {
        let original = model.outputs[id][0].clone();
        model.outputs.get_mut(id).unwrap()[0]["max_value"] = 32767.into();
        let output = model
            .observe(&parser)
            .into_iter()
            .find(|o| o.identifier == "PLT_FUEL_BINGO_DISP")
            .unwrap();
        if id == "PLT_FUEL_BINGO_DISP" {
            assert_eq!(output.reading, Some(3900.0));
            assert!(output.reason.contains("diagnostic only"));
        } else {
            assert!(output.reading.is_none(), "{id}");
        }
        model.outputs.get_mut(id).unwrap()[0] = original;
    }
    model.exporter_matches = false;
    assert!(model.observe(&parser).iter().all(|o| o.reading.is_none()));
    model.exporter_matches = true;
    parser.set_reset_gap(std::time::Duration::ZERO);
    assert!(model.observe(&parser).iter().all(|o| o.reading.is_none()));
}

#[test]
fn retained_overflow_getter_is_diagnostic_not_current_fuel_truth() {
    let (model, mut parser) = fixture();
    for (id, value) in [
        ("PLT_FUEL_LEFT_1K", 11796),
        ("PLT_FUEL_LEFT_100", 61602),
        ("PLT_FUEL_LEFT_DISP", 1800),
        ("PLT_FUEL_QUANT_SEL", 1),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let output = model
        .observe(&parser)
        .into_iter()
        .find(|o| o.identifier == "PLT_FUEL_LEFT_DISP")
        .unwrap();
    assert_eq!(output.raw, Some(json!(1800)));
    assert_eq!(output.reading, Some(1900.0));
    assert_eq!(output.categorical_state.as_deref(), Some("selected_feed"));
    assert_eq!(output.status, "source-derived-transferred-carry-estimate");
    assert!(output.reason.contains("may be retained") && output.reason.contains("2900 lb"));
    for (endpoint, expected) in [(0, "selected_ext"), (2, "selected_wing")] {
        write_raw(&model, &mut parser, "PLT_FUEL_QUANT_SEL", endpoint);
        let output = model
            .observe(&parser)
            .into_iter()
            .find(|o| o.identifier == "PLT_FUEL_LEFT_DISP")
            .unwrap();
        assert_eq!(output.reading, Some(1900.0));
        assert_eq!(output.categorical_state.as_deref(), Some(expected));
        assert!(!output.reason.contains("Tank group is unknown"));
    }
    parser.set_reset_gap(std::time::Duration::ZERO);
    assert!(model.observe(&parser).iter().all(|o| o.reading.is_none()));
}

#[test]
fn relaxed_counter_paths_preserve_qualification_and_disagreement_diagnostics() {
    let (model, mut parser) = fixture();
    for (id, value) in [
        ("PLT_ALT_METER_SMALL_1", 13107),
        ("PLT_ALT_METER_SMALL_2", 58981),
        ("PLT_ALT_METER_SMALL_3", 655),
        ("PLT_ALT_METER_SMALL_4", 39321),
        ("PLT_ALT_METER_10000", 0),
        ("PLT_ALT_METER_1000", 0),
        ("PLT_ALT_METER_100", 40162),
        ("PLT_ALTIMETER_NEEDLE", 40204),
        ("PLT_FUEL_LEFT_1K", 6771),
        ("PLT_FUEL_LEFT_100", 52428),
        ("PLT_FUEL_LEFT_DISP", 1700),
        ("PLT_FUEL_QUANT_SEL", 1),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let outputs = model.observe(&parser);
    let pressure = outputs
        .iter()
        .find(|o| o.identifier == "PLT_ALT_METER_SMALL_1")
        .unwrap();
    assert_eq!(pressure.reading, Some(29.06));
    assert_eq!(pressure.status, "source-derived-transferred-carry-estimate");
    let altitude = outputs
        .iter()
        .find(|o| o.identifier == "PLT_ALT_METER_10000")
        .unwrap();
    assert!(altitude.reading.is_some());
    assert!(altitude.reason.contains("0.641 ft"));
    let fuel = outputs
        .iter()
        .find(|o| o.identifier == "PLT_FUEL_LEFT_DISP")
        .unwrap();
    assert_eq!(fuel.raw, Some(json!(1700)));
    assert_eq!(fuel.reading, Some(1800.0));
    assert!(fuel.reason.contains("1700 lb") && fuel.reason.contains("1800 lb"));
}

#[test]
fn rio_fuel_uses_its_own_drums_and_preserves_guarded_carry_qualification() {
    let (mut model, mut parser) = fixture();
    let reading = |model: &GaugeReconstructor, parser: &DcsBiosParser| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == "RIO_FUEL_TOTAL_DISP")
            .unwrap()
    };
    // A pilot display or RIO getter alone cannot replace missing RIO drums.
    write_raw(&model, &mut parser, "PLT_FUEL_TOTAL_DISP", 12000);
    write_raw(&model, &mut parser, "RIO_FUEL_TOTAL_DISP", 8100);
    assert!(reading(&model, &parser).reading.is_none());
    for (id, raw) in [
        ("RIO_FUEL_TOTAL_10K", 240),
        ("RIO_FUEL_TOTAL_1K", 52428),
        ("RIO_FUEL_TOTAL_100", 5832),
    ] {
        write_raw(&model, &mut parser, id, raw);
    }
    let value = reading(&model, &parser);
    assert_eq!(value.reading, Some(8100.0));
    assert!(value.reason.contains("transferred"));
    // The raw getter is optional and its disagreement is diagnostic only.
    write_raw(&model, &mut parser, "RIO_FUEL_TOTAL_DISP", 8000);
    let value = reading(&model, &parser);
    assert_eq!(value.reading, Some(8100.0));
    assert!(value.reason.contains("RIO-only"));
    parser.invalidate_receipts();
    packet(&mut parser, 0, b"F-14B\0");
    for (id, raw) in [
        ("RIO_FUEL_TOTAL_10K", 240),
        ("RIO_FUEL_TOTAL_1K", 52428),
        ("RIO_FUEL_TOTAL_100", 5832),
    ] {
        write_raw(&model, &mut parser, id, raw);
    }
    assert_eq!(reading(&model, &parser).reading, Some(8100.0));
    model
        .source_matches
        .insert("indication_asset_0".into(), false);
    assert!(reading(&model, &parser).reading.is_none());
    model
        .source_matches
        .insert("indication_asset_0".into(), true);
    model.outputs.get_mut("RIO_FUEL_TOTAL_1K").unwrap()[0]["address"] = json!(1234);
    assert!(reading(&model, &parser).reading.is_none());
}

#[test]
fn acm_readings_preserve_sign_units_and_piecewise_geometry() {
    let (model, mut parser) = fixture();
    for (id, left, right, units) in [
        (
            "PLT_ACM_TURN_IND",
            5.206939567476577,
            5.387975717906771,
            "deg/s indicated, right positive",
        ),
        (
            "PLT_ACM_SLIP_BALL",
            3.295900419015921,
            3.270740030461953,
            "projected ball widths, right positive",
        ),
    ] {
        for raw in [0, 16384, 32767, 32768, 49151, 65535] {
            write_raw(&model, &mut parser, id, raw);
            let value = model
                .observe(&parser)
                .into_iter()
                .find(|v| v.identifier == id)
                .unwrap();
            let argument = 2.0 * f64::from(raw) / 65535.0 - 1.0;
            let expected = argument * if argument < 0.0 { left } else { right };
            assert!((value.reading.unwrap() - expected).abs() < 1e-10);
            assert_eq!(value.raw, Some(json!(raw)));
            assert_eq!(value.units.as_deref(), Some(units));
            assert_eq!(value.status, "source-model-display-estimate");
            assert!(value.categorical_state.is_none());
        }
        let curve = model.profile.channels[id].curve.as_ref().unwrap();
        assert_eq!(interpolate(&curve.points, 0.0), Some(0.0));
        assert_eq!(interpolate(&curve.points, 1.01), None);
        assert_eq!(interpolate(&curve.points, -1.01), None);
    }
}

#[test]
fn acm_readings_require_fresh_compatible_sources_but_not_each_other() {
    for id in ["PLT_ACM_TURN_IND", "PLT_ACM_SLIP_BALL"] {
        let (mut model, mut parser) = fixture();
        let reading = |model: &GaugeReconstructor, parser: &DcsBiosParser| {
            model
                .observe(parser)
                .into_iter()
                .find(|v| v.identifier == id)
                .unwrap()
        };
        assert!(reading(&model, &parser).reading.is_none());
        write_raw(&model, &mut parser, id, 49151);
        assert!(reading(&model, &parser).reading.is_some());
        for source in ["indication_asset_0", "indication_turn_slip_asset"] {
            model.source_matches.insert(source.into(), false);
            assert!(reading(&model, &parser).reading.is_none());
            model.source_matches.insert(source.into(), true);
        }
        model
            .source_matches
            .insert("indication_compass_asset".into(), false);
        assert!(reading(&model, &parser).reading.is_some());
        packet(&mut parser, 0, b"F-14A\0");
        assert!(reading(&model, &parser).reading.is_none());
        packet(&mut parser, 0, b"F-14B\0");
        model.outputs.get_mut(id).unwrap()[0]["max_value"] = json!(32767);
        assert!(reading(&model, &parser).reading.is_none());
        model.outputs.get_mut(id).unwrap()[0]["max_value"] = json!(65535);
        parser.invalidate_receipts();
        assert!(reading(&model, &parser).reading.is_none());
    }
}

#[test]
fn rio_clock_hand_roles_and_standby_direction_are_station_specific() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|o| o.identifier == id)
            .unwrap()
    };
    for (id, units, expected) in [
        ("RIO_CLOCK_H", "hours", 3.0),
        ("RIO_CLOCK_M", "minutes", 15.0),
        ("RIO_CLOCK_T", "seconds", 15.0),
        ("RIO_CLOCK_TS", "minutes", 15.0),
    ] {
        write_raw(&model, &mut parser, id, 16384);
        let value = read(&model, &parser, id);
        assert!((value.reading.unwrap() - expected).abs() < 0.001);
        assert_eq!(value.units.as_deref(), Some(units));
        write_raw(&model, &mut parser, id, 65535);
        assert_eq!(read(&model, &parser, id).reading, Some(0.0));
    }
    for (id, value) in [
        ("PLT_STDBYAI_OFF_FLAG", 65535),
        ("KIKI_PLT_STDBYAI_PITCH_TRIM", 65535),
        ("RIO_STDBYAI_PITCH", 49151),
        ("RIO_STDBYAI_ROLL", 49151),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    assert!(read(&model, &parser, "RIO_STDBYAI_PITCH").reading.is_none());
    write_raw(&model, &mut parser, "RIO_STDBYAI_OFF_FLAG", 65535);
    let pitch = read(&model, &parser, "RIO_STDBYAI_PITCH");
    assert!((pitch.reading.unwrap() - 35.0).abs() < 0.01);
    assert_eq!(pitch.status, "source-derived-neutral-reference-pitch");
    assert_eq!(
        pitch.categorical_state.as_deref(),
        Some("trim_context_unknown")
    );
    assert!((read(&model, &parser, "RIO_STDBYAI_ROLL").reading.unwrap() + 90.0).abs() < 0.01);
    model
        .source_matches
        .insert("indication_asset_2".into(), false);
    assert!(read(&model, &parser, "RIO_STDBYAI_PITCH").reading.is_some());
    model
        .source_matches
        .insert("indication_asset_1".into(), false);
    assert!(read(&model, &parser, "RIO_STDBYAI_PITCH").reading.is_none());
    model
        .source_matches
        .insert("indication_asset_1".into(), true);
    write_raw(&model, &mut parser, "RIO_STDBYAI_OFF_FLAG", 0);
    assert!(read(&model, &parser, "RIO_STDBYAI_ROLL").reading.is_none());
}

#[test]
fn rio_counter_reuse_never_borrows_pilot_dependencies() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|o| o.identifier == id)
            .unwrap()
    };
    let pilot = [
        ("PLT_ALT_METER_SMALL_1", 16820),
        ("PLT_ALT_METER_SMALL_2", 59516),
        ("PLT_ALT_METER_SMALL_3", 58981),
        ("PLT_ALT_METER_SMALL_4", 6553),
        ("PLT_ALT_METER_10000", 0),
        ("PLT_ALT_METER_1000", 4295),
        ("PLT_ALT_METER_100", 65083),
        ("PLT_ALTIMETER_NEEDLE", 65083),
        ("PLT_COMP_ROLLER3", 6553),
        ("PLT_COMP_ROLLER2", 13107),
        ("PLT_COMP_ROLLER1", 22937),
        ("PLT_COMP_FLAG", 0),
    ];
    for (id, value) in pilot {
        write_raw(&model, &mut parser, id, value);
    }
    for id in [
        "RIO_ALT_METER_SMALL_1",
        "RIO_ALT_METER_10000",
        "RIO_COMP_ROLLER3",
    ] {
        assert!(read(&model, &parser, id).reading.is_none());
    }
    for (id, value) in pilot {
        write_raw(&model, &mut parser, &id.replacen("PLT_", "RIO_", 1), value);
    }
    for id in [
        "PLT_ALT_METER_SMALL_1",
        "PLT_ALT_METER_10000",
        "PLT_COMP_ROLLER3",
    ] {
        let rio = read(&model, &parser, &id.replacen("PLT_", "RIO_", 1));
        assert!(rio.reading.is_some(), "{}: {}", id, rio.reason);
        assert_eq!(rio.reading, read(&model, &parser, id).reading);
        assert!(rio.reason.contains("RIO-only"));
    }
    assert_eq!(
        read(&model, &parser, "RIO_ALT_METER_SMALL_1").reading,
        Some(29.91)
    );
    write_raw(&model, &mut parser, "RIO_COMP_FLAG", 65535);
    assert!(read(&model, &parser, "RIO_COMP_ROLLER3").reading.is_none());
    assert!(read(&model, &parser, "RIO_COMP_ROLLER3")
        .reason
        .contains("visibility is unverified"));
    write_raw(&model, &mut parser, "RIO_COMP_FLAG", 0);
    model.outputs.get_mut("RIO_ALT_METER_SMALL_2").unwrap()[0]["max_value"] = json!(32767);
    assert!(read(&model, &parser, "RIO_ALT_METER_SMALL_1")
        .reading
        .is_none());
    parser.invalidate_receipts();
    assert!(read(&model, &parser, "RIO_COMP_ROLLER3").reading.is_none());
}

#[test]
fn rio_bdhi_bearings_use_only_the_rio_card_and_survive_range_off() {
    let (model, mut parser) = fixture();
    let read = |parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|o| o.identifier == id)
            .unwrap()
    };
    for (id, raw) in [
        ("PLT_COMP_RING", 32768),
        ("RIO_COMP_NEEDLE_ADF", 0),
        ("RIO_COMP_NEEDLE_TACAN", 0),
    ] {
        write_raw(&model, &mut parser, id, raw);
    }
    assert!(read(&parser, "RIO_COMP_NEEDLE_ADF").reading.is_none());
    write_raw(&model, &mut parser, "RIO_COMP_RING", 16384);
    write_raw(&model, &mut parser, "RIO_COMP_FLAG", 65535);
    assert!((read(&parser, "RIO_COMP_NEEDLE_ADF").reading.unwrap() - 90.0).abs() < 0.01);
    assert!((read(&parser, "RIO_COMP_NEEDLE_TACAN").reading.unwrap() - 270.0).abs() < 0.01);
    assert_eq!(
        read(&parser, "RIO_COMP_FLAG").categorical_state.as_deref(),
        Some("range_OFF_source_asserted")
    );
}

#[test]
fn rio_airspeed_reuses_coupling_without_pilot_inputs() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == id)
            .unwrap()
    };
    write_raw(&model, &mut parser, "PLT_AIRSPEED_INNER", 0);
    write_raw(&model, &mut parser, "RIO_AIRSPEED_NEEDLE", 32768);
    let ias = read(&model, &parser, "RIO_AIRSPEED_NEEDLE");
    assert!((290.0..310.0).contains(&ias.reading.unwrap()));
    assert!(read(&model, &parser, "RIO_AIRSPEED_INNER")
        .reading
        .is_none());
    write_raw(&model, &mut parser, "RIO_AIRSPEED_INNER", 0);
    assert!((0.49..0.52).contains(&read(&model, &parser, "RIO_AIRSPEED_INNER").reading.unwrap()));
    write_raw(&model, &mut parser, "RIO_AIRSPEED_INNER", 16384);
    assert_eq!(
        ias.reading,
        read(&model, &parser, "RIO_AIRSPEED_NEEDLE").reading
    );
    assert!((0.93..0.98).contains(&read(&model, &parser, "RIO_AIRSPEED_INNER").reading.unwrap()));
    model
        .source_matches
        .insert("indication_asset_2".into(), false);
    assert!(read(&model, &parser, "RIO_AIRSPEED_INNER")
        .reading
        .is_some());
    model.outputs.get_mut("RIO_AIRSPEED_INNER").unwrap()[0]["max_value"] = json!(32767);
    assert!(read(&model, &parser, "RIO_AIRSPEED_INNER")
        .reading
        .is_none());
    assert!(read(&model, &parser, "RIO_AIRSPEED_NEEDLE")
        .reading
        .is_some());
    model
        .source_matches
        .insert("indication_asset_1".into(), false);
    assert!(read(&model, &parser, "RIO_AIRSPEED_NEEDLE")
        .reading
        .is_none());
}

#[test]
fn countermeasure_composites_use_matching_drums_with_optional_getters() {
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == id)
            .unwrap()
    };
    for group in ["CHAFF", "FLARE", "JAMM"] {
        let (mut model, mut parser) = fixture();
        let id = format!("RIO_CMDS_{group}CNT_DISPLAY");
        let tens = format!("RIO_CMDS_{group}_COUNT_10");
        let units = format!("RIO_CMDS_{group}_COUNT_1");
        assert!(read(&model, &parser, &id).reading.is_none());
        write_raw(&model, &mut parser, &tens, 10485);
        assert!(read(&model, &parser, &id).reading.is_none());
        write_raw(&model, &mut parser, &units, 52428);
        let value = read(&model, &parser, &id);
        assert_eq!(value.reading, Some(18.0));
        assert_eq!(value.units.as_deref(), Some("displayed count"));
        assert_eq!(value.raw, None);
        assert!(value.reason.contains("getter unavailable"));
        let shift = model.outputs[&id][0]["shift_by"].as_u64().unwrap_or(0);
        write_raw(&model, &mut parser, &id, 28 << shift);
        let value = read(&model, &parser, &id);
        assert_eq!(value.reading, Some(18.0));
        assert_eq!(value.raw, Some(json!(28)));
        assert!(value.reason.contains("differs"));
        model.outputs.get_mut(&units).unwrap()[0]["max_value"] = json!(32767);
        assert!(read(&model, &parser, &id).reading.is_none());
        model.outputs.get_mut(&units).unwrap()[0]["max_value"] = json!(65535);
        model
            .source_matches
            .insert("indication_asset_0".into(), false);
        assert!(read(&model, &parser, &id).reading.is_none());
        model
            .source_matches
            .insert("indication_asset_0".into(), true);
        parser.invalidate_receipts();
        assert!(read(&model, &parser, &id).reading.is_none());
    }
}

#[test]
fn ahrs_selected_latitude_and_sync_position_keep_optional_context() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == id)
            .unwrap()
    };
    write_raw(&model, &mut parser, "PLT_AHRS_LAT_DIAL", 0);
    write_raw(&model, &mut parser, "PLT_COMP_SYNC_NEEDLE", 32768);
    assert!(read(&model, &parser, "PLT_AHRS_LAT_DIAL").reading.is_some());
    assert_eq!(
        read(&model, &parser, "PLT_AHRS_LAT_DIAL")
            .categorical_state
            .as_deref(),
        Some("selected_hemisphere_unknown")
    );
    assert_eq!(
        read(&model, &parser, "PLT_COMP_SYNC_NEEDLE")
            .categorical_state
            .as_deref(),
        Some("sync_mode_context_unknown")
    );
    for (id, states) in [
        (
            "PLT_AHRS_MODE",
            vec![
                "sync_inactive_COMP",
                "sync_SLAVED_context",
                "sync_inactive_DG",
            ],
        ),
        (
            "PLT_AHRS_HEMISPHERE",
            vec!["selected_hemisphere_N", "selected_hemisphere_S"],
        ),
    ] {
        let shift = model.outputs[id][0]["shift_by"].as_u64().unwrap();
        for (value, expected) in states.iter().enumerate() {
            write_raw(&model, &mut parser, id, (value as u16) << shift);
            let output = if id == "PLT_AHRS_MODE" {
                "PLT_COMP_SYNC_NEEDLE"
            } else {
                "PLT_AHRS_LAT_DIAL"
            };
            let reading = read(&model, &parser, output);
            assert!(reading.reading.is_some());
            assert_eq!(reading.categorical_state.as_deref(), Some(*expected));
        }
    }
    for (raw_value, expected) in [(0, -1.0), (65535, 1.0)] {
        write_raw(&model, &mut parser, "PLT_COMP_SYNC_NEEDLE", raw_value);
        assert_eq!(
            read(&model, &parser, "PLT_COMP_SYNC_NEEDLE").reading,
            Some(expected)
        );
    }
    write_raw(&model, &mut parser, "PLT_AHRS_LAT_DIAL", 55000);
    let blank = read(&model, &parser, "PLT_AHRS_LAT_DIAL");
    assert!(blank.reading.is_none() && blank.categorical_state.is_none());
    write_raw(&model, &mut parser, "PLT_AHRS_LAT_DIAL", 0);
    model
        .source_matches
        .insert("indication_asset_2".into(), false);
    assert!(read(&model, &parser, "PLT_AHRS_LAT_DIAL").reading.is_none());
    assert!(read(&model, &parser, "PLT_COMP_SYNC_NEEDLE")
        .reading
        .is_some());
    model
        .source_matches
        .insert("indication_front05_asset".into(), false);
    assert!(read(&model, &parser, "PLT_COMP_SYNC_NEEDLE")
        .reading
        .is_none());
}

#[test]
fn selected_references_are_station_specific_and_do_not_require_measured_speed() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == id)
            .unwrap()
    };
    for (id, expected_low, expected_high) in [
        ("PLT_AIRSPEED_POINTER1", 80.89655, 194.89492),
        ("RIO_AIRSPEED_POINTER2", 81.61955, 195.28867),
    ] {
        write_raw(&model, &mut parser, id, 0);
        assert!((read(&model, &parser, id).reading.unwrap() - expected_low).abs() < 0.001);
        write_raw(&model, &mut parser, id, 65535);
        assert!((read(&model, &parser, id).reading.unwrap() - expected_high).abs() < 0.001);
    }
    for id in ["PLT_AIRSPEED_POINTER2", "RIO_AIRSPEED_POINTER1"] {
        write_raw(&model, &mut parser, id, 0);
        let zero = read(&model, &parser, id);
        assert!(zero.reading.is_some());
        assert!(zero.reason.contains("Latent"));
        write_raw(&model, &mut parser, id, 65535);
        assert_eq!(read(&model, &parser, id).reading, zero.reading);
        assert_ne!(read(&model, &parser, id).raw, zero.raw);
        write_raw(&model, &mut parser, id, 16384);
        assert!(read(&model, &parser, id).reading.is_none());
    }
    model
        .source_matches
        .insert("indication_asset_2".into(), false);
    assert!(read(&model, &parser, "PLT_AIRSPEED_POINTER1")
        .reading
        .is_none());
    assert!(read(&model, &parser, "RIO_AIRSPEED_POINTER2")
        .reading
        .is_some());
    model
        .source_matches
        .insert("indication_front03_asset".into(), false);
    assert!(read(&model, &parser, "RIO_AIRSPEED_POINTER2")
        .reading
        .is_none());
}

#[test]
fn elevation_scale_and_optional_selector_context_are_separate() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == id)
            .unwrap()
    };
    for id in ["RIO_ELEVATION_RADAR", "RIO_ELEVATION_TCS"] {
        for (raw_value, degrees) in [(0, -80.0), (32768, 0.0), (65535, 60.0)] {
            write_raw(&model, &mut parser, id, raw_value);
            assert!((read(&model, &parser, id).reading.unwrap() - degrees).abs() < 0.002);
        }
    }
    assert_eq!(
        read(&model, &parser, "RIO_ELEVATION_TCS")
            .categorical_state
            .as_deref(),
        Some("elevation_source_context_unknown")
    );
    let tcs = &model.outputs["RIO_HCU_TCS"][0];
    let radar = &model.outputs["RIO_HCU_RADAR"][0];
    assert_eq!(tcs["address"], radar["address"]);
    let address = tcs["address"].as_u64().unwrap() as u16;
    let tcs_bit = 1u16 << tcs["shift_by"].as_u64().unwrap();
    let radar_bit = 1u16 << radar["shift_by"].as_u64().unwrap();
    for (bits, expected) in [
        (tcs_bit, "TCS_elevation_indication"),
        (radar_bit, "commanded_radar_elevation_indication"),
        (0, "elevation_source_context_unknown"),
        (tcs_bit | radar_bit, "elevation_source_context_unknown"),
    ] {
        packet(&mut parser, address, &bits.to_le_bytes());
        let value = read(&model, &parser, "RIO_ELEVATION_TCS");
        assert_eq!(value.reading, Some(60.0));
        assert_eq!(value.categorical_state.as_deref(), Some(expected));
    }
    model
        .source_matches
        .insert("indication_asset_2".into(), false);
    assert!(read(&model, &parser, "RIO_ELEVATION_RADAR")
        .reading
        .is_some());
    model
        .source_matches
        .insert("indication_rio_rollers_asset".into(), false);
    assert!(read(&model, &parser, "RIO_ELEVATION_RADAR")
        .reading
        .is_none());
}

#[test]
fn panel_categories_use_their_own_assets_and_domains() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == id)
            .unwrap()
    };
    for (id, raw_value, expected, asset) in [
        (
            "PLT_ALT_METER_STBY",
            65535,
            "STBY_exposed",
            "indication_asset_2",
        ),
        (
            "RIO_ALT_METER_STBY",
            65535,
            "STBY_exposed",
            "indication_asset_1",
        ),
        (
            "PLT_WEAPON_STORE_6",
            32767,
            "checkerboard_selected_ready_indication",
            "indication_acm_asset",
        ),
        (
            "RIO_TACAN_COMAND_IND",
            65535,
            "PLT_command_indication",
            "indication_rio_rollers_asset",
        ),
        (
            "RIO_DDD_RADAR_MODE",
            38993,
            "RWS",
            "indication_rio_rollers_asset",
        ),
        (
            "RIO_TID_SRC_ROLLER",
            57343,
            "OWN_A_C",
            "indication_rio_rollers_asset",
        ),
        (
            "RIO_DDD_RANGE_ROLLER",
            65535,
            "blank",
            "indication_rio_rollers_asset",
        ),
        (
            "RIO_TID_STEER_ROLLER",
            65535,
            "blank",
            "indication_rio_rollers_asset",
        ),
        (
            "PLT_HSD_BIT_INDICATOR",
            65535,
            "HSD_BIT_failure_indication",
            "indication_asset_5",
        ),
    ] {
        assert!(read(&model, &parser, id).categorical_state.is_none());
        write_raw(&model, &mut parser, id, raw_value);
        assert_eq!(
            read(&model, &parser, id).categorical_state.as_deref(),
            Some(expected)
        );
        assert!(read(&model, &parser, id).reading.is_none());
        model.source_matches.insert(asset.into(), false);
        assert!(read(&model, &parser, id).categorical_state.is_none());
        model.source_matches.insert(asset.into(), true);
    }
    // STBY reports backup mode without rejecting the altitude drum reading.
    for prefix in ["PLT", "RIO"] {
        for part in ["10000", "1000", "100"] {
            write_raw(
                &model,
                &mut parser,
                &format!("{prefix}_ALT_METER_{part}"),
                0,
            );
        }
        assert_eq!(
            read(&model, &parser, &format!("{prefix}_ALT_METER_10000")).reading,
            Some(0.0)
        );
    }
    let id = "PLT_TACAN_GO";
    let shift = model.outputs[id][0]["shift_by"].as_u64().unwrap();
    write_raw(&model, &mut parser, id, 1 << shift);
    assert_eq!(read(&model, &parser, id).raw, Some(json!(1)));
    assert_eq!(
        read(&model, &parser, id).categorical_state.as_deref(),
        Some("lamp_lit")
    );
    model
        .source_matches
        .insert("indication_asset_0".into(), false);
    assert_eq!(
        read(&model, &parser, id).categorical_state.as_deref(),
        Some("lamp_lit")
    );
    model.exporter_matches = false;
    assert!(read(&model, &parser, id).categorical_state.is_none());
}

#[test]
fn recording_minutes_require_own_three_drums() {
    let (mut model, mut parser) = fixture();
    let read = |model: &GaugeReconstructor, parser: &DcsBiosParser| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == "RIO_RECORD_MIN_HI")
            .unwrap()
    };
    write_raw(&model, &mut parser, "RIO_RECORD_MIN_HI", 6553);
    write_raw(&model, &mut parser, "RIO_RECORD_MIN_MED", 13107);
    assert!(read(&model, &parser).reading.is_none());
    write_raw(&model, &mut parser, "RIO_RECORD_MIN_LOW", 19660);
    let value = read(&model, &parser);
    assert_eq!(value.reading, Some(123.0));
    assert_eq!(value.raw, Some(json!(6553)));
    assert_eq!(value.units.as_deref(), Some("minutes displayed"));
    assert!(value.reason.contains("AVTR is not modelled"));
    model
        .source_matches
        .insert("indication_asset_2".into(), false);
    assert_eq!(read(&model, &parser).reading, Some(123.0));
    model.outputs.get_mut("RIO_RECORD_MIN_MED").unwrap()[0]["max_value"] = json!(32767);
    assert!(read(&model, &parser).reading.is_none());
    model.outputs.get_mut("RIO_RECORD_MIN_MED").unwrap()[0]["max_value"] = json!(65535);
    model
        .source_matches
        .insert("indication_asset_1".into(), false);
    assert!(read(&model, &parser).reading.is_none());
    model
        .source_matches
        .insert("indication_asset_1".into(), true);
    parser.invalidate_receipts();
    assert!(read(&model, &parser).reading.is_none());
}

#[test]
fn ammunition_and_signed_gun_lead_use_complete_drums() {
    for group in ["AMMO", "GUN_LEAD"] {
        let (mut model, mut parser) = fixture();
        let id = format!("PLT_{group}_DISP");
        let read = |model: &GaugeReconstructor, parser: &DcsBiosParser| {
            model
                .observe(parser)
                .into_iter()
                .find(|v| v.identifier == id)
                .unwrap()
        };
        write_raw(&model, &mut parser, &format!("PLT_{group}_100"), 39321);
        write_raw(&model, &mut parser, &format!("PLT_{group}_10"), 45874);
        assert!(read(&model, &parser).reading.is_none());
        write_raw(&model, &mut parser, &format!("PLT_{group}_1"), 39321);
        if group == "GUN_LEAD" {
            assert!(read(&model, &parser).reading.is_none());
            write_raw(&model, &mut parser, "PLT_GUN_LEAD_PLUSMINUS", 0);
        }
        let value = read(&model, &parser);
        assert_eq!(value.reading, Some(676.0));
        assert_eq!(value.raw, None);
        assert!(value.reason.contains("getter unavailable"));
        let shift = model.outputs[&id][0]["shift_by"].as_u64().unwrap_or(0);
        write_raw(&model, &mut parser, &id, 200 << shift);
        assert_eq!(read(&model, &parser).raw, Some(json!(200)));
        assert!(read(&model, &parser).reason.contains("differs"));
        // Full display remains readable beyond the old getter's bound.
        write_raw(&model, &mut parser, &format!("PLT_{group}_100"), 58981);
        assert_eq!(read(&model, &parser).reading, Some(976.0));
        if group == "GUN_LEAD" {
            assert!(read(&model, &parser).reason.contains("outside the manual"));
            write_raw(&model, &mut parser, "PLT_GUN_LEAD_PLUSMINUS", 65535);
            assert_eq!(read(&model, &parser).reading, Some(-976.0));
            for (part, raw_value) in [("100", 13107), ("10", 39321), ("1", 19660)] {
                write_raw(
                    &model,
                    &mut parser,
                    &format!("PLT_GUN_LEAD_{part}"),
                    raw_value,
                );
            }
            assert_eq!(read(&model, &parser).reading, Some(-263.0));
            assert!(!read(&model, &parser).reason.contains("outside the manual"));
            let sign = model
                .observe(&parser)
                .into_iter()
                .find(|v| v.identifier == "PLT_GUN_LEAD_PLUSMINUS")
                .unwrap();
            assert_eq!(sign.categorical_state.as_deref(), Some("minus"));
            write_raw(&model, &mut parser, "PLT_GUN_LEAD_PLUSMINUS", 32768);
            assert!(read(&model, &parser).reading.is_none());
            write_raw(&model, &mut parser, "PLT_GUN_LEAD_PLUSMINUS", 0);
        }
        model
            .source_matches
            .insert("indication_asset_2".into(), false);
        assert!(read(&model, &parser).reading.is_none());
        model
            .source_matches
            .insert("indication_asset_2".into(), true);
        model.outputs.get_mut(&format!("PLT_{group}_10")).unwrap()[0]["max_value"] = json!(32767);
        assert!(read(&model, &parser).reading.is_none());
    }
}

#[test]
fn signed_draw_argument_is_distinct_from_export_fraction() {
    let (model, mut parser) = fixture();
    write_raw(&model, &mut parser, "PLT_VSI_NEEDLE", 32768);
    let values = model.observe(&parser);
    let value = values
        .iter()
        .find(|v| v.identifier == "PLT_VSI_NEEDLE")
        .unwrap();
    assert!((value.export_fraction.unwrap() - 0.5).abs() < 0.00001);
    assert!((value.draw_argument.unwrap() - 1.0 / 65535.0).abs() < 1e-10);
    assert!(value.reading.unwrap().abs() < 1.0);
}

#[test]
fn unresolved_fuel_and_pressure_scales_have_no_engineering_reading() {
    let (model, mut parser) = fixture();
    for id in [
        "PLT_FUEL_TOTAL_DISP",
        "PLT_BRAKE_PRESS_L",
        "PLT_BRAKE_PRESS_R",
        "PLT_AIRSPEED_NEEDLE",
    ] {
        write_raw(&model, &mut parser, id, 1000);
    }
    for value in model.observe(&parser) {
        assert_eq!(value.reading, None);
    }
    assert_eq!(
        model.profile.channels["PLT_BRAKE_PRESS_L"].argument,
        Some(9260)
    );
    assert_eq!(
        model.profile.channels["PLT_BRAKE_PRESS_R"].argument,
        Some(9261)
    );
    let fixed_digit = &model.profile.channels["PLT_FUEL_BINGO_1"];
    assert!(fixed_digit.argument.is_none() && fixed_digit.limits.is_none());
    let trim = &model.profile.channels["KIKI_PLT_STDBYAI_PITCH_TRIM"];
    assert_eq!(trim.argument, Some(19103));
    assert_eq!(trim.limits, Some([-1.0, 1.0]));
    assert_eq!(trim.method, "unavailable");
}

#[test]
fn missing_stale_wrong_variant_and_source_mismatch_are_unavailable() {
    let (mut model, mut parser) = fixture();
    assert!(model.observe(&parser).iter().all(|v| v.reading.is_none()));
    write_raw(&model, &mut parser, "PLT_FUEL_BINGO_DISP", 6400);
    model.exporter_matches = false;
    assert!(model.observe(&parser).iter().all(|v| v.reading.is_none()));
    model.exporter_matches = true;
    model.aircraft_matches = false;
    assert!(model.observe(&parser).iter().all(|v| v.reading.is_none()));
    model.aircraft_matches = true;
    packet(&mut parser, 0, b"F-14A\0");
    assert!(model.observe(&parser).iter().all(|v| v.reading.is_none()));
    packet(&mut parser, 0, b"F-14B\0");
    parser.invalidate_receipts();
    assert!(model.observe(&parser).iter().all(|v| v.raw.is_none()));
}

#[test]
fn decoding_checks_masks_shifts_types_and_catalog_bounds() {
    let mut parser = DcsBiosParser::new();
    packet(&mut parser, 100, &[0xb0, 0x12, b'4', b'2', 0, b'9']);
    let mut spec = json!({"address":100,"type":"integer","mask":240,"shift_by":4,"max_value":15});
    assert_eq!(decode_output(&parser, &spec), Some(json!(11)));
    spec["max_value"] = json!(10);
    assert_eq!(decode_output(&parser, &spec), None);
    spec["shift_by"] = json!(16);
    assert_eq!(decode_output(&parser, &spec), None);
    let string = json!({"address":102,"type":"string","max_length":4});
    assert_eq!(decode_output(&parser, &string), Some(json!("42")));
    parser.set_reset_gap(std::time::Duration::ZERO);
    assert_eq!(decode_output(&parser, &string), None);
}

#[test]
fn profile_covers_all_components_and_does_not_adopt_unmeasured_luts() {
    let (model, _) = fixture();
    let components: std::collections::BTreeSet<_> = model
        .profile
        .channels
        .values()
        .map(|c| &c.component_id)
        .collect();
    assert_eq!(components.len(), 52);
    assert_eq!(model.profile.channels.len(), 580);
    assert_eq!(
        model
            .profile
            .channels
            .values()
            .filter(|c| c.method != "unavailable")
            .count(),
        513
    );
    assert!(requires_reconstruction("PLT_AIRSPEED_NEEDLE"));
    assert!(requires_reconstruction("PLT_FUEL_BINGO_DISP"));
    for (id, channel) in &model.profile.channels {
        if channel.component_id == "lik-electronic-instrument-group" {
            assert_eq!(
                channel.method, "indicated_curve",
                "missing empirical promotion: {id}"
            );
            assert_eq!(channel.role_status, "empirical-registered");
        }
    }
}

#[test]
fn empirical_engine_holdout_bounds_context_and_source_guards() {
    let (mut model, mut parser) = fixture();
    let cases = [
        ("RPM", 40682, 27933, 45189, 85.0314818034307),
        ("TIT", 10336, 9624, 13562, 536.4116020540602),
        ("FF", 26649, 10766, 36866, 3083.7029282977564),
    ];
    for (name, holdout, low, high, expected) in cases {
        for side in ["L", "R"] {
            let id = format!("PLT_ENGINE_{name}_{side}");
            let observe = |model: &GaugeReconstructor, parser: &DcsBiosParser| {
                model
                    .observe(parser)
                    .into_iter()
                    .find(|o| o.identifier == id)
                    .unwrap()
            };
            write_raw(&model, &mut parser, &id, holdout);
            let output = observe(&model, &parser);
            assert!((output.reading.unwrap() - expected).abs() < 0.000001);
            assert_eq!(output.status, "empirical-display-estimate");
            assert_eq!(
                output.categorical_state.as_deref(),
                Some("test_context_unknown")
            );
            assert!(output.reason.contains("does not establish"));
            for raw in [low, high] {
                write_raw(&model, &mut parser, &id, raw);
                assert!(observe(&model, &parser).reading.is_some());
            }
            for raw in [low - 1, high + 1] {
                write_raw(&model, &mut parser, &id, raw);
                let output = observe(&model, &parser);
                assert!(output.reading.is_some());
                assert_eq!(output.status, "extrapolated-display-estimate");
                assert!(output.reason.contains("linearity is untested"));
            }
            let points = &model.profile.channels[&id].curve.as_ref().unwrap().points;
            for endpoint in [points.first().unwrap(), points.last().unwrap()] {
                assert_eq!(interpolate(points, endpoint[0]), Some(endpoint[1]));
            }
            assert!(interpolate(points, points[0][0] - 0.000001).is_none());
            assert!(interpolate(points, points.last().unwrap()[0] + 0.000001).is_none());
            let mapped_low = (points.first().unwrap()[0] * 65535.0).floor() as u16;
            let mapped_high = (points.last().unwrap()[0] * 65535.0).floor() as u16;
            for raw in [mapped_low, mapped_high] {
                write_raw(&model, &mut parser, &id, raw);
                assert!(observe(&model, &parser).reading.is_some());
            }
            for raw in [mapped_low.checked_sub(1), mapped_high.checked_add(1)]
                .into_iter()
                .flatten()
            {
                write_raw(&model, &mut parser, &id, raw);
                let output = observe(&model, &parser);
                assert!(output.raw.is_some() && output.reading.is_none());
            }
            write_raw(&model, &mut parser, &id, holdout);
            model.aircraft_matches = false;
            assert!(observe(&model, &parser).reading.is_none());
            model.aircraft_matches = true;
            model.exporter_matches = false;
            assert!(observe(&model, &parser).reading.is_none());
            model.exporter_matches = true;
        }
    }
    write_raw(&model, &mut parser, "PLT_BIT_SWITCH", 3);
    // write_raw writes the full packed word; PUSH occupies bit14.
    write_raw(&model, &mut parser, "PLT_BIT_SWITCH_PUSH", 1 << 14);
    for output in model
        .observe(&parser)
        .into_iter()
        .filter(|o| o.role_status == "empirical-registered")
    {
        assert!(output.reading.is_none());
        assert_eq!(
            output.categorical_state.as_deref(),
            Some("inst_test_selected_and_pulled")
        );
    }
    for (selector, push, context) in [
        (0, 0, "calibrated_off_unpulled"),
        (4, 1 << 14, "other_test_context"),
        (3, 0, "other_test_context"),
    ] {
        write_raw(&model, &mut parser, "PLT_BIT_SWITCH", selector);
        write_raw(&model, &mut parser, "PLT_BIT_SWITCH_PUSH", push);
        for output in model
            .observe(&parser)
            .into_iter()
            .filter(|o| o.role_status == "empirical-registered")
        {
            assert!(output.reading.is_some());
            assert_eq!(output.categorical_state.as_deref(), Some(context));
        }
    }
    parser.invalidate_receipts();
    assert!(model.observe(&parser).iter().all(|o| o.reading.is_none()));
}

#[test]
fn engine_analogue_scales_keep_side_specific_tables_and_source_guards() {
    let (mut model, mut parser) = fixture();
    let cases = [
        ("PLT_ENGINE_OIL_PRESS_L", 44.62826898, "psi indicated", 21),
        ("PLT_ENGINE_OIL_PRESS_R", 44.82596174, "psi indicated", 21),
        (
            "PLT_ENGINE_NOZZLE_L",
            50.10217003,
            "percent open indicated",
            11,
        ),
        (
            "PLT_ENGINE_NOZZLE_R",
            50.33182093,
            "percent open indicated",
            11,
        ),
    ];
    for (id, midpoint, units, count) in cases {
        let channel = &model.profile.channels[id];
        let curve = channel.curve.as_ref().unwrap();
        assert_eq!(curve.points.len(), count);
        assert_eq!(interpolate(&curve.points, 0.0), Some(0.0));
        assert_eq!(interpolate(&curve.points, 1.0), Some(100.0));
        assert!((interpolate(&curve.points, 0.5).unwrap() - midpoint).abs() < 0.000001);
        write_raw(&model, &mut parser, id, 32768);
        let value = model
            .observe(&parser)
            .into_iter()
            .find(|o| o.identifier == id)
            .unwrap();
        assert!((value.reading.unwrap() - midpoint).abs() < 0.01);
        assert_eq!(value.units.as_deref(), Some(units));
        assert_eq!(value.status, "source-model-display-estimate");
    }
    model.aircraft_matches = false;
    assert!(model.observe(&parser).iter().all(|o| o.reading.is_none()));
    model.aircraft_matches = true;
    parser.invalidate_receipts();
    assert!(model.observe(&parser).iter().all(|o| o.reading.is_none()));
}

#[test]
fn independent_display_inputs_do_not_require_diagnostic_or_unrelated_inputs() {
    let (mut model, mut parser) = fixture();
    for (id, raw) in [
        ("PLT_STDBYAI_ROLL", 32768),
        ("PLT_STDBYAI_OFF_FLAG", 65535),
        ("PLT_FUEL_LEFT_1K", 6553),
        ("PLT_FUEL_LEFT_100", 52428),
    ] {
        write_raw(&model, &mut parser, id, raw);
    }
    let values = model.observe(&parser);
    let roll = values
        .iter()
        .find(|o| o.identifier == "PLT_STDBYAI_ROLL")
        .unwrap();
    assert!(roll.reading.unwrap().abs() < 0.01);
    let fuel = values
        .iter()
        .find(|o| o.identifier == "PLT_FUEL_LEFT_DISP")
        .unwrap();
    assert_eq!(fuel.raw, None);
    assert_eq!(fuel.reading, Some(1800.0));
    assert_eq!(fuel.categorical_state.as_deref(), Some("selected_unknown"));
    assert!(fuel.reason.contains("getter is unavailable"));
    assert!(fuel.reason.contains("Tank group is unknown"));
    model.outputs.get_mut("PLT_FUEL_LEFT_100").unwrap()[0]["max_value"] = 32767.into();
    assert!(model
        .observe(&parser)
        .iter()
        .find(|o| o.identifier == "PLT_FUEL_LEFT_DISP")
        .unwrap()
        .reading
        .is_none());
}

#[test]
fn standby_base_pitch_and_axis_heading_keep_optional_context_qualified() {
    let (model, mut parser) = fixture();
    write_raw(&model, &mut parser, "PLT_STDBYAI_OFF_FLAG", 65535);
    write_raw(&model, &mut parser, "PLT_COMPBALL_VERTICAL", 32768);
    write_raw(&model, &mut parser, "PLT_COMPBALL_HORIZONTAL", 16384);
    for (pitch_raw, expected) in [(0, -70.0), (65535, 70.0)] {
        write_raw(&model, &mut parser, "PLT_STDBYAI_PITCH", pitch_raw);
        let outputs = model.observe(&parser);
        let pitch = outputs
            .iter()
            .find(|o| o.identifier == "PLT_STDBYAI_PITCH")
            .unwrap();
        assert_eq!(pitch.reading, Some(expected));
        assert_eq!(pitch.status, "source-derived-neutral-reference-pitch");
        assert_eq!(
            pitch.categorical_state.as_deref(),
            Some("trim_context_unknown")
        );
    }
    let heading = model
        .observe(&parser)
        .into_iter()
        .find(|o| o.identifier == "PLT_COMPBALL_HORIZONTAL")
        .unwrap();
    assert!((heading.reading.unwrap() - 90.0).abs() < 0.01);
    assert_eq!(heading.status, "source-model-axis-heading-estimate");
    assert_eq!(
        heading.categorical_state.as_deref(),
        Some("roll_context_unknown")
    );
    for non_neutral in [0, 65535] {
        write_raw(
            &model,
            &mut parser,
            "KIKI_PLT_STDBYAI_PITCH_TRIM",
            non_neutral,
        );
        write_raw(&model, &mut parser, "PLT_COMPBALL_ROLL", non_neutral);
        let outputs = model.observe(&parser);
        assert_eq!(
            outputs
                .iter()
                .find(|o| o.identifier == "PLT_STDBYAI_PITCH")
                .unwrap()
                .reading,
            Some(70.0)
        );
        assert_eq!(
            outputs
                .iter()
                .find(|o| o.identifier == "PLT_COMPBALL_HORIZONTAL")
                .unwrap()
                .categorical_state
                .as_deref(),
            Some("roll_non_neutral")
        );
    }
    write_raw(&model, &mut parser, "PLT_STDBYAI_OFF_FLAG", 0);
    write_raw(&model, &mut parser, "PLT_COMPBALL_VERTICAL", 0);
    for output in model.observe(&parser) {
        if matches!(
            output.identifier.as_str(),
            "PLT_STDBYAI_PITCH" | "PLT_COMPBALL_HORIZONTAL"
        ) {
            assert!(output.reading.is_none());
            assert_eq!(output.status, "unavailable");
        }
    }
}

#[test]
fn supplementary_promotions_preserve_units_gates_and_test_context() {
    let (model, mut parser) = fixture();
    for (id, raw) in [
        ("PLT_CABIN_PRESS", 65535),
        ("PLT_STABI_IND_L", 0),
        ("PLT_STABI_IND_R", 65535),
        ("PLT_RUDDER_IND_L", 0),
        ("PLT_RUDDER_IND_R", 65535),
        ("PLT_LIQU_OXY_NEEDLE", 65535),
        ("PLT_LIQU_OXY_FLAG", 65535),
        ("PLT_BRAKE_PRESS_L", 0),
        ("PLT_BRAKE_PRESS_R", 65535),
        ("PLT_COMPBALL_HORIZONTAL", 16384),
        ("PLT_COMPBALL_VERTICAL", 32768),
        ("PLT_COMPBALL_ROLL", 32768),
    ] {
        write_raw(&model, &mut parser, id, raw);
    }
    let values = model.observe(&parser);
    let get = |id: &str| values.iter().find(|o| o.identifier == id).unwrap();
    for (id, expected) in [
        ("PLT_CABIN_PRESS", 50000.0),
        ("PLT_STABI_IND_L", -15.0),
        ("PLT_STABI_IND_R", 35.0),
        ("PLT_RUDDER_IND_L", -30.0),
        ("PLT_RUDDER_IND_R", 30.0),
        ("PLT_LIQU_OXY_NEEDLE", 20.0),
    ] {
        assert_eq!(get(id).reading, Some(expected), "{id}");
        assert_eq!(get(id).status, "source-model-display-estimate");
    }
    assert_eq!(
        get("PLT_LIQU_OXY_NEEDLE").categorical_state.as_deref(),
        Some("test_context_unknown")
    );
    assert_eq!(
        get("PLT_BRAKE_PRESS_L").categorical_state.as_deref(),
        Some("red_band")
    );
    assert_eq!(
        get("PLT_BRAKE_PRESS_R").categorical_state.as_deref(),
        Some("green_band")
    );
    assert!(get("PLT_BRAKE_PRESS_L").reading.is_none());
    assert!((get("PLT_COMPBALL_HORIZONTAL").reading.unwrap() - 90.0).abs() < 0.01);
    write_raw(&model, &mut parser, "PLT_BIT_SWITCH", 3);
    write_raw(&model, &mut parser, "PLT_BIT_SWITCH_PUSH", 1 << 14);
    let values = model.observe(&parser);
    let lox = values
        .iter()
        .find(|o| o.identifier == "PLT_LIQU_OXY_NEEDLE")
        .unwrap();
    assert_eq!(
        lox.categorical_state.as_deref(),
        Some("inst_test_selected_and_pulled")
    );
    assert_eq!(lox.reading, Some(20.0)); // The pointer remains the reading, not a synthetic test value.
    write_raw(&model, &mut parser, "PLT_LIQU_OXY_FLAG", 0);
    write_raw(&model, &mut parser, "PLT_COMPBALL_VERTICAL", 40000);
    for value in model.observe(&parser) {
        if value.identifier == "PLT_LIQU_OXY_NEEDLE" {
            assert!(value.reading.is_none());
        } else if value.identifier == "PLT_COMPBALL_HORIZONTAL" {
            assert!(value.reading.is_some());
            assert_eq!(value.status, "source-model-orthographic-heading-estimate");
        }
    }
}

#[test]
fn tilted_compass_requires_roll_and_source_identity_and_qualifies_geometry() {
    let (mut model, mut parser) = fixture();
    for (id, value) in [
        ("PLT_COMPBALL_HORIZONTAL", 24576),
        ("PLT_COMPBALL_VERTICAL", 40959),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let output = |model: &GaugeReconstructor, parser: &DcsBiosParser| {
        model
            .observe(parser)
            .into_iter()
            .find(|v| v.identifier == "PLT_COMPBALL_HORIZONTAL")
            .unwrap()
    };
    let missing = output(&model, &parser);
    assert!(missing.reading.is_none());
    assert_eq!(missing.status, "unavailable");
    assert!(missing.categorical_state.is_none());
    write_raw(&model, &mut parser, "PLT_COMPBALL_ROLL", 32768);
    let value = output(&model, &parser);
    assert!((value.reading.unwrap() - 139.1).abs() < 0.03);
    assert_eq!(value.status, "source-model-orthographic-heading-estimate");
    assert!(value.reason.contains("five-degree paint precision"));
    for (id, value) in [
        ("PLT_COMPBALL_HORIZONTAL", 0),
        ("PLT_COMPBALL_VERTICAL", 0),
        ("PLT_COMPBALL_ROLL", 0),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    let hidden = output(&model, &parser);
    assert!(hidden.reading.is_none());
    assert_eq!(hidden.status, "unavailable");
    assert!(hidden.categorical_state.is_none());
    assert!(hidden.reason.contains("reference row"));
    for (id, value) in [
        ("PLT_COMPBALL_HORIZONTAL", 24576),
        ("PLT_COMPBALL_VERTICAL", 40959),
        ("PLT_COMPBALL_ROLL", 32768),
    ] {
        write_raw(&model, &mut parser, id, value);
    }
    model
        .source_matches
        .insert("indication_compass_asset".into(), false);
    assert!(output(&model, &parser).reading.is_none());
    model
        .source_matches
        .insert("indication_compass_asset".into(), true);
    parser.invalidate_receipts();
    assert!(output(&model, &parser).reading.is_none());
}

#[test]
fn loader_binds_sources_and_aircraft_without_accepting_future_source_drift() {
    // Synthetic source files test binding mechanics, not aircraft calibration.
    let root = tempfile::tempdir().unwrap();
    let bios = root.path().join("bios");
    let dcs = root.path().join("dcs");
    for path in [
        bios.join("lib/modules/aircraft_modules"),
        bios.join("lib/modules/memory_map"),
        bios.join("doc/json"),
        dcs.join("Mods/aircraft/F14/Cockpit"),
    ] {
        std::fs::create_dir_all(path).unwrap();
    }
    let module = bios.join("lib/modules/aircraft_modules/F-14.lua");
    let helper = bios.join("lib/modules/Module.lua");
    let allocation = bios.join("lib/modules/memory_map/MemoryAllocation.lua");
    let draw_args = dcs.join("Mods/aircraft/F14/Cockpit/draw_args.lua");
    let args = "FUEL_BingoFuel10k = 6020,\nFUEL_BingoFuel1k = 6021,\nFUEL_BingoFuel100 = 6022,\nFUEL_BingoFuel10 = 6023,\nFUEL_BingoFuel1 = 6024,\n";
    std::fs::write(&module, "fixture\r\nmodule\r\n").unwrap();
    std::fs::write(&helper, "fixture\nhelper\n").unwrap();
    std::fs::write(&allocation, "fixture\r\nallocation\r\n").unwrap();
    std::fs::write(&draw_args, args).unwrap();
    std::fs::write(dcs.join("autoupdate.cfg"), r#"{"version":"2.9.30.28738"}"#).unwrap();
    std::fs::write(
        bios.join("doc/json/AircraftAliases.json"),
        r#"{"F-14B":["F-14"]}"#,
    )
    .unwrap();
    std::fs::write(bios.join("doc/json/MetadataStart.json"), r#"{"Metadata":{"_ACFT_NAME":{"identifier":"_ACFT_NAME","outputs":[{"type":"string","address":0,"max_length":6}]}}}"#).unwrap();
    std::fs::write(bios.join("doc/json/F-14.json"), "{}").unwrap();
    let make_profile = || {
        let mut profile: Profile = serde_json::from_str(PROFILE).unwrap();
        // This fixture tests text binding, not installed binary assets.
        for source in profile.sources.values_mut() {
            source.dcs_relative_path = None;
        }
        for channel in profile.channels.values_mut() {
            channel.required_sources.clear();
        }
        profile
            .sources
            .get_mut("bios_module")
            .unwrap()
            .normalized_fnv1a64 = Some(normalized_fingerprint("fixture\nmodule\n"));
        profile
            .sources
            .get_mut("bios_helper")
            .unwrap()
            .normalized_fnv1a64 = Some(normalized_fingerprint("fixture\nhelper\n"));
        profile
            .sources
            .get_mut("bios_memory_allocation")
            .unwrap()
            .normalized_fnv1a64 = Some(normalized_fingerprint("fixture\nallocation\n"));
        profile
            .sources
            .get_mut("draw_args")
            .unwrap()
            .normalized_fnv1a64 = Some(normalized_fingerprint(args));
        profile
    };
    assert_eq!(
        GaugeReconstructor::load_profile(&bios, &dcs, make_profile())
            .unwrap()
            .source_checks(),
        (true, true)
    );
    let loaded = GaugeReconstructor::load_profile(&bios, &dcs, make_profile()).unwrap();
    assert_eq!(
        loaded.observed_fingerprints["bios_memory_allocation"],
        format!(
            "fnv1a64:{:016x}",
            normalized_fingerprint("fixture\nallocation\n")
        )
    );
    std::fs::write(&allocation, "changed allocation overflow behavior").unwrap();
    assert_eq!(
        GaugeReconstructor::load_profile(&bios, &dcs, make_profile())
            .unwrap()
            .source_checks(),
        (false, true)
    );
    std::fs::remove_file(&allocation).unwrap();
    assert!(matches!(
        GaugeReconstructor::load_profile(&bios, &dcs, make_profile()),
        Err(ReconstructionError::Io { .. })
    ));
    std::fs::write(&allocation, "fixture\nallocation\n").unwrap();
    let mut missing_pin = make_profile();
    missing_pin.sources.remove("bios_memory_allocation");
    assert_eq!(
        GaugeReconstructor::load_profile(&bios, &dcs, missing_pin)
            .unwrap()
            .source_checks(),
        (false, true)
    );
    let asset = dcs.join("asset.bin");
    std::fs::write(&asset, b"synthetic asset").unwrap();
    let with_asset = || {
        let mut profile = make_profile();
        profile.sources.insert(
            "test_asset".into(),
            SourceEvidence {
                normalized_fnv1a64: None,
                dcs_relative_path: Some("asset.bin".into()),
                binary_fnv1a64: Some(normalized_fingerprint("synthetic asset")),
            },
        );
        profile
            .channels
            .get_mut("PLT_ENGINE_RPM_L")
            .unwrap()
            .required_sources = vec!["test_asset".into()];
        profile
    };
    assert_eq!(
        GaugeReconstructor::load_profile(&bios, &dcs, with_asset())
            .unwrap()
            .source_checks(),
        (true, true)
    );
    std::fs::write(&asset, b"changed asset").unwrap();
    let changed = GaugeReconstructor::load_profile(&bios, &dcs, with_asset()).unwrap();
    assert_eq!(changed.source_checks(), (true, true));
    assert!(!changed.source_matches["test_asset"]);
    assert_eq!(
        changed.failed_source(&changed.profile.channels["PLT_ENGINE_RPM_L"]),
        Some("test_asset")
    );
    assert_eq!(
        changed.failed_source(&changed.profile.channels["PLT_ENGINE_FF_L"]),
        None
    );
    let mut missing_asset = with_asset();
    missing_asset
        .sources
        .get_mut("test_asset")
        .unwrap()
        .dcs_relative_path = Some("absent.bin".into());
    let missing = GaugeReconstructor::load_profile(&bios, &dcs, missing_asset).unwrap();
    assert_eq!(missing.source_checks(), (true, true));
    assert!(!missing.source_matches["test_asset"]);
    assert_eq!(
        missing.observed_fingerprints["test_asset"],
        "unavailable:NotFound"
    );
    std::fs::write(&module, "changed getter").unwrap();
    assert_eq!(
        GaugeReconstructor::load_profile(&bios, &dcs, make_profile())
            .unwrap()
            .source_checks(),
        (false, true)
    );
    std::fs::write(&draw_args, args.replace("6024", "9999")).unwrap();
    assert_eq!(
        GaugeReconstructor::load_profile(&bios, &dcs, make_profile())
            .unwrap()
            .source_checks(),
        (false, false)
    );
    std::fs::write(&draw_args, args).unwrap();
    std::fs::write(dcs.join("autoupdate.cfg"), r#"{"version":"future"}"#).unwrap();
    assert!(
        !GaugeReconstructor::load_profile(&bios, &dcs, make_profile())
            .unwrap()
            .source_checks()
            .1
    );
}

#[test]
fn instrument_asset_failures_are_local_and_dependencies_cannot_bypass_them() {
    let (mut model, mut parser) = fixture();
    for (id, raw) in [
        ("PLT_ENGINE_RPM_L", 40682),
        ("PLT_ENGINE_FF_L", 26649),
        ("PLT_ALTIMETER_NEEDLE", 32768),
        ("PLT_LIQU_OXY_NEEDLE", 32768),
        ("PLT_LIQU_OXY_FLAG", 65535),
    ] {
        write_raw(&model, &mut parser, id, raw);
    }
    model.source_matches.insert("eig_rpm_texture".into(), false);
    let outputs = model.observe(&parser);
    let rpm = outputs
        .iter()
        .find(|o| o.identifier == "PLT_ENGINE_RPM_L")
        .unwrap();
    assert!(rpm.reading.is_none() && rpm.raw.is_some());
    assert!(rpm.reason.contains("eig_rpm_texture"));
    for id in [
        "PLT_ENGINE_FF_L",
        "PLT_ALTIMETER_NEEDLE",
        "PLT_LIQU_OXY_NEEDLE",
    ] {
        assert!(
            outputs
                .iter()
                .find(|o| o.identifier == id)
                .unwrap()
                .reading
                .is_some(),
            "unrelated {id}"
        );
    }
    // The quantity scale's sources still match; only its flag's source fails.
    model
        .source_matches
        .insert("indication_asset_1".into(), false);
    assert_eq!(model.dependent_raw(&parser, "PLT_LIQU_OXY_FLAG"), None);
    let lox = model
        .observe(&parser)
        .into_iter()
        .find(|o| o.identifier == "PLT_LIQU_OXY_NEEDLE")
        .unwrap();
    assert!(lox.reading.is_none());
    // Shared identity/exporter failures still withdraw all interpretations.
    model.aircraft_matches = false;
    assert!(model
        .observe(&parser)
        .iter()
        .all(|o| o.reading.is_none() && o.categorical_state.is_none()));
    model.aircraft_matches = true;
    model.exporter_matches = false;
    assert!(model
        .observe(&parser)
        .iter()
        .all(|o| o.reading.is_none() && o.categorical_state.is_none()));
}

#[test]
fn changed_catalog_and_additional_outputs_do_not_inherit_conversion() {
    let (mut model, mut parser) = fixture();
    let id = "PLT_FUEL_BINGO_DISP";
    write_raw(&model, &mut parser, id, 6400);
    model.outputs.get_mut(id).unwrap()[0]["suffix"] = json!("CHANGED");
    let extra = json!({"address":100,"type":"string","max_length":3,"suffix":"TEXT"});
    model.outputs.get_mut(id).unwrap().push(extra);
    packet(&mut parser, 100, b"42\0");
    let values: Vec<_> = model
        .observe(&parser)
        .into_iter()
        .filter(|v| v.identifier == id)
        .collect();
    assert_eq!(values.len(), 2);
    assert_eq!(values[0].output_index, 0);
    assert_eq!(values[0].raw, Some(json!(6400)));
    assert_eq!(values[1].raw, Some(json!("42")));
    assert_eq!(values[1].output_index, 1);
    assert!(values.iter().all(|v| v.reading.is_none()));
}

fn reading(model: &GaugeReconstructor, parser: &DcsBiosParser, id: &str) -> Option<f64> {
    model
        .observe(parser)
        .into_iter()
        .find(|v| v.identifier == id)
        .unwrap()
        .reading
}

#[test]
fn reviewed_scales_preserve_signed_piecewise_and_cyclic_domains() {
    let (model, mut parser) = fixture();
    for (id, raw, expected, tolerance) in [
        ("PLT_HYD_PRESS_COMB", 65535, 4000.0, 1e-9),
        ("PLT_FUEL_AFT_L", 32768, 3500.0, 0.1),
        ("PLT_ACCEL_METER_NEEDLE", 0, -5.0, 1e-9),
        ("PLT_ACCEL_METER_NEEDLE2", 65535, 10.0, 1e-9),
        ("PLT_CLOCK_H", 65535, 0.0, 1e-9),
        ("PLT_COMP_RING", 16384, 90.0, 0.01),
        ("PLT_VSI_NEEDLE", 0, -6000.0, 1e-9),
        ("PLT_VSI_NEEDLE", 65535, 6000.0, 1e-9),
    ] {
        write_raw(&model, &mut parser, id, raw);
        assert!(
            (reading(&model, &parser, id).unwrap() - expected).abs() <= tolerance,
            "{id}"
        );
    }
    write_raw(&model, &mut parser, "PLT_SWEEP_POS", 65535);
    assert_eq!(reading(&model, &parser, "PLT_SWEEP_POS"), None);
    write_raw(&model, &mut parser, "PLT_SWEEP_FLAG_OFF", 0);
    assert_eq!(reading(&model, &parser, "PLT_SWEEP_POS"), Some(20.0));
}

#[test]
fn failure_test_and_dependency_drift_gate_indications() {
    let (mut model, mut parser) = fixture();
    write_raw(&model, &mut parser, "PLT_AOA_UNITS", 32768);
    assert_eq!(reading(&model, &parser, "PLT_AOA_UNITS"), None);
    for flag in [65535, 32768] {
        write_raw(&model, &mut parser, "PLT_AOA_UNITS_OFF", flag);
        assert_eq!(reading(&model, &parser, "PLT_AOA_UNITS"), None);
    }
    write_raw(&model, &mut parser, "PLT_AOA_UNITS_OFF", 0);
    assert!((reading(&model, &parser, "PLT_AOA_UNITS").unwrap() - 15.0).abs() < 0.001);
    model.outputs.get_mut("PLT_AOA_UNITS_OFF").unwrap()[0]["suffix"] = json!("changed");
    assert_eq!(reading(&model, &parser, "PLT_AOA_UNITS"), None);

    write_raw(&model, &mut parser, "PLT_RADARALTI_NEEDLE", 65535);
    write_raw(&model, &mut parser, "PLT_RADARALTI_FLAG", 0);
    assert_eq!(reading(&model, &parser, "PLT_RADARALTI_NEEDLE"), None);
    write_raw(&model, &mut parser, "PLT_RADAR_ALT_TEST_LIGHT", 0);
    assert_eq!(reading(&model, &parser, "PLT_RADARALTI_NEEDLE"), Some(0.0));
    write_raw(&model, &mut parser, "PLT_RADARALTI_NEEDLE", 0);
    assert_eq!(reading(&model, &parser, "PLT_RADARALTI_NEEDLE"), None);
    write_raw(&model, &mut parser, "PLT_RADARALTI_NEEDLE", 65535);
    let spec = &model.outputs["PLT_RADAR_ALT_TEST_LIGHT"][0];
    let bit = (1u16 << spec["shift_by"].as_u64().unwrap()).to_le_bytes();
    packet(&mut parser, spec["address"].as_u64().unwrap() as u16, &bit);
    assert_eq!(reading(&model, &parser, "PLT_RADARALTI_NEEDLE"), None);
}

#[test]
fn card_and_pointer_are_coupled_without_claiming_reception_validity() {
    let (mut model, mut parser) = fixture();
    write_raw(&model, &mut parser, "PLT_COMP_NEEDLE_TACAN", 0);
    assert_eq!(reading(&model, &parser, "PLT_COMP_NEEDLE_TACAN"), None);
    write_raw(&model, &mut parser, "PLT_COMP_RING", 32768);
    assert!(reading(&model, &parser, "PLT_COMP_NEEDLE_TACAN").unwrap() < 0.01);
    model.outputs.get_mut("PLT_COMP_RING").unwrap()[0]["mask"] = json!(255);
    assert_eq!(reading(&model, &parser, "PLT_COMP_NEEDLE_TACAN"), None);
    model.aircraft_matches = false;
    assert!(model.observe(&parser).iter().all(|v| v.reading.is_none()));
}

#[test]
fn curve_profiles_reject_bad_knots_and_never_extrapolate() {
    let mut profile: Profile = serde_json::from_str(PROFILE).unwrap();
    profile.validate().unwrap();
    profile
        .channels
        .get_mut("PLT_HYD_PRESS_COMB")
        .unwrap()
        .curve
        .as_mut()
        .unwrap()
        .points = vec![[0.0, 0.0], [0.0, 4000.0]];
    assert!(profile.validate().is_err());
    assert_eq!(interpolate(&[[0.2, 5000.0], [1.0, 0.0]], 0.0), None);
    assert_eq!(interpolate(&[[0.2, 5000.0], [1.0, 0.0]], f64::NAN), None);
    assert_eq!(interpolate(&[[0.0, 68.0], [1.0, 20.0]], 0.5), Some(44.0));
    let mut profile: Profile = serde_json::from_str(PROFILE).unwrap();
    profile
        .channels
        .get_mut("PLT_HYD_PRESS_COMB")
        .unwrap()
        .method = "invented".into();
    assert!(profile.validate().is_err());
}
