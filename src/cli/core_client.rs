use std::collections::BTreeMap;

use naval_aviation_core::comms::intents::{CommIntentCategory, COMM_INTENTS};
use serde_json::json;

use crate::http_client::CoreClient;

fn connection_error(client: &CoreClient, inner: &str) -> String {
    if inner.contains("Connection refused")
        || inner.contains("connect")
        || inner.contains("timed out")
    {
        format!(
            "Cannot connect to Core at {} - is it running?",
            client.base_url()
        )
    } else {
        inner.to_string()
    }
}

fn fetch_state(client: &CoreClient) -> Result<serde_json::Value, String> {
    client
        .get_json("/v1/state")
        .map_err(|e| connection_error(client, &e))
}

pub fn run_status(client: &CoreClient, raw_json: bool) -> Result<(), String> {
    let json = fetch_state(client)?;

    if raw_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json).unwrap_or_default()
        );
        return Ok(());
    }

    print_unified_state(&json);
    Ok(())
}

fn print_unified_state(state: &serde_json::Value) {
    let version = state["version"].as_str().unwrap_or("?");
    let revision = state["revision"].as_u64().unwrap_or(0);
    println!(
        "Unified DCS State  (contract {}, revision {})",
        version, revision
    );

    let sources = [
        ("DCS-BIOS", "dcsBios"),
        ("VAICOM State", "vaicomState"),
        ("VAICOM Events", "vaicomEvents"),
        ("DCS Lua", "dcsLua"),
        ("Agent", "agent"),
    ];
    println!("\nSources:");
    for (label, key) in sources {
        let src = &state["status"][key];
        let connected = src["connected"].as_bool().unwrap_or(false);
        let stale = src["stale"].as_bool().unwrap_or(true);
        let status = if connected && !stale {
            "connected"
        } else if connected {
            "stale"
        } else {
            "disconnected"
        };
        println!("  {:<14} {}", label, status);
    }

    let snap = &state["snapshot"];
    let phase = snap["phase"].as_str().unwrap_or("unknown");
    let confidence = snap["phase_confidence"].as_f64().unwrap_or(0.0);
    println!("\nFlight:");
    println!("  Phase: {} ({:.0}%)", phase, confidence * 100.0);

    let kin = &snap["kinematics"];
    if let Some(ias) = kin["indicated_airspeed_kt"].as_f64() {
        println!("  Airspeed: {:.0} kt", ias);
    }
    if let Some(alt) = kin["altitude_ft"].as_f64() {
        println!("  Altitude: {:.0} ft", alt);
    }

    if let Some(radio) = snap["radio"].as_object() {
        let sel = radio
            .get("selected")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        let freq = radio
            .get("frequency_mhz")
            .and_then(|v| v.as_f64())
            .map(|f| format!("{:.3} MHz", f))
            .unwrap_or_else(|| "?".into());
        println!("  Radio: {} @ {}", sel, freq);
    }

    if let Some(comms) = state["comms"].as_object() {
        println!("\nComms:");
        if let Some(mission) = comms.get("mission").and_then(|v| v.as_object()) {
            let theatre = mission
                .get("theatre")
                .and_then(|v| v.as_str())
                .unwrap_or("?");
            println!("  Theatre: {}", theatre);
        }
        if let Some(recipients) = comms.get("recipients").and_then(|v| v.as_object()) {
            let total: usize = recipients
                .values()
                .filter_map(|v| v.as_array())
                .map(|a| a.len())
                .sum();
            println!("  Recipients: {}", total);
        }
    }
}

fn category_label(cat: &CommIntentCategory) -> &'static str {
    match cat {
        CommIntentCategory::Tanker => "Tanker",
        CommIntentCategory::Awacs => "AWACS",
        CommIntentCategory::Atc => "ATC",
        CommIntentCategory::Carrier => "Carrier",
        CommIntentCategory::Wingman => "Wingman",
        CommIntentCategory::Ground => "Ground",
    }
}

fn category_from_str(s: &str) -> Option<CommIntentCategory> {
    match s.to_lowercase().as_str() {
        "tanker" => Some(CommIntentCategory::Tanker),
        "awacs" => Some(CommIntentCategory::Awacs),
        "atc" => Some(CommIntentCategory::Atc),
        "carrier" => Some(CommIntentCategory::Carrier),
        "wingman" => Some(CommIntentCategory::Wingman),
        "ground" => Some(CommIntentCategory::Ground),
        _ => None,
    }
}

