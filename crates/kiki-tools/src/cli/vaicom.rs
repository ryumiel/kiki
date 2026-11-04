use clap::Subcommand;
use kiki_core::frequency::normalize_freq_to_mhz;
use kiki_core::intents::catalog::IntentCatalog;
use kiki_dcs::vaicom::chunks::Recipient;
use kiki_dcs::vaicom::intents::INTENT_TO_VAICOM;
use kiki_dcs::vaicom::protocol::StateChunk;
use kiki_dcs::vaicom::recipients::RecipientRegistry;
use kiki_dcs::vaicom::state::{StateBuffer, VaicomState};
use kiki_dcs::vaicom::{send_intent_direct, CommResult, VaicomClient, VAICOM_STATE_PORT};
use std::collections::BTreeMap;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

use super::http_client::CoreClient;
use super::standalone::resolve_core_network_for_cli;
use kiki_tools::error::CliError;

#[derive(Subcommand, Debug)]
pub enum VaicomAction {
    /// Send a comm intent to DCS via VAICOM
    SendIntent {
        /// Intent ID (e.g. COMMS.GROUND_POWER_ON)
        intent_id: String,
        /// Optional recipient callsign (e.g. "Texaco 1-1")
        #[arg(long)]
        recipient: Option<String>,
        /// Optional unit ID for direct targeting
        #[arg(long)]
        unit_id: Option<u64>,
    },
    /// List all available comm intents
    ListIntents,
    /// Show current VAICOM state (theatre, callsign, radios, recipients)
    Status {
        /// Timeout in milliseconds
        #[arg(long, default_value_t = 5000)]
        timeout_ms: u64,
    },
    /// List available recipients with optional category filter
    Recipients {
        /// Filter by category (e.g., ATC, Tanker, AWACS)
        #[arg(long)]
        category: Option<String>,
        /// Show raw recipient payloads (pre-normalization)
        #[arg(long)]
        raw: bool,
        /// Timeout in milliseconds
        #[arg(long, default_value_t = 5000)]
        timeout_ms: u64,
    },
    /// Jester (RIO AI) control commands
    Jester {
        #[command(subcommand)]
        action: JesterAction,
    },
    /// Show terrain channel presets for current theatre
    Presets {
        /// Timeout in milliseconds
        #[arg(long, default_value_t = 5000)]
        timeout_ms: u64,
    },
}

#[derive(Subcommand, Debug)]
pub enum JesterAction {
    /// Tune ARC-182 radio to a preset channel
    TuneRadio {
        /// Channel number (1-30)
        #[arg(value_name = "CHANNEL")]
        channel: u32,
    },
    /// Tune TACAN to a channel
    TuneTacan {
        /// Channel number (1-126)
        #[arg(value_name = "CHANNEL")]
        channel: u32,
        /// TACAN mode (T for T/R, A for A/A)
        #[arg(long, default_value = "T")]
        mode: String,
        /// TACAN band (X or Y)
        #[arg(long, default_value = "X")]
        band: String,
        /// Air-to-air mode flag
        #[arg(long, default_value_t = false)]
        aa: bool,
    },
}

pub async fn run_vaicom(action: VaicomAction) -> Result<(), CliError> {
    match action {
        VaicomAction::Jester { action } => run_vaicom_jester(action).await,
        VaicomAction::Presets { timeout_ms } => run_vaicom_presets(timeout_ms).await,
        VaicomAction::SendIntent {
            intent_id,
            recipient,
            unit_id,
        } => run_vaicom_send_intent(intent_id, recipient, unit_id).await,
        VaicomAction::ListIntents => run_vaicom_list_intents(),
        VaicomAction::Status { timeout_ms } => run_vaicom_status(timeout_ms).await,
        VaicomAction::Recipients {
            category,
            raw,
            timeout_ms,
        } => run_vaicom_recipients(category, raw, timeout_ms).await,
    }
}

