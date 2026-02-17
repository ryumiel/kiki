use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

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

fn has_any_value(obj: &serde_json::Value, keys: &[&str]) -> bool {
    keys.iter().any(|k| !obj[*k].is_null())
}

fn print_engine_side(label: &str, data: &serde_json::Value, ab_key: &str) {
    let mut parts = Vec::new();
    if let Some(rpm) = data["rpm_pct"].as_f64() {
        parts.push(format!("RPM {:.1}%", rpm));
    }
    if let Some(tit) = data["tit_c"].as_f64() {
        parts.push(format!("TIT {:.0}\u{00B0}C", tit));
    }
    if let Some(noz) = data["nozzle_pos"].as_f64() {
        parts.push(format!("Nozzle {:.2}", noz));
    }
    if data[ab_key].as_bool() == Some(true) {
        parts.push("A/B".to_string());
    }
    if !parts.is_empty() {
        println!("  {:<6} {}", label, parts.join(" | "));
    }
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

    // Identity
    let identity = &state["identity"];
    if has_any_value(identity, &["aircraft_type", "pilot_name"]) {
        println!("\nIdentity:");
        if let Some(ac) = identity["aircraft_type"].as_str() {
            println!("  Aircraft: {}", ac);
        }
        if let Some(name) = identity["pilot_name"].as_str() {
            println!("  Pilot: {}", name);
        }
    }

    // Flight phase + kinematics
    let snap = &state["snapshot"];
    let phase = snap["phase"].as_str().unwrap_or("unknown");
    let confidence = snap["phase_confidence"].as_f64().unwrap_or(0.0);
    println!("\nFlight:");
    println!("  Phase: {} ({:.0}%)", phase, confidence * 100.0);

    let kin = &snap["kinematics"];
    if let Some(ias) = kin["ias_kts"].as_f64() {
        println!("  IAS: {:.0} kt", ias);
    }
    if let Some(alt) = kin["altitude_ft"].as_f64() {
        println!("  Altitude: {:.0} ft", alt);
    }
    if let Some(mach) = kin["mach_number"].as_f64() {
        println!("  Mach: {:.2}", mach);
    }
    if let Some(aoa) = kin["aoa_deg"].as_f64() {
        println!("  AoA: {:.1}\u{00B0}", aoa);
    }
    if let Some(g) = kin["g_force"].as_f64() {
        println!("  G-Force: {:.1}", g);
    }
    if let Some(hdg) = kin["heading_rad"].as_f64() {
        let mut deg = hdg.to_degrees();
        if deg < 0.0 {
            deg += 360.0;
        }
        println!("  Heading: {:.0}\u{00B0}", deg);
    }
    if let Some(ralt) = kin["radar_alt_ft"].as_f64() {
        println!("  Radar Alt: {:.0} ft", ralt);
    }

    // Engine
    let engine = &state["engine"];
    let has_engine = has_any_value(&engine["left"], &["rpm_pct", "tit_c"])
        || has_any_value(&engine["right"], &["rpm_pct", "tit_c"]);
    if has_engine {
        println!("\nEngine:");
        print_engine_side("Left:", &engine["left"], "afterburner_l");
        print_engine_side("Right:", &engine["right"], "afterburner_r");
    }

    // Fuel
    let fuel = &state["fuel"];
    if has_any_value(fuel, &["internal_kg", "total_lbs"]) {
        println!("\nFuel:");
        let mut line1 = Vec::new();
        if let Some(v) = fuel["internal_kg"].as_f64() {
            line1.push(format!("Internal: {:.0} kg", v));
        }
        if let Some(v) = fuel["external_kg"].as_f64() {
            line1.push(format!("External: {:.0} kg", v));
        }
        if !line1.is_empty() {
            println!("  {}", line1.join(" | "));
        }
        let mut line2 = Vec::new();
        if let Some(v) = fuel["total_lbs"].as_f64() {
            line2.push(format!("Total: {:.0} lbs", v));
        }
        if let Some(v) = fuel["bingo_lbs"].as_f64() {
            line2.push(format!("Bingo: {:.0} lbs", v));
        }
        if !line2.is_empty() {
            println!("  {}", line2.join(" | "));
        }
        let mut warns = Vec::new();
        if fuel["warn_bingo"].as_bool() == Some(true) {
            warns.push("BINGO");
        }
        if fuel["warn_fuel_low_l"].as_bool() == Some(true) {
            warns.push("FUEL LOW L");
        }
        if fuel["warn_fuel_low_r"].as_bool() == Some(true) {
            warns.push("FUEL LOW R");
        }
        if !warns.is_empty() {
            println!("  Warnings: {}", warns.join(", "));
        }
    }

    // Systems
    let sys = &state["systems"];
    if has_any_value(
        sys,
        &["hyd_press_comb", "gen_l_sw", "afcs_pitch", "master_caution"],
    ) {
        println!("\nSystems:");
        if let Some(v) = sys["hyd_press_comb"].as_f64() {
            println!("  Hyd Combined: {:.0} psi", v);
        }
        let gen_l = sys["gen_l_sw"].as_bool();
        let gen_r = sys["gen_r_sw"].as_bool();
        if gen_l.is_some() || gen_r.is_some() {
            let l = if gen_l == Some(true) { "ON" } else { "OFF" };
            let r = if gen_r == Some(true) { "ON" } else { "OFF" };
            println!("  Generators: L {} | R {}", l, r);
        }
        let afcs_p = sys["afcs_pitch"].as_bool();
        let afcs_r = sys["afcs_roll"].as_bool();
        if afcs_p.is_some() || afcs_r.is_some() {
            let p = if afcs_p == Some(true) { "ON" } else { "OFF" };
            let r = if afcs_r == Some(true) { "ON" } else { "OFF" };
            println!("  AFCS: Pitch {} | Roll {}", p, r);
        }
        if sys["master_caution"].as_bool() == Some(true) {
            println!("  MASTER CAUTION");
        }
        if sys["master_arm"].as_bool() == Some(true) {
            println!("  Master Arm: ON");
        }
    }

    // Controls
    let ctrl = &state["controls"];
    if has_any_value(ctrl, &["weight_on_wheels", "flaps_normalized", "hook_down"])
        || !ctrl["gear"].is_null()
    {
        println!("\nControls:");
        if let Some(wow) = ctrl["weight_on_wheels"].as_bool() {
            println!("  Weight on Wheels: {}", if wow { "YES" } else { "NO" });
        }
        if let Some(gear) = ctrl["gear"].as_object() {
            let lever = gear.get("lever_down").and_then(|v| v.as_bool());
            if let Some(down) = lever {
                println!("  Gear: {}", if down { "DOWN" } else { "UP" });
            }
        }
        if let Some(flaps) = ctrl["flaps_normalized"].as_f64() {
            println!("  Flaps: {:.0}%", flaps * 100.0);
        }
        if let Some(hook) = ctrl["hook_down"].as_bool() {
            println!("  Hook: {}", if hook { "DOWN" } else { "UP" });
        }
    }

    // Comms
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
                .filter_map(|v| v.as_object())
                .map(|obj| obj.len())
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
        CommIntentCategory::Jtac => "JTAC",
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
        "jtac" => Some(CommIntentCategory::Jtac),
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
    println!(
        "{:<24} {:<12} {:<12} {:<24} {:<12} {:<10}",
        "Name", "Category", "Freq (MHz)", "Fullname", "Coalition", "Unit ID"
    );
    println!("{}", "-".repeat(94));

    let mut count = 0u32;
    for (cat_key, recs) in recipients {
        if let Some(ref filter) = filter_upper {
            if cat_key.to_uppercase() != *filter {
                continue;
            }
        }
        if let Some(obj) = recs.as_object() {
            for (_id_key, r) in obj {
                let callsign = r["callsign"].as_str().unwrap_or("?");
                let freq = r["freq"]
                    .as_f64()
                    .map(|f| format!("{:.3}", f))
                    .unwrap_or_else(|| "-".into());
                let fullname = r["fullname"].as_str().unwrap_or("-");
                let coalition = r["coalition"].as_str().unwrap_or("-");
                let unit_id = r["id_"]
                    .as_u64()
                    .map(|id| id.to_string())
                    .unwrap_or_else(|| "-".into());
                println!(
                    "{:<24} {:<12} {:<12} {:<24} {:<12} {:<10}",
                    callsign, cat_key, freq, fullname, coalition, unit_id
                );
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
        if let Some(obj) = recs.as_object() {
            let found = obj.values().any(|r| {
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

pub fn run_transcript(client: &CoreClient, category: &str, raw_json: bool) -> Result<(), String> {
    let category_param = normalize_transcript_category(category);
    let json = client
        .get_json_with_query("/v1/transcripts", &[("category", category_param)])
        .map_err(|e| connection_error(client, &e))?;

    if raw_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json).unwrap_or_default()
        );
        return Ok(());
    }

    let entries = json["entries"].as_array();
    let total = json["total"].as_u64().unwrap_or(0);
    let capacity = json["capacity"].as_u64().unwrap_or(0);

    match entries {
        Some(arr) if !arr.is_empty() => {
            for entry in arr {
                let ts = entry["timestamp"].as_u64().unwrap_or(0);
                let cat = entry["category"].as_str().unwrap_or("?");
                let speaker = entry["speaker"].as_str().unwrap_or("Unknown");
                let text = entry["text"].as_str().unwrap_or("");

                let tag = match cat {
                    "in_game" => "INGAME",
                    "agent" => "AGENT",
                    other => other,
                };

                println!(
                    "[{}] [{}] {}: {}",
                    format_timestamp_ms(ts),
                    tag,
                    speaker,
                    text
                );
            }
        }
        _ => {
            println!("No transcript entries");
        }
    }

    println!("\nShowing {}/{} entries", total, capacity);
    Ok(())
}

pub fn run_briefing(client: &CoreClient, raw_json: bool) -> Result<(), String> {
    let json = client
        .get_json("/v1/briefing")
        .map_err(|e| connection_error(client, &e))?;

    if raw_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json).unwrap_or_default()
        );
        return Ok(());
    }

    println!("Mission Briefing");
    println!("================");

    let theatre = json["theatre"].as_str().unwrap_or("N/A");
    let title = json["title"].as_str().unwrap_or("N/A");
    let multiplayer = match json["multiplayer"].as_bool() {
        Some(true) => "Yes",
        Some(false) => "No",
        None => "N/A",
    };

    println!("Theatre:      {}", theatre);
    println!("Title:        {}", title);
    println!("Multiplayer:  {}", multiplayer);

    println!();
    println!("Briefing:");
    match json["briefing"].as_str() {
        Some(text) if !text.is_empty() => println!("  {}", text),
        _ => println!("  N/A"),
    }

    println!();
    println!("Details:");
    match json["details"].as_str() {
        Some(text) if !text.is_empty() => println!("  {}", text),
        _ => println!("  N/A"),
    }

    Ok(())
}

pub fn run_monitor(client: &CoreClient) -> Result<(), String> {
    let reader = client
        .get_sse("/v1/stream?subscribe=telemetry")
        .map_err(|e| connection_error(client, &e))?;

    let running = Arc::new(AtomicBool::new(true));
    let r = running.clone();
    ctrlc::set_handler(move || {
        r.store(false, Ordering::SeqCst);
    })
    .map_err(|e| format!("Failed to set signal handler: {}", e))?;

    println!(
        "Streaming telemetry from {} (Ctrl+C to stop)",
        client.base_url()
    );
    println!("{}", "-".repeat(60));

    let mut buf_reader = BufReader::new(reader);
    let mut event_type = String::new();
    let mut data_lines: Vec<String> = Vec::new();
    let mut line = String::new();

    while running.load(Ordering::SeqCst) {
        line.clear();
        match buf_reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {
                let trimmed = line.trim_end();
                if trimmed.is_empty() {
                    if !data_lines.is_empty() && event_type == "telemetry" {
                        let data = data_lines.join("\n");
                        print_telemetry_update(&data);
                    }
                    event_type.clear();
                    data_lines.clear();
                } else if let Some(rest) = trimmed.strip_prefix("event:") {
                    event_type = rest.trim().to_string();
                } else if let Some(rest) = trimmed.strip_prefix("data:") {
                    data_lines.push(rest.trim().to_string());
                }
            }
            Err(_) => break,
        }
    }

    println!("\nStream ended.");
    Ok(())
}

