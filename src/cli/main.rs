use clap::{Parser, Subcommand};
use naval_aviation_core::comms::intents::COMM_INTENTS;
use naval_aviation_core::config_registry::{
    all_keys, dot_key_to_env_var, find_key, mask_secret, validate_value, ConfigFile,
};
use naval_aviation_core::dcs_bios::replay::{CapturedMessage, ReplayHarness};
use naval_aviation_core::dotenv;
use naval_aviation_core::paths::AppPaths;
use naval_aviation_core::runtime;
use naval_aviation_core::vaicom::intents::INTENT_TO_VAICOM;
use naval_aviation_core::vaicom::protocol::StateChunk;
use naval_aviation_core::vaicom::recipients::RecipientRegistry;
use naval_aviation_core::vaicom::state::{StateBuffer, VaicomState};
use naval_aviation_core::vaicom::{send_intent_direct, VaicomClient, VAICOM_STATE_PORT};
use std::collections::BTreeMap;
use std::fs;
use std::net::{Ipv4Addr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket as TokioUdpSocket;

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Enable VAICOM integration
    #[arg(long, default_value_t = false)]
    vaicom: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    Doctor,
    /// Record DCS-BIOS UDP multicast traffic to JSON
    Trace {
        /// Output JSON file path
        #[arg(long, value_name = "FILE", required = true)]
        out: PathBuf,
        /// Begin recording
        #[arg(long, default_value_t = false)]
        start: bool,
        /// Stop after N seconds
        #[arg(long, value_name = "SECONDS")]
        duration_secs: Option<u64>,
    },
    /// Replay a captured DCS-BIOS JSON trace
    Replay {
        /// JSON file path to replay
        #[arg(value_name = "FILE")]
        file: PathBuf,
    },
    /// Manage configuration (get/set/list)
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },
    /// VAICOM integration commands
    Vaicom {
        #[command(subcommand)]
        action: VaicomAction,
    },
}

#[derive(Subcommand, Debug)]
enum ConfigAction {
    /// Get a config value
    Get {
        /// Config key in dot notation (e.g., xai.api-key)
        key: String,
    },
    /// Set a config value
    Set {
        /// Config key in dot notation (e.g., xai.api-key)
        key: String,
        /// Value to set
        value: String,
    },
    /// List all configurable keys
    List,
}

#[derive(Subcommand, Debug)]
enum VaicomAction {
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
        /// Timeout in milliseconds
        #[arg(long, default_value_t = 5000)]
        timeout_ms: u64,
    },
    /// Jester (RIO AI) control commands
    Jester {
        #[command(subcommand)]
        action: JesterAction,
    },
}

#[derive(Subcommand, Debug)]
enum JesterAction {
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
        /// Air-to-air mode flag
        #[arg(long, default_value_t = false)]
        aa: bool,
    },
}

#[tokio::main]
async fn main() {
    let args = Args::parse();
    match args.command {
        Some(Commands::Doctor) => {
            run_doctor();
        }
        Some(Commands::Trace {
            out,
            start,
            duration_secs,
        }) => {
            if let Err(e) = run_trace(out, start, duration_secs).await {
                eprintln!("[Core] Trace failed: {}", e);
                std::process::exit(1);
            }
        }
        Some(Commands::Replay { file }) => {
            if let Err(e) = run_replay(file) {
                eprintln!("[Core] Replay failed: {}", e);
                std::process::exit(1);
            }
        }
        Some(Commands::Config { action }) => {
            if let Err(e) = run_config(action) {
                eprintln!("[Core] Config failed: {}", e);
                std::process::exit(1);
            }
        }
        Some(Commands::Vaicom { action }) => {
            if let Err(e) = run_vaicom(action).await {
                eprintln!("[Core] VAICOM command failed: {}", e);
                std::process::exit(1);
            }
        }
        None => {
            if let Err(e) = runtime::run(args.vaicom).await {
                eprintln!("[Core] Fatal error: {}", e);
                std::process::exit(1);
            }
        }
    }
}

fn run_config(action: ConfigAction) -> Result<(), String> {
    let paths = AppPaths::resolve().map_err(|e| format!("Failed to resolve app paths: {}", e))?;
    paths
        .ensure_dirs()
        .map_err(|e| format!("Failed to create app directories: {}", e))?;

    match action {
        ConfigAction::Get { key } => config_get(&paths, &key),
        ConfigAction::Set { key, value } => config_set(&paths, &key, &value),
        ConfigAction::List => config_list(&paths),
    }
}