async fn run_vaicom_send_intent(
    intent_id: String,
    recipient: Option<String>,
    unit_id: Option<u64>,
) -> Result<(), CliError> {
    let catalog = IntentCatalog::load_default()?;
    let entry = catalog
        .find_by_id(&intent_id)
        .ok_or_else(|| CliError::UnknownIntent {
            intent_id: intent_id.clone(),
        })?;
    if entry.vaicom_message_key.is_none() || entry.vaicom_message_id.is_none() {
        return Err(CliError::InvalidArgument {
            message: format!("Intent {intent_id} blocked: NOT_IMPLEMENTED"),
        });
    }
    let client = VaicomClient::new().await?;

    if recipient.is_none() && unit_id.is_none() {
        if let CommResult::Blocked { reason, .. } =
            send_intent_direct(&client, &catalog, &intent_id).await?
        {
            return Err(CliError::InvalidArgument {
                message: format!("Intent {intent_id} blocked: {reason}"),
            });
        }

        println!("Sent intent {}", intent_id);
        return Ok(());
    }

    client.send_request_update().await?;

    let state = capture_vaicom_state(Duration::from_millis(5000))?;
    let registry = RecipientRegistry::from_state(&state);

    let (selectunit, selectrecipient) = if let Some(ref name) = recipient {
        if let Some(rec) = registry.find_exact(name) {
            (rec.id, rec.callsign.clone())
        } else {
            let suggestions = registry.suggest_alternatives(name, 3);
            return Err(CliError::recipient_not_found(name, &suggestions));
        }
    } else if let Some(id) = unit_id {
        (id, recipient.clone().unwrap_or_default())
    } else {
        (0, String::new())
    };

    use kiki_dcs::vaicom::intents::{command_insert_and_parameters, find_vaicom_mapping};

    let rc = entry
        .routing_category
        .ok_or_else(|| CliError::IntentMissingRoutingCategory {
            intent_id: intent_id.clone(),
        })?;
    let (_, dcsid, wmsg_id) =
        find_vaicom_mapping(&intent_id).map_err(|_| CliError::VaicomMappingNotFound {
            intent_id: intent_id.clone(),
        })?;
    let reccat = rc.vaicom_reccat();
    let (insert, parameters) = command_insert_and_parameters(&intent_id, rc);

    client
        .send_aicomms(
            wmsg_id,
            dcsid.to_string(),
            reccat.to_string(),
            selectunit,
            selectrecipient.clone(),
            insert,
            parameters,
        )
        .await?;

    println!("Sent intent {} to {}", intent_id, selectrecipient);
    Ok(())
}

fn run_vaicom_list_intents() -> Result<(), CliError> {
    println!(
        "{:<36} {:<36} {:<8} {:<10} Description",
        "Intent ID", "DCS ID", "WMSG", "Category"
    );
    println!("{}", "-".repeat(120));

    let catalog = IntentCatalog::load_default()?;
    for (intent_id, dcsid, wmsg_id) in INTENT_TO_VAICOM {
        if let Some(intent) = catalog.find_by_id(intent_id) {
            println!(
                "{:<36} {:<36} {:<8} {:<10} {}",
                intent_id,
                dcsid,
                wmsg_id,
                intent
                    .routing_category
                    .map(|c| c.to_string())
                    .unwrap_or_default(),
                intent.description
            );
        }
    }

    Ok(())
}

