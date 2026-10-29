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