async fn run_vaicom(action: VaicomAction) -> Result<(), String> {
    match action {
        VaicomAction::Jester { action } => run_vaicom_jester(action).await,
        VaicomAction::SendIntent {
            intent_id,
            recipient,
            unit_id,
        } => {
            let client = VaicomClient::new()
                .await
                .map_err(|e| format!("Failed to connect to VAICOM UDP endpoint: {}", e))?;

            if recipient.is_none() && unit_id.is_none() {
                send_intent_direct(&client, &intent_id)
                    .await
                    .map_err(|e| format!("Failed to send intent {}: {}", intent_id, e))?;

                println!("Sent intent {}", intent_id);
                return Ok(());
            }

            client
                .send_request_update()
                .await
                .map_err(|e| format!("Failed to send VAICOM RequestUpdate: {}", e))?;

            let state = capture_vaicom_state(Duration::from_millis(5000))?;
            let registry = RecipientRegistry::from_state(&state);

            let (selectunit, selectrecipient) = if let Some(ref name) = recipient {
                if let Some(rec) = registry.find_exact(name) {
                    (rec.id, rec.callsign.clone())
                } else {
                    let suggestions = registry.suggest_alternatives(name, 3);
                    return Err(format!(
                        "Recipient '{}' not found. Did you mean: {}?",
                        name,
                        suggestions.join(", ")
                    ));
                }
            } else if let Some(id) = unit_id {
                (id, recipient.clone().unwrap_or_default())
            } else {
                (0, String::new())
            };

            use naval_aviation_core::vaicom::intents::{
                category_to_reccat, command_insert_and_parameters, find_intent_by_id,
                find_vaicom_mapping,
            };

            let intent = find_intent_by_id(&intent_id)
                .map_err(|e| format!("Failed to find intent {}: {}", intent_id, e))?;
            let (_, dcsid, wmsg_id) = find_vaicom_mapping(&intent_id)
                .map_err(|e| format!("Failed to find VAICOM mapping for {}: {}", intent_id, e))?;
            let reccat = category_to_reccat(intent.category);
            let (insert, parameters) = command_insert_and_parameters(&intent_id, intent.category);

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
                .await
                .map_err(|e| format!("Failed to send aicomms: {}", e))?;

            println!("Sent intent {} to {}", intent_id, selectrecipient);
            Ok(())
        }
        VaicomAction::ListIntents => {
            println!(
                "{:<36} {:<36} {:<8} {:<10} {}",
                "Intent ID", "DCS ID", "WMSG", "Category", "Description"
            );
            println!("{}", "-".repeat(120));

            for (intent_id, dcsid, wmsg_id) in INTENT_TO_VAICOM {
                if let Some(intent) = COMM_INTENTS.iter().find(|intent| intent.id == *intent_id) {
                    println!(
                        "{:<36} {:<36} {:<8} {:<10} {}",
                        intent_id,
                        dcsid,
                        wmsg_id,
                        format!("{:?}", intent.category),
                        intent.description
                    );
                }
            }

            Ok(())
        }
        VaicomAction::Status { timeout_ms } => {
            let client = VaicomClient::new()
                .await
                .map_err(|e| format!("Failed to connect to VAICOM UDP endpoint: {}", e))?;

            client
                .send_request_update()
                .await
                .map_err(|e| format!("Failed to send VAICOM RequestUpdate: {}", e))?;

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
                        println!("  - {}: {}", radio.name, radio.freq);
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
        VaicomAction::Recipients {
            category,
            timeout_ms,
        } => run_vaicom_recipients(category, timeout_ms).await,
    }
}

async fn run_vaicom_jester(action: JesterAction) -> Result<(), String> {
    use naval_aviation_core::vaicom::jester::{
        CMD_SET_TUNE_ARC182, CMD_SET_TUNE_TACAN, JESTER_DEVICE_ID,
    };
    use naval_aviation_core::vaicom::protocol::{DeviceAction, VaicomCommand};

    let client = VaicomClient::new()
        .await
        .map_err(|e| format!("Failed to connect to VAICOM UDP endpoint: {}", e))?;

    match action {
        JesterAction::TuneRadio { channel } => {
            if channel < 1 || channel > 30 {
                return Err(format!("Channel must be 1-30, got {}", channel));
            }
            let value = format!("0.{:02}", channel)
                .parse::<f64>()
                .map_err(|e| format!("Failed to encode channel value: {}", e))?;

            let cmd = VaicomCommand::DeviceControl {
                device: None,
                command: None,
                value: None,
                extsequence: vec![DeviceAction {
                    device: JESTER_DEVICE_ID,
                    command: CMD_SET_TUNE_ARC182,
                    value,
                }],
                devsequence: Vec::new(),
                client: "JARVIS".to_string(),
            };

            client
                .send_command(cmd)
                .await
                .map_err(|e| format!("Failed to send tune-radio command: {}", e))?;

            println!("Tuned ARC-182 to channel {}", channel);
            Ok(())
        }
        JesterAction::TuneTacan { channel, mode, aa } => {
            if channel < 1 || channel > 126 {
                return Err(format!("TACAN channel must be 1-126, got {}", channel));
            }
            if mode != "T" && mode != "A" {
                return Err(format!("TACAN mode must be T or A, got {}", mode));
            }

            let sign = if aa { "a" } else { &mode.to_lowercase() };
            let value = format!("{}0.{:03}0", sign, channel)
                .parse::<f64>()
                .map_err(|e| format!("Failed to encode TACAN value: {}", e))?;

            let cmd = VaicomCommand::DeviceControl {
                device: None,
                command: None,
                value: None,
                extsequence: vec![DeviceAction {
                    device: JESTER_DEVICE_ID,
                    command: CMD_SET_TUNE_TACAN,
                    value,
                }],
                devsequence: Vec::new(),
                client: "JARVIS".to_string(),
            };

            client
                .send_command(cmd)
                .await
                .map_err(|e| format!("Failed to send tune-tacan command: {}", e))?;

            let mode_str = if aa { "A/A" } else { &mode };
            println!("Tuned TACAN to channel {} ({})", channel, mode_str);
            Ok(())
        }
    }
}

async fn run_vaicom_recipients(category: Option<String>, timeout_ms: u64) -> Result<(), String> {
    let client = VaicomClient::new()
        .await
        .map_err(|e| format!("Failed to connect to VAICOM UDP endpoint: {}", e))?;

    client
        .send_request_update()
        .await
        .map_err(|e| format!("Failed to send VAICOM RequestUpdate: {}", e))?;

    let state = capture_vaicom_state(Duration::from_millis(timeout_ms))?;
    let registry = RecipientRegistry::from_state(&state);

    let recipients = if let Some(cat) = &category {
        registry.find_by_category(cat)
    } else {
        registry.all_recipients().collect()
    };

    if recipients.is_empty() {
        println!("No recipients found");
        if category.is_some() {
            println!("(category: {})", category.unwrap());
        }
        return Ok(());
    }

    println!(
        "{:<20} {:<12} {:<12} {:<10} {}",
        "Callsign", "Category", "Freq (MHz)", "Unit ID", "Type"
    );
    println!("{}", "-".repeat(80));

    for recipient in recipients {
        let freq_str = recipient
            .freq
            .map(|f| format!("{:.1}", f))
            .unwrap_or_else(|| "N/A".to_string());
        let unit_id = format!("{}", recipient.id);
        let unit_type = recipient
            .unit_type
            .as_ref()
            .map(|s| s.as_str())
            .unwrap_or("Unknown");

        let cat_str = if let Some(cat) = &category {
            cat.clone()
        } else {
            "Mixed".to_string()
        };

        println!(
            "{:<20} {:<12} {:<12} {:<10} {}",
            recipient.callsign, cat_str, freq_str, unit_id, unit_type
        );
    }

    Ok(())
}

fn capture_vaicom_state(timeout: Duration) -> Result<VaicomState, String> {
    let addr = format!("0.0.0.0:{}", VAICOM_STATE_PORT);
    let socket = UdpSocket::bind(&addr)
        .map_err(|e| format!("Failed to bind VAICOM state socket on {}: {}", addr, e))?;
    socket
        .set_read_timeout(Some(Duration::from_millis(500)))
        .map_err(|e| format!("Failed to set VAICOM state socket timeout: {}", e))?;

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
                return Err(format!("Failed to capture VAICOM state packets: {}", err));
            }
        }
    }

    Err(format!(
        "Timed out after {} ms waiting for complete VAICOM state",
        timeout.as_millis()
    ))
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
    ) -> Option<
        &std::collections::HashMap<String, Vec<naval_aviation_core::vaicom::chunks::Recipient>>,
    >;
}