async fn run_vaicom_status(timeout_ms: u64) -> Result<(), CliError> {
    // Resolve the same NetworkConfig snapshot the runtime uses so this
    // standalone-mode guard tests the exact `{dial_host}:{http_port}` a
    // running Core would be serving on. `dial_host()` rewrites wildcard
    // binds (`0.0.0.0`) to loopback, so the probe is actually dialable.
    let network = resolve_core_network_for_cli();
    let dial_host = network.dial_host();
    let core_client = CoreClient::new(dial_host, network.http_port);
    if core_client.is_core_running() {
        eprintln!("⚠ Core is running on {}:{}", dial_host, network.http_port);
        eprintln!();
        eprintln!(
            "The standalone `vaicom status` command cannot bind port 33492 while Core is running."
        );
        eprintln!();
        eprintln!("Use the Core-client command instead:");
        eprintln!("  kiki status                         (for unified state)");
        eprintln!();
        eprintln!("Or stop the Core/launcher first to use standalone VAICOM commands.");
        return Err(CliError::CoreConflict);
    }

    let client = VaicomClient::new().await?;
    client.send_request_update().await?;

    let state = capture_vaicom_state(Duration::from_millis(timeout_ms))?;

    println!("Connection: connected");
    println!("Theatre: {}", state.theatre().unwrap_or("unknown"));
    println!("Callsign: {}", state.player_callsign().unwrap_or("unknown"));
    println!(
        "Airborne: {}",
        state
            .is_airborne()
            .map(|v| if v { "yes" } else { "no" })
            .unwrap_or("unknown")
    );

    println!("Radios:");
    if let Some(chunk2) = &state.chunk2 {
        if let Some(radios) = &chunk2.radios {
            for radio in radios {
                let freq_mhz = normalize_freq_to_mhz(radio.freq);
                println!("  - {}: {:.3} MHz", radio.name, freq_mhz);
            }
        } else {
            println!("  (none)");
        }
    } else {
        println!("  (none)");
    }

    println!("Recipients:");
    let recipients = collect_recipients_by_category(&state);
    if recipients.is_empty() {
        println!("  (none)");
    } else {
        for (category, names) in recipients {
            println!("  {}:", category);
            for name in names {
                println!("    - {}", name);
            }
        }
    }

    Ok(())
}

async fn run_vaicom_recipients(
    category: Option<String>,
    raw: bool,
    timeout_ms: u64,
) -> Result<(), CliError> {
    let network = resolve_core_network_for_cli();
    // See `run_vaicom_status` for the `dial_host()` rationale.
    let dial_host = network.dial_host();
    let core_client = CoreClient::new(dial_host, network.http_port);
    if core_client.is_core_running() {
        eprintln!("⚠ Core is running on {}:{}", dial_host, network.http_port);
        eprintln!();
        eprintln!("The standalone `vaicom recipients` command cannot bind port 33492 while Core is running.");
        eprintln!();
        eprintln!("Use the Core-client command instead:");
        eprintln!("  kiki recipients                     (for recipient list)");
        eprintln!();
        eprintln!("Or stop the Core/launcher first to use standalone VAICOM commands.");
        return Err(CliError::CoreConflict);
    }

    let client = VaicomClient::new().await?;
    client.send_request_update().await?;

    let state = capture_vaicom_state(Duration::from_millis(timeout_ms))?;
    let registry = RecipientRegistry::from_state(&state);

    let recipients: Vec<(&str, &Recipient)> = if let Some(cat) = &category {
        let cat_lower = cat.to_lowercase();
        registry
            .iter_by_category()
            .filter(|(c, _)| c.to_lowercase() == cat_lower)
            .collect()
    } else {
        registry.iter_by_category().collect()
    };

    if recipients.is_empty() {
        println!("No recipients found");
        if let Some(cat) = &category {
            println!("(category: {})", cat);
        }
        return Ok(());
    }

    for (cat, recipient) in recipients {
        let fullname = recipient.fullname.as_deref().unwrap_or("");
        let coalition = recipient.coalition.as_deref().unwrap_or("");
        let modulation = recipient.modulation.as_deref().unwrap_or("");
        let ishuman_str = if recipient.ishuman.unwrap_or(false) {
            "  [human]"
        } else {
            ""
        };
        let playerid_str = recipient
            .playerid
            .as_ref()
            .map(|p| format!("  player:{}", p))
            .unwrap_or_default();

        println!(
            "{} ({})  {}  {}  {}{}{}",
            recipient.callsign, fullname, cat, coalition, modulation, ishuman_str, playerid_str
        );

        if let Some(f) = recipient.freq {
            let marker = if f >= 100.0 { "*" } else { "" };
            println!("  Freq:  {:.3}{}", f, marker);
        }

        if let Some(altfreqs) = &recipient.altfreq {
            if !altfreqs.is_empty() {
                let parts: Vec<String> = altfreqs
                    .iter()
                    .map(|af| {
                        let marker = if *af >= 100.0 { "*" } else { "" };
                        format!("{:.3}{}", af, marker)
                    })
                    .collect();
                println!("  Alt:   {}", parts.join("  "));
            }
        }

        println!();
    }

    println!("(* = F-14 tunable, >= 100 MHz)");
    println!();

    if raw {
        println!("--- Raw recipient payloads (pre-normalization) ---");
        type RecipientMap = Option<std::collections::HashMap<String, Vec<Recipient>>>;
        let chunk_sources: &[(&str, &RecipientMap)] = &[
            (
                "chunk4",
                &state
                    .chunk4
                    .as_ref()
                    .and_then(|c| c.availablerecipients.clone()),
            ),
            (
                "chunk5",
                &state
                    .chunk5
                    .as_ref()
                    .and_then(|c| c.availablerecipients.clone()),
            ),
            (
                "chunk6",
                &state
                    .chunk6
                    .as_ref()
                    .and_then(|c| c.availablerecipients.clone()),
            ),
            (
                "chunk7",
                &state
                    .chunk7
                    .as_ref()
                    .and_then(|c| c.availablerecipients.clone()),
            ),
            (
                "chunk8",
                &state
                    .chunk8
                    .as_ref()
                    .and_then(|c| c.availablerecipients.clone()),
            ),
        ];
        for (label, data) in chunk_sources {
            if let Some(by_cat) = data {
                for (cat, recs) in by_cat {
                    for rec in recs {
                        println!(
                            "[{}] [{}] {}",
                            label,
                            cat,
                            serde_json::to_string(rec).unwrap_or_else(|_| "?".into())
                        );
                    }
                }
            }
        }
    }

    Ok(())
}

