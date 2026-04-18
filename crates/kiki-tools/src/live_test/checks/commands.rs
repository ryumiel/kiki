//! Command send and event receive checks for VAICOM live testing.
//!
//! This module implements `CommandCheck` which:
//! 1. Sends VAICOM commands via `VaicomClient`
//! 2. Listens on events port (44111) for responses
//! 3. Waits for matching events within a timeout
//! 4. Records evidence (sent command, received events)

use crate::live_test::expectations::CommandTest;
use crate::live_test::results::CheckResult;
use crate::vaicom::client::VaicomClient;
use crate::vaicom::intents::INTENT_TO_VAICOM;
use crate::vaicom::protocol::RadioEvent;
use crate::vaicom::VAICOM_EVENTS_PORT;
use crate::LiveTestError;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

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
}

impl CommandCheck {
    /// Create a new CommandCheck with default configuration
    pub fn new() -> Self {
        Self {
            config: CommandCheckConfig::default(),
        }
    }

    /// Create a new CommandCheck with custom configuration
    pub fn with_config(config: CommandCheckConfig) -> Self {
        Self { config }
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
        let name = format!("Command: {}", test.name);

        // Validate intent exists
        let mapping = INTENT_TO_VAICOM
            .iter()
            .find(|(id, _, _)| *id == test.intent);

        let (_, dcsid, wmsg_id) = match mapping {
            Some(m) => m,
            None => {
                return CheckResult {
                    name,
                    success: false,
                    message: Some(format!("Unknown intent: {}", test.intent)),
                };
            }
        };

        // If dry-run, just validate the setup
        if self.config.dry_run {
            return CheckResult {
                name,
                success: true,
                message: Some(format!(
                    "Dry-run: Would send command {} (wmsg_id={}) to {:?}",
                    dcsid, wmsg_id, test.recipient
                )),
            };
        }

        // Create client and send command
        let client = match VaicomClient::new().await {
            Ok(c) => c,
            Err(e) => {
                return CheckResult {
                    name,
                    success: false,
                    message: Some(format!("Failed to create VAICOM client: {}", e)),
                };
            }
        };

        // Determine recipient category from intent
        let reccat = Self::intent_to_reccat(&test.intent);

        // Send command
        let send_result = client
            .send_aicomms(
                *wmsg_id,
                dcsid.to_string(),
                reccat.to_string(),
                0, // selectunit - default
                test.recipient.clone().unwrap_or_default(),
                true, // insert
                vec![],
            )
            .await;

        if let Err(e) = send_result {
            return CheckResult {
                name,
                success: false,
                message: Some(format!("Failed to send command: {}", e)),
            };
        }

        // Now wait for event response
        let event_result = self.wait_for_event(&test.recipient);

        match event_result {
            Ok(events) => {
                let event_texts: Vec<String> = events.iter().map(|e| e.text.clone()).collect();

                // Check if test expected "Executed" or "Blocked"
                let expected_executed = test.expected_result == "Executed";

                // For "Executed", we expect to receive events
                // For "Blocked", we might not receive events or expect specific behavior
                let success = if expected_executed {
                    !events.is_empty()
                } else {
                    // For blocked, success means we got the expected reason or no response
                    events.is_empty()
                        || test
                            .expected_reason
                            .as_ref()
                            .is_some_and(|reason| event_texts.iter().any(|t| t.contains(reason)))
                };

                let message = if events.is_empty() {
                    Some(format!(
                        "Command sent (wmsg_id={}). No events received within timeout.",
                        wmsg_id
                    ))
                } else {
                    Some(format!(
                        "Command sent (wmsg_id={}). Received {} event(s): {:?}",
                        wmsg_id,
                        events.len(),
                        event_texts
                    ))
                };

                CheckResult {
                    name,
                    success,
                    message,
                }
            }
            Err(e) => CheckResult {
                name,
                success: false,
                message: Some(format!("Error waiting for events: {}", e)),
            },
        }
    }

    /// Wait for events on the events port
    fn wait_for_event(&self, recipient: &Option<String>) -> Result<Vec<RadioEvent>, LiveTestError> {
        let addr = format!("0.0.0.0:{}", self.config.events_port);
        let socket =
            UdpSocket::bind(&addr).map_err(|e| LiveTestError::udp_bind(addr.clone(), e))?;

        socket
            .set_read_timeout(Some(Duration::from_millis(100)))
            .map_err(|e| LiveTestError::udp_config(addr.clone(), e))?;

        let mut events = Vec::new();
        let mut buf = [0u8; 65535];
        let start = Instant::now();

        while start.elapsed() < self.config.response_timeout {
            match socket.recv_from(&mut buf) {
                Ok((len, _)) => {
                    if let Ok(event) = serde_json::from_slice::<RadioEvent>(&buf[..len]) {
                        // Check if event matches recipient (if specified)
                        let matches = if let Some(ref recip) = recipient {
                            // Match by text containing callsign pattern
                            event.text.to_lowercase().contains(&recip.to_lowercase()) || event.domsg
                        } else {
                            // No recipient filter, accept all events
                            event.domsg
                        };

                        if matches {
                            events.push(event);
                            // Found at least one matching event, but continue collecting
                            // for a short additional time to capture follow-up events
                            if !events.is_empty() {
                                // Wait a bit more for additional events
                                let additional_wait = Duration::from_millis(500);
                                let collect_until = Instant::now() + additional_wait;
                                while Instant::now() < collect_until {
                                    if let Ok((len, _)) = socket.recv_from(&mut buf) {
                                        if let Ok(ev) =
                                            serde_json::from_slice::<RadioEvent>(&buf[..len])
                                        {
                                            if ev.domsg {
                                                events.push(ev);
                                            }
                                        }
                                    }
                                }
                                break;
                            }
                        }
                    }
                }
                Err(ref e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::TimedOut =>
                {
                    // Continue waiting
                    continue;
                }
                Err(e) => {
                    return Err(LiveTestError::udp_receive(addr.clone(), e));
                }
            }
        }

        Ok(events)
    }

    pub fn intent_to_reccat(intent: &str) -> &'static str {
        use kiki_core::intents::IntentCatalog;

        match IntentCatalog::load_default() {
            Ok(catalog) => catalog
                .find_by_id(intent)
                .and_then(|entry| entry.routing_category)
                .map(|rc| rc.vaicom_reccat())
                .unwrap_or("Other"),
            Err(_) => "Other",
        }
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

    struct EnvVarGuard {
        key: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let previous = std::env::var_os(key);
            // SAFETY: The only tests that use this guard are
            // `#[serial_test::serial]`, so no other test in this crate
            // can mutate the env concurrently.
            unsafe { std::env::set_var(key, value) };
            Self { key, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            // SAFETY: same invariant as `EnvVarGuard::set`.
            match &self.previous {
                Some(value) => unsafe { std::env::set_var(self.key, value) },
                None => unsafe { std::env::remove_var(self.key) },
            }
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
