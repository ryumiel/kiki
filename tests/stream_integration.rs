use naval_aviation_core::api::{ReplayPlan, StreamBroadcaster, StreamFrame};
use naval_aviation_core::context::FlightPhase;
use naval_aviation_core::dcs_bios::F14Telemetry;
use naval_aviation_core::world_model::WorldModel;
use naval_aviation_core::vaicom::chunks::{Chunk1Payload, Chunk2Payload, RadioInfo};
use naval_aviation_core::vaicom::VaicomState;

#[tokio::test]
async fn test_world_model_revision_increments_on_telemetry() {
    let mut model = WorldModel::default();
    assert_eq!(model.revision, 0);

    let telemetry = F14Telemetry {
        airspeed_normalized: Some(300.0 / 850.0),
        altitude_ft: Some(12_000.0),
        ..Default::default()
    };

    model.update_from_telemetry(&telemetry);
    assert_eq!(model.revision, 1);
    assert_eq!(model.snapshot_v2.phase, FlightPhase::Enroute);

    model.update_from_telemetry(&F14Telemetry::default());
    assert_eq!(model.revision, 2);
}

#[tokio::test]
async fn test_world_model_vaicom_integration() {
    let mut model = WorldModel::default();

    let state = VaicomState {
        chunk1: Some(Chunk1Payload {
            theatre: Some("Caucasus".to_string()),
            ..Default::default()
        }),
        chunk2: Some(Chunk2Payload {
            radios: Some(vec![RadioInfo {
                name: "UHF".to_string(),
                freq: 251_000_000.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                on: Some(true),
                intercom: Some(false),
                deviceid: Some(1),
                isavailable: Some(true),
                am: Some(true),
                fm: Some(false),
            }]),
            ..Default::default()
        }),
        ..Default::default()
    };

    model.update_from_vaicom_state(&state);

    assert!(model.comms.is_some());
    let comms = model.comms.as_ref().unwrap();
    assert_eq!(comms.mission.theatre.as_deref(), Some("Caucasus"));
    assert_eq!(comms.radios.len(), 1);
    assert_eq!(comms.radios[0].name, "UHF");
    assert_eq!(comms.radios[0].frequency_mhz, 251.0);
    assert_eq!(model.revision, 1);
}

#[tokio::test]
async fn test_stream_broadcaster_monotonic_seq() {
    let broadcaster = StreamBroadcaster::new();
    let model = WorldModel::default();

    // Use emit_event as it always broadcasts
    broadcaster.emit_event("test", serde_json::json!({}), &model);
    broadcaster.emit_event("test", serde_json::json!({}), &model);

    let mut rx = broadcaster.subscribe();

    broadcaster.emit_event("test", serde_json::json!({}), &model);

    let frame1: StreamFrame = rx.recv().await.expect("should have frame");
    assert_eq!(frame1.seq, 2);

    broadcaster.emit_event("test", serde_json::json!({}), &model);
    let frame2: StreamFrame = rx.recv().await.expect("should have frame");
    assert_eq!(frame2.seq, 3);
}

#[tokio::test]
async fn test_stream_broadcaster_ring_buffer_replay() {
    let broadcaster = StreamBroadcaster::new();
    let model = WorldModel::default();

    // Emit 5 frames: seq 0, 1, 2, 3, 4
    for _ in 0..5 {
        broadcaster.emit_event("test", serde_json::json!({}), &model);
    }

    // Replay since future seq (should get 0 frames)
    let plan = broadcaster.replay_since(Some(10));
    if let ReplayPlan::Replay(frames) = plan {
        assert!(frames.is_empty());
    } else {
        panic!("expected Replay plan, got {:?}", plan);
    }
}