fn jester_tuning_command(
    action: &JesterAction,
) -> Result<kiki_dcs::vaicom::protocol::VaicomCommand, CliError> {
    use kiki_core::aircraft::AircraftCommands;
    use kiki_dcs::vaicom::jester::tuning::{arc182_preset_value, tacan_value};
    use kiki_dcs::vaicom::protocol::{DeviceAction, VaicomCommand};

    let (intent, value) = match action {
        JesterAction::TuneRadio { channel } => (
            "JESTER.TUNE_ARC182_PRESET",
            arc182_preset_value(f64::from(*channel)),
        ),
        JesterAction::TuneTacan {
            channel,
            mode,
            band,
            aa,
        } => {
            if mode != "T" && mode != "A" {
                return Err(CliError::invalid_argument(format!(
                    "TACAN mode must be T or A, got {mode}"
                )));
            }
            let mode = if *aa || mode == "A" { "AA" } else { "TR" };
            (
                "JESTER.TUNE_TACAN",
                tacan_value(f64::from(*channel), band, mode),
            )
        }
    };
    let value = value.map_err(|error| CliError::invalid_argument(error.to_string()))?;
    let mapping = AircraftCommands::load_f14()
        .lookup_by_intent_id(intent)
        .filter(|entry| entry.verified)
        .ok_or_else(|| CliError::invalid_argument("Missing verified tuning mapping"))?;
    let (Some(device), Some(command)) = (mapping.device_id, mapping.command_id) else {
        return Err(CliError::invalid_argument("Incomplete tuning mapping"));
    };
    Ok(VaicomCommand::DeviceControl {
        device: None,
        command: None,
        value: None,
        extsequence: vec![DeviceAction {
            device,
            command,
            value,
        }],
        devsequence: Vec::new(),
        client: "KIKI".into(),
    })
}

async fn run_vaicom_jester(action: JesterAction) -> Result<(), CliError> {
    // Validate and encode before creating transport or sending a datagram.
    let command = jester_tuning_command(&action)?;
    VaicomClient::new().await?.send_command(command).await?;
    println!("Sent Jester tuning request");
    Ok(())
}

