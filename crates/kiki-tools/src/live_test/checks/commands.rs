//! Command send and event receive checks for VAICOM live testing.
//!
//! A matching outgoing radio event is diagnostic evidence only.

use crate::live_test::expectations::CommandTest;
use crate::live_test::results::CheckResult;
use crate::vaicom::client::VaicomClient;
use crate::vaicom::intents::{
    command_insert_and_parameters, find_vaicom_mapping, INTENT_TO_VAICOM,
};
use crate::vaicom::protocol::RadioEvent;
use crate::vaicom::{VaicomState, VAICOM_EVENTS_PORT};
use kiki_core::intents::{catalog::RoutingCategory, IntentCatalog};
use kiki_dcs::vaicom::RecipientRegistry;
use serde_json::Value;
use std::time::Duration;
use tokio::net::UdpSocket;

/// Configuration for command checks
pub struct CommandCheckConfig {
    /// Port to listen for VAICOM events
    pub events_port: u16,
    /// Timeout for waiting for events after sending a command
    pub response_timeout: Duration,
    /// If true, don't actually send commands (validate setup only)
    pub dry_run: bool,
}

impl Default for CommandCheckConfig {
    fn default() -> Self {
        Self {
            events_port: VAICOM_EVENTS_PORT,
            response_timeout: Duration::from_secs(10),
            dry_run: false,
        }
    }
}

/// Performs command send and event receive checks
pub struct CommandCheck {
    config: CommandCheckConfig,
    recipients: RecipientRegistry,
    player: Option<String>,
    #[cfg(test)]
    target: Option<std::net::SocketAddr>,
}

impl CommandCheck {
    /// Create a new CommandCheck with default configuration
    pub fn new() -> Self {
        Self::with_config(CommandCheckConfig::default())
    }

    /// Create a new CommandCheck with custom configuration
    pub fn with_config(config: CommandCheckConfig) -> Self {
        Self {
            config,
            recipients: RecipientRegistry::default(),
            player: None,
            #[cfg(test)]
            target: None,
        }
    }

    pub fn with_state(mut self, state: Option<&VaicomState>) -> Self {
        self.recipients = state.map(RecipientRegistry::from_state).unwrap_or_default();
        self.player = state
            .and_then(VaicomState::player_callsign)
            .map(str::to_owned);
        self
    }

    /// Run all command tests from expectations
    ///
    /// Returns a vector of CheckResults, one for each command test.
    pub async fn run_all(&self, command_tests: &[CommandTest]) -> Vec<CheckResult> {
        let mut results = Vec::new();

        for test in command_tests {
            let result = self.run_single(test).await;
            results.push(result);
        }

        results
    }

    /// Run a single command test
    pub async fn run_single(&self, test: &CommandTest) -> CheckResult {
        let result = self.check(test).await;
        CheckResult {
            name: format!("Command: {}", test.name),
            success: result.is_ok(),
            message: Some(result.unwrap_or_else(|message| message)),
        }
    }