pub fn run_recipients(
    client: &CoreClient,
    category: Option<&str>,
    raw_json: bool,
) -> Result<(), String> {
    let state = fetch_state(client)?;
    let recipients = match state["comms"]["recipients"].as_object() {
        Some(r) => r,
        None => {
            println!("No recipient data available (VAICOM not connected?)");
            return Ok(());
        }
    };

    if raw_json {
        let filtered = match category {
            Some(cat) => {
                let key = cat.to_uppercase();
                match recipients.get(&key).or_else(|| recipients.get(cat)) {
                    Some(v) => json!({ cat: v }),
                    None => json!({}),
                }
            }
            None => serde_json::Value::Object(recipients.clone()),
        };
        println!(
            "{}",
            serde_json::to_string_pretty(&filtered).unwrap_or_default()
        );
        return Ok(());
    }

    let filter_upper = category.map(|c| c.to_uppercase());
    println!("{:<24} {:<12} {:<8}", "Name", "Category", "Unit ID");
    println!("{}", "-".repeat(48));

    let mut count = 0u32;
    for (cat_key, recs) in recipients {
        if let Some(ref filter) = filter_upper {
            if cat_key.to_uppercase() != *filter {
                continue;
            }
        }
        if let Some(arr) = recs.as_array() {
            for r in arr {
                let callsign = r["callsign"].as_str().unwrap_or("?");
                let unit_id = r["unitId"]
                    .as_u64()
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "-".into());
                println!("{:<24} {:<12} {:<8}", callsign, cat_key, unit_id);
                count += 1;
            }
        }
    }

    if count == 0 {
        match category {
            Some(cat) => println!("No recipients found for category '{}'", cat),
            None => println!("No recipients available"),
        }
    } else {
        println!("\n{} recipient(s)", count);
    }
    Ok(())
}