async fn run_vaicom_presets(timeout_ms: u64) -> Result<(), CliError> {
    use kiki_dcs::vaicom::presets::load_presets_for_theatre;

    let network = resolve_core_network_for_cli();
    // See `run_vaicom_status` for the `dial_host()` rationale.
    let dial_host = network.dial_host();
    let core_client = CoreClient::new(dial_host, network.http_port);
    if core_client.is_core_running() {
        eprintln!("⚠ Core is running on {}:{}", dial_host, network.http_port);
        eprintln!();
        eprintln!(
            "The standalone `vaicom presets` command cannot bind port 33492 while Core is running."
        );
        eprintln!();
        eprintln!("Use the Core-client command instead:");
        eprintln!("  kiki status                         (for unified state)");
        eprintln!();
        eprintln!("Or stop the Core/launcher first to use standalone VAICOM commands.");
        return Err(CliError::CoreConflict);
    }

    let client = VaicomClient::new().await?;
    client.send_request_update().await?;

    let state = capture_vaicom_state(Duration::from_millis(timeout_ms))?;

    let theatre = state.theatre().ok_or(CliError::MissingTheatreInfo)?;

    let presets =
        load_presets_for_theatre(theatre).ok_or_else(|| CliError::UnsupportedTheatre {
            theatre: theatre.to_string(),
        })?;

    if presets.is_empty() {
        println!("No presets found for theatre '{}'", theatre);
        return Ok(());
    }

    println!("Theatre: {}", theatre);
    println!(
        "{:<20} {:<30} {:<12} Modulation",
        "Callsign", "Role", "Freq (MHz)"
    );
    println!("{}", "-".repeat(80));

    for preset in presets {
        let freq_str = preset
            .frequency_hz
            .map(|f| format!("{:.3}", normalize_freq_to_mhz(f)))
            .unwrap_or_else(|| "N/A".to_string());
        let modulation = preset.modulation.as_deref().unwrap_or("N/A");
        let roles = preset.roles.join(", ");

        println!(
            "{:<20} {:<30} {:<12} {}",
            preset.callsign, roles, freq_str, modulation
        );
    }

    Ok(())
}

fn capture_vaicom_state(timeout: Duration) -> Result<VaicomState, CliError> {
    let addr = format!("0.0.0.0:{}", VAICOM_STATE_PORT);
    let socket = UdpSocket::bind(&addr).map_err(|source| CliError::UdpBind {
        address: addr.clone(),
        source,
    })?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .map_err(|source| CliError::UdpConfig {
            address: addr.clone(),
            source,
        })?;

    let mut state_buffer = StateBuffer::new();
    let mut buffer = [0u8; 65535];
    let start = Instant::now();

    while start.elapsed() < timeout {
        match socket.recv_from(&mut buffer) {
            Ok((size, _)) => {
                if let Ok(chunk) = serde_json::from_slice::<StateChunk>(&buffer[..size]) {
                    state_buffer.add_chunk(chunk);
                    if state_buffer.is_complete() {
                        return Ok(state_buffer.extract_state());
                    }
                }
            }
            Err(err)
                if err.kind() == std::io::ErrorKind::WouldBlock
                    || err.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(err) => {
                return Err(CliError::UdpReceive {
                    address: addr.clone(),
                    source: err,
                });
            }
        }
    }

    Err(CliError::VaicomStateTimeout {
        timeout_ms: timeout.as_millis() as u64,
    })
}

fn collect_recipients_by_category(state: &VaicomState) -> BTreeMap<String, Vec<String>> {
    let mut recipients = BTreeMap::<String, Vec<String>>::new();

    let mut merge = |chunk: &Option<BTreeMap<String, Vec<String>>>| {
        if let Some(chunk_recipients) = chunk {
            for (category, names) in chunk_recipients {
                let entry = recipients.entry(category.clone()).or_default();
                for name in names {
                    if !entry.contains(name) {
                        entry.push(name.clone());
                    }
                }
            }
        }
    };

    let chunk4 = state.chunk4.as_ref().map(chunk_recipients_to_names);
    let chunk5 = state.chunk5.as_ref().map(chunk_recipients_to_names);
    let chunk6 = state.chunk6.as_ref().map(chunk_recipients_to_names);
    let chunk7 = state.chunk7.as_ref().map(chunk_recipients_to_names);
    let chunk8 = state.chunk8.as_ref().map(chunk_recipients_to_names);

    merge(&chunk4);
    merge(&chunk5);
    merge(&chunk6);
    merge(&chunk7);
    merge(&chunk8);

    recipients
}