    async fn check(&self, test: &CommandTest) -> Result<String, String> {
        let (_, dcsid, wmsg_id) = find_vaicom_mapping(&test.intent)
            .map_err(|_| format!("Unknown intent: {}", test.intent))?;
        if self.config.dry_run {
            return Ok(format!(
                "Dry-run: {dcsid} (wmsg_id={wmsg_id}) to {:?}",
                test.recipient
            ));
        }

        let reason = match test.expected_result.as_str() {
            "Executed" => None,
            "Blocked" => Some(
                test.expected_reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or("Insufficient evidence: Blocked requires an expected reason")?,
            ),
            other => return Err(format!("Unknown expected result: {other}")),
        };
        let category = Self::category(&test.intent)
            .ok_or_else(|| format!("Missing routing category for {}", test.intent))?;
        let reccat = category.vaicom_reccat();
        let name = test.recipient.as_deref().unwrap_or_default().trim();
        let player = self.player.as_deref().unwrap_or_default().trim();
        if name.eq_ignore_ascii_case(player)
            || [name, player]
                .iter()
                .any(|s| s.is_empty() || s.eq_ignore_ascii_case("unknown") || s.contains(','))
        {
            return Err(
                "Insufficient evidence: distinct recipient and player callsigns required".into(),
            );
        }
        let mut matches = self
            .recipients
            .find_by_category(reccat)
            .into_iter()
            .filter(|r| r.callsign.trim().eq_ignore_ascii_case(name));
        let selectunit = match (matches.next(), matches.next()) {
            (Some(r), None) if r.id != 0 => r.id,
            _ => {
                return Err(format!(
                    "Insufficient evidence: No unique {reccat} recipient with a valid ID: {name:?}"
                ))
            }
        };
        let (insert, parameters) = command_insert_and_parameters(&test.intent, category);
        #[cfg(test)]
        let (client, events_ip) = {
            let target = self.target.expect("fixture endpoint");
            (VaicomClient::with_target(target).await, target.ip())
        };
        #[cfg(not(test))]
        let (client, events_ip) = (VaicomClient::new().await, std::net::Ipv4Addr::UNSPECIFIED);
        let client = client.map_err(|e| format!("Failed to create VAICOM client: {e}"))?;
        let socket = UdpSocket::bind((events_ip, self.config.events_port))
            .await
            .map_err(|e| format!("Failed to bind event listener: {e}"))?;
        #[cfg(test)]
        assert_eq!(
            socket.local_addr().unwrap().ip(),
            std::net::Ipv4Addr::LOCALHOST
        );
        client
            .send_aicomms(
                wmsg_id,
                dcsid.to_string(),
                reccat.to_string(),
                selectunit,
                name.to_owned(),
                insert,
                parameters.clone(),
            )
            .await
            .map_err(|e| format!("Failed to send command: {e}"))?;

        let sent = format!("{dcsid} (wmsg_id={wmsg_id}, selectunit={selectunit})");
        let needs_key = INTENT_TO_VAICOM
            .iter()
            .any(|&(_, key, id)| id == wmsg_id && key != dcsid);
        tokio::time::timeout(self.config.response_timeout, async {
            let mut buf = vec![0; 65535];
            loop {
                let (len, _) = socket
                    .recv_from(&mut buf)
                    .await
                    .map_err(|e| format!("Error waiting for events: {e}"))?;
                let Ok(event) = serde_json::from_slice::<RadioEvent>(&buf[..len]) else {
                    continue;
                };
                // Communicator numbers do not identify units. Accept only the
                // addressed "recipient, player, message" form (NATO tanker calls).
                let mut fields = event.text.splitn(3, ',').map(str::trim);
                let (Some(to), Some(from), Some(body)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    continue;
                };
                if event.domsg
                    && event.eventid == wmsg_id
                    && event
                        .eventkey
                        .as_deref()
                        .map_or(!needs_key, |key| key == dcsid)
                    && to.eq_ignore_ascii_case(name)
                    && from.eq_ignore_ascii_case(player)
                    && !body.is_empty()
                    && parameters_match(dcsid, &parameters, event.parameters.as_ref())
                    && reason.is_none_or(|text| body.contains(text))
                {
                    return Ok(format!(
                        "Observed matching radio event for {sent}; simulator outcome unconfirmed"
                    ));
                }
            }
        })
        .await
        .map_err(|_| {
            format!("Insufficient evidence: sent {sent}, no matching radio event within timeout")
        })?
    }

    fn category(intent: &str) -> Option<RoutingCategory> {
        IntentCatalog::load_default()
            .ok()?
            .find_by_id(intent)?
            .routing_category
    }

    pub fn intent_to_reccat(intent: &str) -> &'static str {
        Self::category(intent)
            .map(|rc| rc.vaicom_reccat())
            .unwrap_or("Other")
    }
}

// The panel exports DCS message fields, not the positional SetParameters arguments.
// DCS Scripts/Speech/common.lua (wingmen and ground) and NATO.lua (CAS check-in).
fn parameters_match(key: &str, args: &[Value], event: Option<&Value>) -> bool {
    if event.is_some_and(|value| !value.is_object()) {
        return false;
    }
    let fields = event.unwrap_or(&Value::Null);
    match (key, args) {
        ("wMsgLeaderMakeRecon", [whom, range]) => {
            fields.get("whom") == Some(whom) && fields.get("range") == Some(range)
        }
        ("wMsgLeaderCheckIn", [duration]) => {
            fields.pointer("/time_on_station/duration") == Some(duration)
        }
        ("wMsgLeaderCheckIn", []) => fields.get("time_on_station").is_none(),
        (_, [on]) if key.starts_with("wMsgLeaderGroundToggle") => fields.get("on") == Some(on),
        // Salute and launch have no opposite variant to distinguish.
        ("wMsgLeaderGroundGestureSalut" | "wMsgLeaderGroundRequestLaunch", [on]) => {
            fields.get("on").is_none_or(|value| value == on)
        }
        _ => args.is_empty(),
    }
}