pub fn run_intents(
    client: &CoreClient,
    recipient: Option<&str>,
    raw_json: bool,
) -> Result<(), String> {
    let filter_category: Option<CommIntentCategory> = match recipient {
        Some(name) => {
            let state = fetch_state(client)?;
            find_recipient_category(&state, name)
        }
        None => None,
    };

    let grouped = group_intents_by_category(filter_category.as_ref());

    if raw_json {
        let json_val: Vec<serde_json::Value> = COMM_INTENTS
            .iter()
            .filter(|i| match &filter_category {
                Some(cat) => i.category == *cat,
                None => true,
            })
            .map(|i| {
                json!({
                    "id": i.id,
                    "category": category_label(&i.category),
                    "description": i.description,
                    "recipient_type": i.recipient_type,
                    "cooldown_seconds": i.cooldown_seconds,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json_val).unwrap_or_default()
        );
        return Ok(());
    }

    if let Some(ref cat) = filter_category {
        if let Some(name) = recipient {
            println!(
                "Intents for '{}' (category: {})\n",
                name,
                category_label(cat)
            );
        }
    }

    let mut total = 0u32;
    for (cat_label, intents) in &grouped {
        println!("{}:", cat_label);
        for i in intents {
            println!("  {:<42} {}", i.id, i.description);
            total += 1;
        }
        println!();
    }

    println!("{} intent(s)", total);
    Ok(())
}

fn find_recipient_category(
    state: &serde_json::Value,
    recipient_name: &str,
) -> Option<CommIntentCategory> {
    let recipients = state["comms"]["recipients"].as_object()?;
    let needle = recipient_name.to_lowercase();

    for (cat_key, recs) in recipients {
        if let Some(arr) = recs.as_array() {
            let found = arr.iter().any(|r| {
                r["callsign"]
                    .as_str()
                    .map(|c| c.to_lowercase().contains(&needle))
                    .unwrap_or(false)
            });
            if found {
                return category_from_str(cat_key);
            }
        }
    }

    None
}

fn group_intents_by_category(
    filter: Option<&CommIntentCategory>,
) -> BTreeMap<&'static str, Vec<&'static naval_aviation_core::comms::intents::CommIntent>> {
    let mut map: BTreeMap<&str, Vec<&naval_aviation_core::comms::intents::CommIntent>> =
        BTreeMap::new();

    for intent in COMM_INTENTS {
        if let Some(cat) = filter {
            if intent.category != *cat {
                continue;
            }
        }
        map.entry(category_label(&intent.category))
            .or_default()
            .push(intent);
    }

    map
}

pub fn run_radio(client: &CoreClient, raw_json: bool) -> Result<(), String> {
    let state = fetch_state(client)?;

    let comms_radios = state["comms"]["radios"].as_array();
    let snapshot_radio = state["snapshot"]["radio"].as_object();

    if raw_json {
        let json_val = json!({
            "comms_radios": comms_radios,
            "snapshot_radio": snapshot_radio,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&json_val).unwrap_or_default()
        );
        return Ok(());
    }

    if let Some(sr) = snapshot_radio {
        let sel = sr.get("selected").and_then(|v| v.as_str()).unwrap_or("?");
        let freq = sr
            .get("frequency_mhz")
            .and_then(|v| v.as_f64())
            .map(|f| format!("{:.3} MHz", f))
            .unwrap_or_else(|| "?".into());
        println!("Selected Radio: {} @ {}\n", sel, freq);
    }

    match comms_radios {
        Some(radios) if !radios.is_empty() => {
            println!(
                "{:<16} {:>12} {:<6} {:>6} {:<6}",
                "Name", "Freq (MHz)", "Mod", "Vol", "Guard"
            );
            println!("{}", "-".repeat(52));

            for r in radios {
                let name = r["name"].as_str().unwrap_or("?");
                let freq = r["frequency_mhz"]
                    .as_f64()
                    .map(|f| format!("{:.3}", f))
                    .unwrap_or_else(|| "-".into());
                let modulation = r["modulation"].as_str().unwrap_or("-");
                let volume = r["volume"]
                    .as_f64()
                    .map(|v| format!("{:.0}%", v * 100.0))
                    .unwrap_or_else(|| "-".into());
                let guard = match r["guard"].as_bool() {
                    Some(true) => "ON",
                    Some(false) => "off",
                    None => "-",
                };
                println!(
                    "{:<16} {:>12} {:<6} {:>6} {:<6}",
                    name, freq, modulation, volume, guard
                );
            }

            println!("\n{} radio(s)", radios.len());
        }
        _ => {
            println!("No radio data available (VAICOM not connected?)");
        }
    }
    Ok(())
}

pub fn run_send(
    client: &CoreClient,
    intent_id: &str,
    recipient: Option<&str>,
) -> Result<(), String> {
    if !COMM_INTENTS.iter().any(|i| i.id == intent_id) {
        return Err(format!(
            "Unknown intent '{}'. Run 'intents' to see available IDs.",
            intent_id
        ));
    }

    let mut payload = serde_json::Map::new();
    if let Some(r) = recipient {
        payload.insert("recipient".into(), json!(r));
    }

    let request = json!({
        "version": "0.1.0",
        "intent": intent_id,
        "contextId": "cli",
        "traceId": null,
        "timestamp": null,
        "payload": payload,
    });

    let response = client
        .post_json("/v1/command", &request)
        .map_err(|e| connection_error(client, &e))?;

    let executed = response["executed"].as_bool().unwrap_or(false);
    let blocked = response["blockedReason"].as_str();

    if executed {
        println!("Sent: {}", intent_id);
        if let Some(r) = recipient {
            println!("  Recipient: {}", r);
        }
        if let Some(trace) = response["traceId"].as_str() {
            println!("  Trace: {}", trace);
        }
    } else {
        let reason = blocked.unwrap_or("unknown");
        println!("Blocked: {} - {}", intent_id, reason);
    }

    Ok(())
}

pub fn run_transcript(
    _client: &CoreClient,
    _category: &str,
    _raw_json: bool,
) -> Result<(), String> {
    println!("[TODO] Not yet implemented — coming in Task 5/6");
    Ok(())
}

pub fn run_briefing(_client: &CoreClient, _raw_json: bool) -> Result<(), String> {
    println!("[TODO] Not yet implemented — coming in Task 5/6");
    Ok(())
}

pub fn run_monitor(_client: &CoreClient) -> Result<(), String> {
    println!("[TODO] Not yet implemented — coming in Task 5/6");
    Ok(())
}
