use super::*;
use crate::{server::build_unified_state, StreamBroadcaster};
use kiki_core::gauges::GaugeSnapshot;
use kiki_dcs::dcs_bios::{DcsBiosParser, DcsControlCatalog};

fn sample() -> GaugeSnapshot {
    serde_json::from_value(serde_json::json!({"source":null,"unavailable_reason":null,"outputs":[{
        "identifier":"PLT_HYD_PRESS_COMB","component_id":"hyd","output_index":0,"output_spec":{},
        "role":"indication","role_status":"verified","raw":32768,"export_fraction":0.5,
        "draw_argument":0.5,"argument_number":123,"reading":2000.0,"units":"psi","categorical_state":"fixture_state","reading_bracket":[1900,2100],
        "status":"source-derived-renderer-checked","reason":"fixture"
    }]})).unwrap()
}

#[test]
fn reconstructed_cockpit_samples_keep_qualification_but_cannot_cross_a_player_fence() {
    let mut world = WorldModel {
        producer_context_enabled: true,
        ..Default::default()
    };
    world.context.active("E1", Some("pilot"));
    let pilot = world.context.lifecycle.binding();
    assert!(world.update_from_bound_reconstructed_telemetry(&pilot, &HashMap::new(), sample()));
    assert_eq!(
        world.snapshot_for_publication().gauges.outputs[0].reading,
        Some(2000.0)
    );
    world.context.player_changed(Some("rio"));
    world.withdraw_context(false);
    assert!(!world.update_from_bound_reconstructed_telemetry(&pilot, &HashMap::new(), sample()));
    assert!(world.snapshot_for_publication().gauges.outputs.is_empty());
    // Legacy compatibility callbacks cannot repopulate the cleared current view.
    world.update_from_reconstructed_telemetry(&HashMap::new(), sample());
    assert!(world.snapshot_for_publication().gauges.outputs.is_empty());
    let rio = world.context.lifecycle.binding();
    assert!(world.update_from_bound_reconstructed_telemetry(&rio, &HashMap::new(), sample()));
    assert_eq!(
        world.snapshot_for_publication().gauges.outputs[0].reading,
        Some(2000.0)
    );
    assert_eq!(
        world.snapshot_for_publication().gauges.outputs[0].status,
        "source-derived-renderer-checked"
    );
}

#[tokio::test]
async fn silent_stream_withdraws_readings_on_http_sse_and_cached_world() {
    let mut world = WorldModel::default();
    world.update_from_reconstructed_telemetry(&HashMap::new(), sample());
    assert_eq!(
        build_unified_state(&world, false, None)["gauges"]["outputs"][0]["reading"],
        2000.0
    );
    world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at =
        Some(Instant::now() - Duration::from_secs(3));
    let http = build_unified_state(&world, false, None);
    assert!(http["gauges"]["outputs"][0]["reading"].is_null());
    assert_eq!(http["gauges"]["outputs"][0]["raw"], 32768);
    assert!(http["gauges"]["outputs"][0]["categorical_state"].is_null());
    assert!(http["gauges"]["outputs"][0]["reading_bracket"].is_null());
    let stream = StreamBroadcaster::new(
        Box::new(DcsBiosParser::new()),
        "F-14B".into(),
        Box::new(DcsControlCatalog::new(HashMap::new())),
    );
    let mut receiver = stream.subscribe();
    stream.emit_telemetry(&world);
    let frame = receiver.recv().await.unwrap();
    assert!(frame.payload["gauges"]["outputs"][0]["reading"].is_null());
    assert!(world.expire_gauges());
    assert!(world.snapshot_v2.gauges.outputs[0].reading.is_none());
    assert!(!world.expire_gauges());
    world.update_from_reconstructed_telemetry(&HashMap::new(), sample());
    assert_eq!(
        world.snapshot_for_publication().gauges.outputs[0].reading,
        Some(2000.0)
    );
    world.update_from_telemetry(&HashMap::new());
    assert!(world.snapshot_for_publication().gauges.outputs[0]
        .reading
        .is_none());
}