impl Default for CommandCheck {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kiki_test_util::env::EnvVarGuard;
    use serde_json::json;

    #[test]
    fn radio_fields_distinguish_commands_with_the_same_message_key() {
        let recon = json!({"whom": 5, "range": 1852, "bearing": 1.4});
        let check_in = json!({"time_on_station": {"start": 120, "duration": 300}});
        assert!(!parameters_match(
            "wMsgLeaderCheckIn",
            &[],
            Some(&json!([300]))
        ));
        assert!(!parameters_match("wMsgLeaderCheckIn", &[], Some(&check_in)));
        let power = json!({"on": false});
        for (key, args, fields, other) in [
            (
                "wMsgLeaderMakeRecon",
                vec![5.into(), 1852.into()],
                recon,
                vec![5.into(), 3704.into()],
            ),
            (
                "wMsgLeaderCheckIn",
                vec![300.into()],
                check_in,
                vec![600.into()],
            ),
            (
                "wMsgLeaderGroundToggleElecPower",
                vec![false.into()],
                power,
                vec![true.into()],
            ),
        ] {
            assert!(parameters_match(key, &args, Some(&fields)), "{key}");
            assert!(!parameters_match(key, &other, Some(&fields)), "{key}");
            assert!(!parameters_match(key, &args, None), "{key}");
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn named_command_requires_unique_target_and_bound_listener_before_send() {
        let capture = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = capture.local_addr().unwrap();
        let occupied = UdpSocket::bind((target.ip(), 0)).await.unwrap();
        let events = occupied.local_addr().unwrap();
        assert_eq!(events.ip(), std::net::Ipv4Addr::LOCALHOST);
        let mut check = CommandCheck::with_config(CommandCheckConfig {
            events_port: events.port(),
            response_timeout: Duration::from_millis(250),
            dry_run: false,
        });
        check.target = Some(target);
        let mut test = CommandTest {
            name: "Refuel".into(),
            intent: "COMMS.TANKER_INTENT_TO_REFUEL".into(),
            recipient: Some("Arco1-1".into()),
            expected_result: "Executed".into(),
            expected_reason: None,
        };
        let state = |ids: &[u64]| {
            let tankers: Vec<_> = ids
                .iter()
                .map(|id| json!({"id_": id, "callsign": "Arco1-1"}))
                .collect();
            serde_json::from_value(json!({
                "chunk2": {"playerunitid": 7, "playercallsign": "Colt1-1"},
                "chunk4": {"availablerecipients": {"Tanker": tankers}}
            }))
            .unwrap()
        };
        assert!(check
            .check(&test)
            .await
            .unwrap_err()
            .contains("callsigns required"));
        for ids in [&[][..], &[0], &[41, 42]] {
            check = check.with_state(Some(&state(ids)));
            assert!(check.check(&test).await.unwrap_err().contains("No unique"));
        }
        check = check.with_state(Some(&state(&[42])));
        assert!(check
            .check(&test)
            .await
            .unwrap_err()
            .contains("bind event listener"));
        let mut buf = [0; 2048];
        assert!(
            tokio::time::timeout(Duration::from_millis(50), capture.recv(&mut buf))
                .await
                .is_err()
        );
        drop(occupied);

        let event = |command, text: &str| {
            json!({
                "domsg": true, "eventid": command, "eventkey": "wMsgLeaderIntentToRefuel", "text": text,
                "pMsgSender": {"id_": 701}, "pMsgReceiver": {"id_": 902}
            })
        };
        let addressed = "Arco1-1, Colt1-1, request rejoin";
        let mut missing_key = event(4125, addressed);
        missing_key.as_object_mut().unwrap().remove("eventkey");
        let mut conflicting_key = event(4125, addressed);
        conflicting_key["eventkey"] = json!("wMsgLeaderRefueling");
        for (expected, traffic, passes) in [
            (
                "Executed",
                vec![
                    event(4125, "Arco1-10, Colt1-1, request rejoin"),
                    event(4125, "Colt1-1, Arco1-1, request rejoin"),
                    event(4125, "Arco1-1, Colt1-2, request rejoin"),
                    event(4125, "Arco1-1"),
                    event(4126, addressed),
                    missing_key,
                    conflicting_key,
                ],
                false,
            ),
            ("Executed", vec![event(4125, addressed)], true),
            ("Blocked", vec![], false),
            (
                "Blocked",
                vec![
                    event(4125, "Texaco2-1, Colt1-1, busy"),
                    event(4125, addressed),
                ],
                false,
            ),
            ("Blocked", vec![event(4125, "Arco1-1, Colt1-1, busy")], true),
        ] {
            test.expected_result = expected.into();
            test.expected_reason = (expected == "Blocked").then(|| "busy".into());
            let fixture = async {
                let len = tokio::time::timeout(Duration::from_secs(2), capture.recv(&mut buf))
                    .await
                    .unwrap()
                    .unwrap();
                let packet: serde_json::Value = serde_json::from_slice(&buf[..len]).unwrap();
                assert_eq!(packet["selectunit"], 42);
                assert_eq!(packet["command"], 4125);
                for message in traffic {
                    capture
                        .send_to(message.to_string().as_bytes(), events)
                        .await
                        .unwrap();
                }
            };
            let (result, ()) = tokio::join!(check.run_single(&test), fixture);
            assert_eq!(result.success, passes, "{:?}", result.message);
            assert!(result.message.unwrap().contains(if passes {
                "outcome unconfirmed"
            } else {
                "Insufficient evidence"
            }));
        }
    }

    #[test]
    #[serial_test::serial]
    fn test_intent_to_reccat() {
        let cwd = std::env::current_dir().unwrap();
        let intent_dir = cwd.parent().unwrap().join("contracts").join("intents");
        let _guard = EnvVarGuard::set("INTENT_DEFINITIONS_DIR", intent_dir.to_str().unwrap());

        assert_eq!(
            CommandCheck::intent_to_reccat("COMMS.TANKER_REQUEST_REFUEL"),
            "Tanker"
        );
        assert_eq!(
            CommandCheck::intent_to_reccat("COMMS.AWACS_PICTURE"),
            "AWACS"
        );
        assert_eq!(CommandCheck::intent_to_reccat("COMMS.ATC_INBOUND"), "ATC");
        assert_eq!(
            CommandCheck::intent_to_reccat("COMMS.MARSHAL_CHECKIN"),
            "ATC"
        );
        assert_eq!(CommandCheck::intent_to_reccat("COMMS.BALL_CALL"), "ATC");
        assert_eq!(
            CommandCheck::intent_to_reccat("COMMS.WINGMAN_ATTACK"),
            "Flight"
        );
        assert_eq!(
            CommandCheck::intent_to_reccat("COMMS.GROUND_POWER_ON"),
            "Crew"
        );
        assert_eq!(CommandCheck::intent_to_reccat("COMMS.UNKNOWN"), "Other");
    }

    #[test]
    fn test_config_defaults() {
        let config = CommandCheckConfig::default();
        assert_eq!(config.events_port, 44111);
        assert_eq!(config.response_timeout, Duration::from_secs(10));
        assert!(!config.dry_run);
    }

    #[test]
    fn test_unknown_intent_fails() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let check = CommandCheck::with_config(CommandCheckConfig {
                dry_run: true,
                ..Default::default()
            });

            let test = CommandTest {
                name: "Unknown Intent".to_string(),
                intent: "COMMS.DOES_NOT_EXIST".to_string(),
                recipient: None,
                expected_result: "Executed".to_string(),
                expected_reason: None,
            };

            let result = check.run_single(&test).await;
            assert!(!result.success);
            assert!(result.message.unwrap().contains("Unknown intent"));
        });
    }

    #[test]
    fn test_dry_run_succeeds() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();

        rt.block_on(async {
            let check = CommandCheck::with_config(CommandCheckConfig {
                dry_run: true,
                ..Default::default()
            });

            let test = CommandTest {
                name: "Tanker Request".to_string(),
                intent: "COMMS.TANKER_REQUEST_REFUEL".to_string(),
                recipient: Some("Texaco".to_string()),
                expected_result: "Executed".to_string(),
                expected_reason: None,
            };

            let result = check.run_single(&test).await;
            assert!(result.success);
            assert!(result.message.unwrap().contains("Dry-run"));
        });
    }
}