fn chunk_recipients_to_names<T>(chunk: &T) -> BTreeMap<String, Vec<String>>
where
    T: ChunkRecipients,
{
    let mut result = BTreeMap::<String, Vec<String>>::new();
    if let Some(avail) = chunk.available_recipients() {
        for (category, recs) in avail {
            let mut names = Vec::<String>::new();
            for rec in recs {
                if !rec.callsign.is_empty() {
                    names.push(rec.callsign.clone());
                }
            }
            result.insert(category.clone(), names);
        }
    }
    result
}

trait ChunkRecipients {
    fn available_recipients(
        &self,
    ) -> Option<&std::collections::HashMap<String, Vec<kiki_dcs::vaicom::chunks::Recipient>>>;
}

impl ChunkRecipients for kiki_dcs::vaicom::chunks::Chunk4Payload {
    fn available_recipients(
        &self,
    ) -> Option<&std::collections::HashMap<String, Vec<kiki_dcs::vaicom::chunks::Recipient>>> {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for kiki_dcs::vaicom::chunks::Chunk5Payload {
    fn available_recipients(
        &self,
    ) -> Option<&std::collections::HashMap<String, Vec<kiki_dcs::vaicom::chunks::Recipient>>> {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for kiki_dcs::vaicom::chunks::Chunk6Payload {
    fn available_recipients(
        &self,
    ) -> Option<&std::collections::HashMap<String, Vec<kiki_dcs::vaicom::chunks::Recipient>>> {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for kiki_dcs::vaicom::chunks::Chunk7Payload {
    fn available_recipients(
        &self,
    ) -> Option<&std::collections::HashMap<String, Vec<kiki_dcs::vaicom::chunks::Recipient>>> {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for kiki_dcs::vaicom::chunks::Chunk8Payload {
    fn available_recipients(
        &self,
    ) -> Option<&std::collections::HashMap<String, Vec<kiki_dcs::vaicom::chunks::Recipient>>> {
        self.availablerecipients.as_ref()
    }
}

#[cfg(test)]
mod tuning_tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct TuningCli {
        #[command(subcommand)]
        action: JesterAction,
    }

    fn encoded(args: &[&str]) -> serde_json::Value {
        let parsed = TuningCli::try_parse_from(args).unwrap();
        serde_json::to_value(jester_tuning_command(&parsed.action).unwrap()).unwrap()
    }

    #[test]
    fn tacan_cli_defaults_alias_and_both_bands() {
        for (args, value) in [
            (vec!["test", "tune-tacan", "63"], 0.0630),
            (
                vec!["test", "tune-tacan", "8", "--mode", "A", "--band", "Y"],
                -0.0081,
            ),
            (
                vec!["test", "tune-tacan", "8", "--aa", "--band", "Y"],
                -0.0081,
            ),
            (
                vec!["test", "tune-tacan", "126", "--mode", "T", "--band", "Y"],
                0.1261,
            ),
        ] {
            let json = encoded(&args);
            assert_eq!(
                json["extsequence"],
                serde_json::json!([{"device":1,"command":10016,"value":value}])
            );
            assert_eq!(json["devsequence"], serde_json::json!([]));
        }
        assert_eq!(
            encoded(&["test", "tune-radio", "30"])["extsequence"][0]["value"],
            0.3
        );
    }

    #[test]
    fn cli_rejects_invalid_tuning_before_transport() {
        for args in [
            vec!["test", "tune-radio", "0"],
            vec!["test", "tune-radio", "31"],
            vec!["test", "tune-tacan", "0"],
            vec!["test", "tune-tacan", "127"],
            vec!["test", "tune-tacan", "1", "--mode", "REC"],
            vec!["test", "tune-tacan", "1", "--band", "Z"],
        ] {
            let parsed = TuningCli::try_parse_from(args).unwrap();
            assert!(jester_tuning_command(&parsed.action).is_err());
        }
        assert!(TuningCli::try_parse_from(["test", "tune-tacan", "1.5"]).is_err());
    }
}