fn flap_sample(category: &str) -> GaugeSnapshot {
    let mut gauges = sample();
    gauges.source = Some(serde_json::from_value(serde_json::json!({
        "profile_fingerprint":"fixture", "expected_aircraft":"F-14B", "expected_dcs_version":"fixture",
        "expected_sources":{}, "observed_fingerprints":{}, "exporter_matches":true, "aircraft_matches":true
    })).unwrap());
    let output = &mut gauges.outputs[0];
    output.identifier = "PLT_FLAPS_IND".into();
    output.status = "source-derived-categorical".into();
    output.categorical_state = Some(category.into());
    output.raw = Some(serde_json::json!(if category == "DN_indication" {
        65535
    } else if category == "UP_indication" {
        0
    } else {
        32767
    }));
    output.export_fraction = None;
    output.draw_argument = None;
    output.argument_number = None;
    output.units = None;
    output.reading = None;
    output.reading_bracket = None;
    gauges
}

fn airborne_world() -> WorldModel {
    let mut world = WorldModel::default();
    world.update_from_lua(&LuaSnapshot {
        ias_kts: Some(180.0),
        altitude_ft: Some(5000.0),
        ..Default::default()
    });
    world
}

#[test]
fn flap_phase_uses_current_batch_and_withdraws_on_legacy_update() {
    use kiki_core::context::FlightPhase;
    let mut world = airborne_world();
    for category in [
        "DN_indication",
        "UP_indication",
        "DN_indication",
        "intermediate_indication",
    ] {
        world.update_from_reconstructed_telemetry(&HashMap::new(), flap_sample(category));
        let expected = if category == "DN_indication" {
            FlightPhase::Approach
        } else {
            FlightPhase::Enroute
        };
        assert_eq!(world.snapshot_v2.derived.phase, expected, "{category}");
    }
    world.update_from_reconstructed_telemetry(&HashMap::new(), flap_sample("DN_indication"));
    let mut invalid = flap_sample("DN_indication");
    invalid.invalidate("Flap input is stale");
    let raw = HashMap::from([("PLT_FLAPS_IND".into(), ControlValue::Integer(65535))]);
    world.update_from_reconstructed_telemetry(&raw, invalid);
    assert_eq!(world.snapshot_v2.derived.phase, FlightPhase::Enroute);
    world.update_from_reconstructed_telemetry(&HashMap::new(), flap_sample("DN_indication"));
    world.update_from_telemetry(&HashMap::new());
    assert_eq!(world.snapshot_v2.derived.phase, FlightPhase::Enroute);
}

#[test]
fn expired_flaps_withdraw_phase_on_publication_lua_and_timeout() {
    use kiki_core::context::FlightPhase;
    let mut world = airborne_world();
    world.update_from_reconstructed_telemetry(&HashMap::new(), flap_sample("DN_indication"));
    assert_eq!(world.snapshot_v2.derived.phase, FlightPhase::Approach);
    world.sources.get_mut(SOURCE_DCS_BIOS).unwrap().last_seen_at =
        Some(Instant::now() - Duration::from_secs(3));
    assert_eq!(
        world.snapshot_for_publication().derived.phase,
        FlightPhase::Enroute
    );
    assert_eq!(
        world.snapshot_v2.derived.phase,
        FlightPhase::Approach,
        "publication leaves cached state intact"
    );
    let mut timeout = world.clone();
    assert!(timeout.expire_gauges());
    assert_eq!(timeout.snapshot_v2.derived.phase, FlightPhase::Enroute);
    world.update_from_lua(&LuaSnapshot {
        ias_kts: Some(190.0),
        ..Default::default()
    });
    assert_eq!(world.snapshot_v2.derived.phase, FlightPhase::Enroute);
    assert!(world.snapshot_v2.gauges.outputs[0]
        .categorical_state
        .is_none());
}

#[test]
fn publication_without_flap_batch_preserves_existing_derived_state() {
    let world = WorldModel::default();
    assert_eq!(
        world.snapshot_for_publication().derived,
        world.snapshot_v2.derived
    );
}