fn normalize_transcript_category(category: &str) -> &str {
    match category.to_lowercase().as_str() {
        "ingame" | "in_game" | "in-game" => "in_game",
        "agent" => "agent",
        "all" => "all",
        _ => category,
    }
}

fn print_telemetry_update(data: &str) {
    let json: serde_json::Value = match serde_json::from_str(data) {
        Ok(v) => v,
        Err(_) => return,
    };

    let payload = &json["payload"];
    let kin = &payload["kinematics"];
    let phase = &payload["phase"];

    let airspeed = kin["indicated_airspeed_kt"]
        .as_f64()
        .map(|v| format!("{:.0}kt", v))
        .unwrap_or_else(|| "?".into());
    let altitude = kin["altitude_ft"]
        .as_f64()
        .map(|v| format!("{:.0}ft", v))
        .unwrap_or_else(|| "?".into());
    let aoa = kin["angle_of_attack"]
        .as_f64()
        .map(|v| format!("{:.1}deg", v))
        .unwrap_or_else(|| "?".into());
    let phase_name = phase["name"].as_str().unwrap_or("?");

    println!(
        "[{}] Airspeed: {} | Alt: {} | AoA: {} | Phase: {}",
        now_hms(),
        airspeed,
        altitude,
        aoa,
        phase_name
    );
}

fn format_timestamp_ms(ts_ms: u64) -> String {
    let total_secs = ts_ms / 1000;
    let h = (total_secs / 3600) % 24;
    let m = (total_secs % 3600) / 60;
    let s = total_secs % 60;
    format!("{:02}:{:02}:{:02}", h, m, s)
}

fn now_hms() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let day_secs = (secs % 86400) as u32;
    let h = day_secs / 3600;
    let m = (day_secs % 3600) / 60;
    let s = day_secs % 60;
    format!("{:02}:{:02}:{:02}", h, m, s)
}