impl ChunkRecipients for naval_aviation_core::vaicom::chunks::Chunk4Payload {
    fn available_recipients(
        &self,
    ) -> Option<
        &std::collections::HashMap<String, Vec<naval_aviation_core::vaicom::chunks::Recipient>>,
    > {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for naval_aviation_core::vaicom::chunks::Chunk5Payload {
    fn available_recipients(
        &self,
    ) -> Option<
        &std::collections::HashMap<String, Vec<naval_aviation_core::vaicom::chunks::Recipient>>,
    > {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for naval_aviation_core::vaicom::chunks::Chunk6Payload {
    fn available_recipients(
        &self,
    ) -> Option<
        &std::collections::HashMap<String, Vec<naval_aviation_core::vaicom::chunks::Recipient>>,
    > {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for naval_aviation_core::vaicom::chunks::Chunk7Payload {
    fn available_recipients(
        &self,
    ) -> Option<
        &std::collections::HashMap<String, Vec<naval_aviation_core::vaicom::chunks::Recipient>>,
    > {
        self.availablerecipients.as_ref()
    }
}

impl ChunkRecipients for naval_aviation_core::vaicom::chunks::Chunk8Payload {
    fn available_recipients(
        &self,
    ) -> Option<
        &std::collections::HashMap<String, Vec<naval_aviation_core::vaicom::chunks::Recipient>>,
    > {
        self.availablerecipients.as_ref()
    }
}

fn config_get(paths: &AppPaths, key: &str) -> Result<(), String> {
    let config_key = find_key(key).ok_or_else(|| format!("Unknown key: {}", key))?;

    let value = match config_key.file {
        ConfigFile::Env => {
            let env_var = dot_key_to_env_var(key)
                .ok_or_else(|| format!("No env var mapping for key: {}", key))?;
            dotenv::get_env_value(&paths.env_file(), env_var)
                .map_err(|e| format!("Failed to read .env: {}", e))?
        }
        ConfigFile::Settings => settings_get_value(paths, key)?,
    };

    match value {
        Some(v) => {
            let display = mask_secret(key, &v).unwrap_or(v);
            println!("{}", display);
        }
        None => println!("(not set)"),
    }
    Ok(())
}

fn config_set(paths: &AppPaths, key: &str, value: &str) -> Result<(), String> {
    find_key(key).ok_or_else(|| format!("Unknown key: {}", key))?;
    validate_value(key, value)?;

    let config_key = find_key(key).unwrap();
    match config_key.file {
        ConfigFile::Env => {
            let env_var = dot_key_to_env_var(key)
                .ok_or_else(|| format!("No env var mapping for key: {}", key))?;
            dotenv::set_env_value(&paths.env_file(), env_var, value)
                .map_err(|e| format!("Failed to write .env: {}", e))?;
        }
        ConfigFile::Settings => {
            settings_set_value(paths, key, value)?;
        }
    }

    println!("Set {} successfully", key);
    Ok(())
}

fn config_list(paths: &AppPaths) -> Result<(), String> {
    println!("{:<30} {:<8} {:<12} {}", "Key", "Type", "File", "Value");
    println!("{}", "-".repeat(80));

    for config_key in all_keys() {
        let value = match config_key.file {
            ConfigFile::Env => {
                if let Some(env_var) = dot_key_to_env_var(config_key.key) {
                    dotenv::get_env_value(&paths.env_file(), env_var).unwrap_or(None)
                } else {
                    None
                }
            }
            ConfigFile::Settings => settings_get_value(paths, config_key.key).unwrap_or(None),
        };

        let display_value = match value {
            Some(v) => mask_secret(config_key.key, &v).unwrap_or(v),
            None => "(not set)".to_string(),
        };

        let type_str = format!("{:?}", config_key.value_type);
        let file_str = match config_key.file {
            ConfigFile::Env => ".env",
            ConfigFile::Settings => "settings.json",
        };

        println!(
            "{:<30} {:<8} {:<12} {}",
            config_key.key, type_str, file_str, display_value
        );
    }
    Ok(())
}

fn settings_get_value(paths: &AppPaths, dot_key: &str) -> Result<Option<String>, String> {
    let settings_path = paths.settings_file();
    if !settings_path.exists() {
        return Ok(None);
    }

    let content = fs::read_to_string(&settings_path)
        .map_err(|e| format!("Failed to read settings.json: {}", e))?;
    let json: serde_json::Value = serde_json::from_str(&content)
        .map_err(|e| format!("Failed to parse settings.json: {}", e))?;

    let (section, field) = dot_key_to_json_path(dot_key)?;
    let value = json.get(section).and_then(|s| s.get(field));

    match value {
        Some(serde_json::Value::Null) | None => Ok(None),
        Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
        Some(v) => Ok(Some(v.to_string())),
    }
}

fn settings_set_value(paths: &AppPaths, dot_key: &str, value: &str) -> Result<(), String> {
    let settings_path = paths.settings_file();

    let mut json: serde_json::Value = if settings_path.exists() {
        let content = fs::read_to_string(&settings_path)
            .map_err(|e| format!("Failed to read settings.json: {}", e))?;
        serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse settings.json: {}", e))?
    } else {
        serde_json::json!({
            "version": 2,
            "settings_folder": null,
            "audio": {"input_device": null, "output_device": null, "input_volume": 1.0, "output_volume": 1.0, "agent_volume": 1.0, "sfx_volume": 1.0, "system_volume": 1.0},
            "ptt": {"enabled": true, "bindings": {}},
            "dcs": {"install_path": null, "saved_games_path": null, "auto_detect": true},
            "services": {"auto_start": true, "start_on_boot": false},
            "xai": {"voice": null, "model": null}
        })
    };

    let (section, field) = dot_key_to_json_path(dot_key)?;
    let config_key = find_key(dot_key).unwrap();

    let json_value = match config_key.value_type {
        naval_aviation_core::config_registry::ConfigType::Float => {
            serde_json::Value::from(value.parse::<f64>().unwrap())
        }
        naval_aviation_core::config_registry::ConfigType::Bool => {
            serde_json::Value::Bool(value.to_lowercase() == "true")
        }
        naval_aviation_core::config_registry::ConfigType::Int => {
            serde_json::Value::from(value.parse::<i64>().unwrap())
        }
        naval_aviation_core::config_registry::ConfigType::String => {
            serde_json::Value::String(value.to_string())
        }
    };

    // Create section if it doesn't exist
    if !json.get(section).is_some() {
        json[section] = serde_json::json!({});
    }
    if let Some(section_obj) = json.get_mut(section) {
        if let Some(obj) = section_obj.as_object_mut() {
            obj.insert(field.to_string(), json_value);
        }
    }

    let content = serde_json::to_string_pretty(&json)
        .map_err(|e| format!("Failed to serialize settings.json: {}", e))?;
    fs::write(&settings_path, content)
        .map_err(|e| format!("Failed to write settings.json: {}", e))?;

    Ok(())
}

fn dot_key_to_json_path(dot_key: &str) -> Result<(&str, &str), String> {
    match dot_key {
        "audio.input-device" => Ok(("audio", "input_device")),
        "audio.output-device" => Ok(("audio", "output_device")),
        "audio.input-volume" => Ok(("audio", "input_volume")),
        "audio.output-volume" => Ok(("audio", "output_volume")),
        "audio.agent-volume" => Ok(("audio", "agent_volume")),
        "audio.sfx-volume" => Ok(("audio", "sfx_volume")),
        "audio.system-volume" => Ok(("audio", "system_volume")),
        "dcs.install-path" => Ok(("dcs", "install_path")),
        "dcs.saved-games-path" => Ok(("dcs", "saved_games_path")),
        "dcs.auto-detect" => Ok(("dcs", "auto_detect")),
        "services.auto-start" => Ok(("services", "auto_start")),
        "services.start-on-boot" => Ok(("services", "start_on_boot")),
        "xai.voice" => Ok(("xai", "voice")),
        _ => Err(format!("No settings.json mapping for key: {}", dot_key)),
    }
}

fn run_doctor() {
    println!("naval-aviation-core doctor");
    println!("Port checks:");
    println!("  tcp 7200: {}", check_tcp_port(7200));
    println!("  tcp 7201: {}", check_tcp_port(7201));
    println!("  udp 33491: {}", check_udp_port(33491));
    println!("  udp 33492: {}", check_udp_port(33492));

    println!("VAICOM patch status: {}", check_vaicom_patch_status());
    println!("DCS-BIOS probe: {}", probe_dcs_bios());
}

async fn run_trace(out: PathBuf, start: bool, duration_secs: Option<u64>) -> Result<(), String> {
    if !start {
        return Err("trace requires --start".to_string());
    }

    let socket = TokioUdpSocket::bind("0.0.0.0:5010")
        .await
        .map_err(|e| format!("bind failed: {}", e))?;

    let multicast = Ipv4Addr::new(239, 255, 50, 10);
    socket
        .join_multicast_v4(multicast, Ipv4Addr::UNSPECIFIED)
        .map_err(|e| format!("join multicast failed: {}", e))?;

    println!("[Trace] Listening on 239.255.50.10:5010");

    let start_time = Instant::now();
    let mut buffer = [0u8; 4096];
    let mut messages: Vec<CapturedMessage> = Vec::new();
    let mut packet_count: u64 = 0;

    if let Some(duration_secs) = duration_secs {
        let duration_sleep = tokio::time::sleep(Duration::from_secs(duration_secs));
        tokio::pin!(duration_sleep);

        loop {
            tokio::select! {
                result = socket.recv_from(&mut buffer) => {
                    match result {
                        Ok((len, _)) => {
                            let timing = start_time.elapsed().as_secs_f64();
                            messages.push(CapturedMessage {
                                timing,
                                data: hex::encode(&buffer[..len]),
                            });
                            packet_count += 1;
                        }
                        Err(e) => {
                            return Err(format!("receive error: {}", e));
                        }
                    }
                }
                _ = &mut duration_sleep => {
                    println!("[Trace] Duration reached, stopping.");
                    break;
                }
                _ = tokio::signal::ctrl_c() => {
                    println!("\n[Trace] Stopping on Ctrl+C.");
                    break;
                }
            }
        }
    } else {
        loop {
            tokio::select! {
                result = socket.recv_from(&mut buffer) => {
                    match result {
                        Ok((len, _)) => {
                            let timing = start_time.elapsed().as_secs_f64();
                            messages.push(CapturedMessage {
                                timing,
                                data: hex::encode(&buffer[..len]),
                            });
                            packet_count += 1;
                        }
                        Err(e) => {
                            return Err(format!("receive error: {}", e));
                        }
                    }
                }
                _ = tokio::signal::ctrl_c() => {
                    println!("\n[Trace] Stopping on Ctrl+C.");
                    break;
                }
            }
        }
    }

    let json = serde_json::to_string_pretty(&messages).map_err(|e| e.to_string())?;
    fs::write(&out, json).map_err(|e| e.to_string())?;

    println!(
        "[Trace] Wrote {} packets to {}",
        packet_count,
        out.display()
    );
    Ok(())
}

fn run_replay(file: PathBuf) -> Result<(), String> {
    let mut harness = ReplayHarness::from_json_file(&file)?;
    let total = harness.message_count();
    println!("[Replay] Loaded {} messages", total);

    let first = harness.step().ok_or("No messages")?;
    println!("[Replay] First: {}", first.describe());

    let remaining = harness.step_all();
    let last = remaining.last().cloned().unwrap_or_else(|| first.clone());
    println!("[Replay] Last: {}", last.describe());
    println!("[Replay] Replay complete: {} frames", total);
    Ok(())
}

fn check_tcp_port(port: u16) -> String {
    match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => {
            drop(listener);
            "available".to_string()
        }
        Err(err) => match err.kind() {
            std::io::ErrorKind::AddrInUse => "in use".to_string(),
            _ => format!("unavailable: {}", err),
        },
    }
}

fn check_udp_port(port: u16) -> String {
    match UdpSocket::bind(("0.0.0.0", port)) {
        Ok(socket) => {
            drop(socket);
            "available".to_string()
        }
        Err(err) => match err.kind() {
            std::io::ErrorKind::AddrInUse => "in use".to_string(),
            _ => format!("unavailable: {}", err),
        },
    }
}

fn check_vaicom_patch_status() -> String {
    "Use vaicom-patcher CLI (jarvis-utils) to check patch status".to_string()
}

fn probe_dcs_bios() -> String {
    let socket = match UdpSocket::bind("0.0.0.0:5010") {
        Ok(socket) => socket,
        Err(err) => return format!("probe not available (bind failed: {})", err),
    };

    let multicast = Ipv4Addr::new(239, 255, 50, 10);
    if let Err(err) = socket.join_multicast_v4(&multicast, &Ipv4Addr::UNSPECIFIED) {
        return format!("probe not available (join failed: {})", err);
    }

    if let Err(err) = socket.set_read_timeout(Some(Duration::from_millis(200))) {
        return format!("probe not available (timeout setup failed: {})", err);
    }

    let mut buffer = [0u8; 2048];
    match socket.recv_from(&mut buffer) {
        Ok((size, from)) => format!("received {} bytes from {}", size, from),
        Err(err)
            if err.kind() == std::io::ErrorKind::WouldBlock
                || err.kind() == std::io::ErrorKind::TimedOut =>
        {
            "no packets received".to_string()
        }
        Err(err) => format!("probe not available ({})", err),
    }
}
