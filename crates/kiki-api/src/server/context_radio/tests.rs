use super::*;
use kiki_core::transcript::radio::{Communicator, RadioCapture};
use kiki_dcs::dcs_bios::{DcsBiosParser, DcsControlCatalog};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct ReadOnly;
impl ApiRuntime for ReadOnly {
    fn process_tool_request(
        &mut self,
        _: &kiki_core::world_model_types::ToolValidationContext,
        _: ToolRequest,
    ) -> kiki_core::contracts::ToolResponse {
        panic!("radio read executed action")
    }
    fn resolve_capabilities(
        &self,
        _: &kiki_core::world_model_types::ToolValidationContext,
        _: Option<RecipientClass>,
    ) -> Vec<CallabilityEntry> {
        panic!("radio read resolved actions")
    }
}

async fn post(addr: SocketAddr, path: &str, body: Value, auth: bool) -> (u16, Value) {
    let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
    let auth = if auth {
        "Authorization: Bearer radio-secret\r\n"
    } else {
        ""
    };
    let text = body.to_string();
    socket.write_all(format!("POST {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",text.len()).as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(
        std::time::Duration::from_secs(3),
        socket.read_to_string(&mut response),
    )
    .await
    .unwrap()
    .unwrap();
    let (headers, text) = response.split_once("\r\n\r\n").unwrap();
    let status = headers.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(text.len() <= MAX_RESPONSE_BYTES, "{} bytes", text.len());
    (status, serde_json::from_str(text).unwrap())
}

fn validate(kind: &str, value: &Value) {
    let owner: Value =
        serde_json::from_str(include_str!("../../../../../contracts/context.schema.json")).unwrap();
    let schema = jsonschema::JSONSchema::options().compile(&json!({"$schema":owner["$schema"],"$defs":owner["$defs"],"$ref":format!("#/$defs/{kind}")})).unwrap();
    assert!(schema.is_valid(value), "{value}");
}

fn capture(model: &mut WorldModel, text: &str) {
    let instance = model.context.lifecycle.core_instance_id.clone();
    model.radio_history.capture(
        &instance,
        RadioCapture {
            received_at_unix_ms: None,
            game_time: None,
            mission_id: model.context.lifecycle.mission_id.clone(),
            player_revision: None,
            sender: Communicator::vaicom(12),
            receiver: Communicator::vaicom(0),
            upstream_event_id: Some("7".into()),
            text: text.into(),
        },
    );
}

#[tokio::test]
async fn production_radio_routes_auth_budget_schema_paging_and_lifecycle() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let world = Arc::new(RwLock::new(WorldModel::default()));
    {
        let mut model = world.write().await;
        model.context.active("E1", Some("pilot"));
        for _ in 0..30 {
            capture(&mut model, &"é\n".repeat(450));
        }
        capture(&mut model, &"text must not be shortened".repeat(300));
    }
    let original = world.read().await.context.lifecycle.binding();
    let stream = StreamBroadcaster::new(
        Box::new(DcsBiosParser::new()),
        "F-14B".into(),
        Box::new(DcsControlCatalog::new(Default::default())),
    );
    let (shutdown, stop) = broadcast::channel(1);
    let task = tokio::spawn(serve_http_listener(
        listener,
        Arc::new(RwLock::new(ReadOnly)),
        world.clone(),
        stream,
        Arc::new(AtomicBool::new(false)),
        stop,
        Some(Arc::from("radio-secret")),
    ));
    let mut query = json!({"version":1,"call_id":"history","binding":original,"query":{"kind":"radio","scope":{"current":true},"sender_id":null,"receiver_id":null,"after_sequence":null,"before_sequence":null,"cursor":null}});
    assert_eq!(
        post(addr, "/v1/context/query", query.clone(), false)
            .await
            .0,
        401
    );
    let (status, first) = post(addr, "/v1/context/query", query.clone(), true).await;
    assert_eq!(status, 200);
    validate("queryResult", &first);
    assert_eq!(first["data"]["high_watermark"], 31);
    assert_eq!(
        first["data"]["records"][0]["text_state"],
        "omitted_oversize"
    );
    assert!(first["data"]["records"][0]["text"].is_null());
    assert!(first["data"]["records"].as_array().unwrap().len() < 10); // actual envelope byte limit
    assert!(first["next_cursor"].is_string());
    let mut seen = first["data"]["records"].as_array().unwrap().clone();
    let token = first["next_cursor"].clone();
    {
        let mut model = world.write().await;
        model.context.player_changed(Some("rio"));
        model.withdraw_context(false);
        capture(&mut model, "new live capture above H");
    }
    let mut next = token.clone();
    while !next.is_null() {
        query["query"]["cursor"] = next;
        let (status, page) = post(addr, "/v1/context/query", query.clone(), true).await;
        assert_eq!(status, 200);
        validate("queryResult", &page);
        assert_eq!(page["data"]["high_watermark"], 31);
        seen.extend(page["data"]["records"].as_array().unwrap().clone());
        next = page["next_cursor"].clone();
    }
    assert_eq!(seen.len(), 31);
    assert!(seen
        .windows(2)
        .all(|r| r[0]["capture_sequence"].as_u64() > r[1]["capture_sequence"].as_u64()));
    query["query"]["cursor"] = token.clone();
    query["query"]["sender_id"] = json!("vaicom:99");
    assert_eq!(
        post(addr, "/v1/context/query", query.clone(), true).await.0,
        400
    );
    query["query"]["sender_id"] = Value::Null;
    query["query"]["cursor"] = json!("forged");
    let expired = post(addr, "/v1/context/query", query.clone(), true).await;
    assert_eq!(expired.0, 410);
    assert!(expired.1["data"].is_null());
    let mut sync = json!({"version":1,"binding":original,"resume":null,"cursor":null});
    assert_eq!(
        post(addr, "/v1/context/radio-sync", sync.clone(), false)
            .await
            .0,
        401
    );
    let (status, replay) = post(addr, "/v1/context/radio-sync", sync.clone(), true).await;
    assert_eq!(status, 200);
    validate("radioSyncResponse", &replay);
    assert_eq!(replay["data"]["records"][0]["capture_sequence"], 1);
    sync["resume"] = json!({"core_instance_id":"old-core","capture_sequence":9999});
    let restarted = post(addr, "/v1/context/radio-sync", sync.clone(), true).await;
    assert_eq!(restarted.0, 200);
    assert!(restarted.1["data"]["coverage"]
        .as_array()
        .unwrap()
        .contains(&json!("core_restarted")));
    sync["extra"] = json!(true);
    assert_eq!(
        post(addr, "/v1/context/radio-sync", sync, true).await.0,
        400
    );
    query["query"]["cursor"] = Value::Null;
    query["version"] = json!(2);
    assert_eq!(
        post(addr, "/v1/context/query", query.clone(), true).await.0,
        426
    );
    query["version"] = json!(1);
    {
        let mut model = world.write().await;
        model
            .context
            .unknown(kiki_core::mission_context::LifecycleReason::SourceLost);
        model.withdraw_context(true);
    }
    assert_eq!(
        post(addr, "/v1/context/query", query.clone(), true).await.0,
        409
    );
    query["binding"] =
        serde_json::to_value(world.read().await.context.lifecycle.binding()).unwrap();
    query["query"]["scope"] = json!({"mission_id":original.mission_id});
    let historical = post(addr, "/v1/context/query", query.clone(), true).await;
    assert_eq!(historical.0, 200);
    assert!(!historical.1["data"]["records"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(historical.1["data"]["coverage"]
        .as_array()
        .unwrap()
        .contains(&json!("source_unavailable")));
    {
        let mut model = world.write().await;
        model.context.active("E2", Some("pilot"));
        model.withdraw_context(true);
        capture(&mut model, "new occurrence");
    }
    query["binding"] =
        serde_json::to_value(world.read().await.context.lifecycle.binding()).unwrap();
    query["query"]["scope"] = json!({"current":true});
    let current = post(addr, "/v1/context/query", query, true).await;
    assert_eq!(current.0, 200);
    assert_eq!(current.1["data"]["records"].as_array().unwrap().len(), 1);
    shutdown.send(()).unwrap();
    task.await.unwrap();
}
