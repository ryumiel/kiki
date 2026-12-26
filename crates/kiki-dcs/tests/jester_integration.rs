//! Check the catalog mappings and capture wheel commands on a private UDP port.

use kiki_core::aircraft::AircraftCommands;
use kiki_dcs::vaicom::{execute_jester_command, VaicomClient};
use serde_json::json;
use std::time::Duration;
use tokio::net::UdpSocket;

#[tokio::test]
async fn jester_wheel_sends_open_then_catalog_options() {
    let capture = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let client = VaicomClient::with_target(capture.local_addr().unwrap())
        .await
        .unwrap();
    let catalog = AircraftCommands::load_f14();
    for (id, commands) in [
        ("JESTER.RADAR_MODE_AUTO", vec![3550, 3552, 3555, 3551]),
        ("JESTER.WEAPON_PHOENIX", vec![3550, 3552, 3551]),
        ("JESTER.NAV_WPT_NEXT", vec![3550, 3553, 3552, 3551]),
    ] {
        let entry = catalog.lookup_by_intent_id(id).unwrap();
        assert!(entry.verified);
        assert_eq!(entry.command_type, "menu");
        execute_jester_command(&client, entry.sequence.clone().unwrap())
            .await
            .unwrap();

        let mut buf = [0; 2048];
        let len = tokio::time::timeout(Duration::from_secs(2), capture.recv(&mut buf))
            .await
            .unwrap()
            .unwrap();
        let wire: serde_json::Value = serde_json::from_slice(&buf[..len]).unwrap();
        let actions: Vec<_> = commands
            .into_iter()
            .map(|command| json!({"device": 62, "command": command, "value": 1.0}))
            .collect();
        assert_eq!(
            wire,
            json!({
                "type": "mission.player.devicecontrol",
                "client": "KIKI",
                "extsequence": actions,
                "devsequence": [],
            }),
            "{id}"
        );
    }
}

#[test]
fn jester_direct_mappings_have_no_wheel_sequence() {
    let catalog = AircraftCommands::load_f14();
    for (id, command, value) in [
        ("JESTER.RADAR_TWS", 3589, 1.0),
        ("JESTER.RADAR_RWS", 3590, 1.0),
        ("JESTER.RADAR_BREAK_LOCK", 3577, 1.0),
        ("JESTER.SILENCE", 3564, -1.0),
        ("JESTER.UNSILENCE", 3564, 0.0),
    ] {
        let entry = catalog.lookup_by_intent_id(id).unwrap();
        assert!(entry.verified);
        assert_eq!(entry.command_type, "direct");
        assert_eq!(entry.device_id, Some(62));
        assert_eq!(entry.command_id, Some(command));
        assert_eq!(entry.value, Some(value));
        assert!(entry.sequence.is_none());
    }
}
