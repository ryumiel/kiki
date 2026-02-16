use crate::http_client::CoreClient;

fn connection_error(client: &CoreClient, inner: &str) -> String {
    if inner.contains("Connection refused")
        || inner.contains("connect")
        || inner.contains("timed out")
    {
        format!(
            "Cannot connect to Core at {} — is it running?",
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

    let version = json["version"].as_str().unwrap_or("?");
    let revision = json["revision"].as_u64().unwrap_or(0);
    println!(
        "Unified DCS State  (contract {}, revision {})",
        version, revision
    );
    Ok(())
}

pub fn run_recipients(
    _client: &CoreClient,
    _category: Option<&str>,
    _raw_json: bool,
) -> Result<(), String> {
    println!("[TODO] Not yet implemented — coming in Task 5/6");
    Ok(())
}

pub fn run_intents(
    _client: &CoreClient,
    _recipient: Option<&str>,
    _raw_json: bool,
) -> Result<(), String> {
    println!("[TODO] Not yet implemented — coming in Task 5/6");
    Ok(())
}

pub fn run_radio(_client: &CoreClient, _raw_json: bool) -> Result<(), String> {
    println!("[TODO] Not yet implemented — coming in Task 5/6");
    Ok(())
}

pub fn run_send(
    _client: &CoreClient,
    _intent_id: &str,
    _recipient: Option<&str>,
) -> Result<(), String> {
    println!("[TODO] Not yet implemented — coming in Task 5/6");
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
