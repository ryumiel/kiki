//! Private Frontend subprocess for the protected Windows file-audio run.
use super::*;
use crate::desktop_rio_profile::{enroll_file_audio_profile, setup_file_audio_profile};
use crate::native_media::file_audio;
use std::io::{self, BufRead};
use std::net::SocketAddr;
use std::path::PathBuf;
use zeroize::Zeroizing;

fn bounded<T>(budget: Duration, future: impl std::future::Future<Output = T>) -> T {
    tauri::async_runtime::block_on(async {
        tokio::time::timeout(budget, future)
            .await
            .expect("Frontend fixture event timed out")
    })
}

fn events() -> &'static file_audio::Events {
    &file_audio::device().expect("installed file devices").events
}

fn emit(event: Value) {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "\n{event}").expect("write Frontend event");
    stdout.flush().expect("flush Frontend event");
}

#[test]
#[ignore = "run only as an owned child of the Frontend file-audio runner"]
fn file_audio_frontend_driver() {
    let _guard = crate::native_media::TEST_MEDIA_LOCK.lock();
    let root = PathBuf::from(std::env::var_os("KIKI_FILE_AUDIO_FRONTEND").expect("owned profile"));
    let address: SocketAddr = std::env::var("KIKI_FILE_AUDIO_ADDRESS")
        .expect("loopback Rio address")
        .parse()
        .expect("numeric address");
    let label = std::env::var("KIKI_FILE_AUDIO_LABEL").expect("Frontend label A or B");
    assert!(root.is_absolute() && root.file_name().unwrap() == label.as_str());
    assert!(label == "A" || label == "B");
    assert!(address.ip().is_loopback() && address.port() != 0);
    assert!(root.join("file-audio-profile").is_file());
    let profile = root.join("pairing");
    let reuse =
        setup_file_audio_profile(&profile).expect("read dedicated Frontend pairing profile");

    let stdin = io::stdin();
    let mut lines = stdin.lock().lines();
    emit(json!({"event": "profile", "reuse": reuse}));
    if !reuse {
        let invite = Zeroizing::new(
            lines
                .next()
                .expect("invitation line")
                .expect("read invitation"),
        );
        enroll_file_audio_profile(&profile, address, &invite, &format!("File Audio {label}"))
            .expect("protected Frontend enrollment");
        emit(json!({"event": "enrolled"}));
    }

    if std::env::var_os("KIKI_FILE_AUDIO_INTEGRATION").is_some() {
        let control = kiki_runtime::protected_rio_transport::ConversationRestart::default();
        let connector = crate::integration_protected_rio::profile_connector(Some(profile), address);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let (mic, commands) = tokio::sync::mpsc::channel(1);
        let driver = runtime.spawn(kiki_runtime::ptt::event_loop::integration_general_fixture(
            connector,
            control.clone(),
            commands,
        ));
        for line in lines {
            let line = line.unwrap();
            if line == "quit" {
                break;
            }
            if matches!(line.as_str(), "select" | "restart" | "press" | "release") {
                runtime.block_on(async {
                    tokio::time::timeout(Duration::from_secs(4), async {
                        match line.as_str() {
                            "select" => control.select_voice().unwrap().await.unwrap(),
                            "restart" => control.restart_conversation().unwrap().await.unwrap(),
                            _ => {
                                let (ack, done) = oneshot::channel();
                                mic.send((line == "press", ack)).await.unwrap();
                                done.await.unwrap();
                            }
                        }
                    })
                    .await
                    .unwrap()
                });
                emit(json!({"event":line,"ok":true}));
                continue;
            }
            let editor = runtime.block_on(async {
                for _ in 0..200 {
                    if let Some(editor) = control.general_editor() {
                        return editor;
                    }
                    if driver.is_finished() {
                        panic!("Integration connection ended");
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                panic!("Integration editor not ready")
            });
            settings_request(editor, &line);
        }
        driver.abort();
        return;
    }
    let output = PathBuf::from(std::env::var_os("KIKI_FILE_AUDIO_PCM").expect("owned sink"));
    assert_eq!(output.parent(), Some(root.as_path()));
    file_audio::install(root.join("input.wav"), output).expect("install file devices");
    let endpoint = Endpoint::ProtectedV4(address, profile);
    let client = crate::client::ClientState::transport_fixture(endpoint.label());
    let mut initial = client.snapshot();
    initial.selected_input = Some(file_audio::INPUT.into());
    initial.selected_output = Some(file_audio::OUTPUT.into());
    let snapshot = Arc::new(SnapshotSource::new(initial));
    let _observation = crate::client_state::Observation::new(&snapshot);
    let prompt_source: Option<PromptSource> = std::env::var_os("KIKI_FILE_AUDIO_GENERAL_PREFS")
        .is_some()
        .then(|| -> PromptSource {
            Arc::new(|mode| {
                let general = json!({"user_profile":"Snapshot A prefers brief answers."});
                Ok(match mode {
                    None => Some(json!({"general":general, "dcs":{}})),
                    Some(ConversationMode::General) => Some(general),
                    _ => None,
                })
            })
        });
    let owned_general_start = prompt_source.is_some();
    let worker = Arc::new(
        ClientTransport::try_spawn(endpoint.clone(), Arc::clone(&snapshot), prompt_source)
            .expect("spawn protected Frontend transport"),
    );
    client.set_transport_fixture(Arc::clone(&worker));
    let mut private_owner = None;
    let mut markdown_owner = None;
    let mut base_identity = None;

    for line in lines {
        let operation = line.expect("read Frontend command");
        if operation.starts_with("settings ") {
            let editor = bounded(Duration::from_secs(5), client.general_editor())
                .expect("Frontend editor ready");
            settings_request(editor, &operation);
            continue;
        }
        if let Some(op) = operation.strip_prefix("base ") {
            base_definition_request(&worker, &snapshot, op, &mut base_identity);
            continue;
        }
        if let Some(payload) = operation.strip_prefix("private-task ") {
            let requested = serde_json::from_str(payload).expect("valid private task fixture");
            let owner = private_owner
                .get_or_insert_with(|| client.private_task_owner().expect("authorized task owner"));
            let result =
                tauri::async_runtime::block_on(client.client_private_task(owner, requested));
            emit(json!({
                "event": "private-task", "ok": result.is_ok(),
                "error": result.as_ref().err().map(|error| &error.message),
                "result": result.ok(),
            }));
            continue;
        }
        if let Some(payload) = operation.strip_prefix("markdown ") {
            let requested = serde_json::from_str(payload).expect("valid Markdown inspector action");
            let owner = client
                .private_task_owner()
                .expect("authorized Markdown owner");
            let result =
                tauri::async_runtime::block_on(client.markdown_inspector(&owner, requested));
            markdown_owner = Some(owner);
            emit(json!({
                "event": "markdown", "ok": result.is_ok(),
                "error": result.as_ref().err().map(|error| &error.message),
                "result": result.ok(),
            }));
            continue;
        }
        if operation == "markdown-stale" {
            let owner = markdown_owner.as_ref().expect("previous Markdown owner");
            let result = tauri::async_runtime::block_on(client.markdown_inspector(
                owner,
                kiki_desktop_contracts::markdown_inspector::MarkdownInspectorAction::Inspect,
            ));
            emit(json!({"event":"markdown-stale","ok":result.is_err()}));
            continue;
        }
        if operation == "private-task-recover" {
            let previous = private_owner.take().expect("previous private owner");
            client
                .reconnect_protected_fixture(endpoint.clone(), &root.join("endpoint.txt"))
                .expect("recover the protected attachment");
            let deadline = Instant::now() + Duration::from_secs(4);
            let current = loop {
                if let Ok(owner) = client.private_task_owner() {
                    break owner;
                }
                assert!(
                    Instant::now() < deadline,
                    "successor did not acquire a private owner scope"
                );
                bounded(
                    deadline.saturating_duration_since(Instant::now()),
                    events().changed.notified(),
                );
            };
            let stale = tauri::async_runtime::block_on(client.client_private_task(
                &previous,
                client_private_task::Operation::Status { sequence: 1 },
            ));
            assert!(stale.is_err(), "a retired scope reached the successor");
            private_owner = Some(current);
            emit(json!({"event":"private-task-recover","ok":true}));
            continue;
        }
        if operation.starts_with("workspace ") {
            let result = workspace_request(&worker, &snapshot, &operation);
            emit(json!({
                "event": "workspace", "ok": result.is_ok(),
                "error": result.as_ref().err().map(|error| &error.message),
                "result": result.ok(),
            }));
            continue;
        }
        if let Some(payload) = operation.strip_prefix("activity ") {
            let requested =
                serde_json::from_str(payload).expect("valid Frontend activity operation");
            let conversation = snapshot
                .lock()
                .shared_conversation_id
                .clone()
                .expect("shared conversation");
            let (reply, receive) = oneshot::channel();
            worker
                .send(Command::Activity(
                    snapshot.attachment_epoch(),
                    conversation,
                    requested,
                    reply,
                ))
                .expect("submit Frontend activity command");
            let result = bounded(Duration::from_secs(10), receive)
                .expect("Frontend activity channel closed");
            emit(json!({"event": "activity", "ok": result.is_ok(), "result": result.ok()}));
            continue;
        }
        let (tx, rx) = oneshot::channel();
        let result = match operation.as_str() {
            "snapshot" => Ok(snapshot.lock().clone()),
            "observe" => {
                bounded(Duration::from_secs(5), events().changed.notified());
                Ok(snapshot.lock().clone())
            }
            "memory-load" | "memory-replace" => {
                events().refresh.notify_one();
                bounded(Duration::from_secs(60), async {
                    events().captured.notified().await;
                    if operation == "memory-replace" {
                        events().replaced.notified().await;
                    }
                });
                Ok(snapshot.lock().clone())
            }
            "memory-persisted" => {
                bounded(Duration::from_secs(60), events().persisted.notified());
                Ok(snapshot.lock().clone())
            }
            "start" if owned_general_start => {
                let (reserve, token) = oneshot::channel();
                worker
                    .send(Command::OwnedReserve(OwnedEffectKind::Start, reserve))
                    .expect("reserve native General Start");
                let token = token
                    .blocking_recv()
                    .expect("native reservation channel")
                    .expect("native reservation");
                let (begin, result) = oneshot::channel();
                worker
                    .send(Command::OwnedBegin(token, begin))
                    .expect("begin native General Start");
                result
                    .blocking_recv()
                    .expect("native Start channel")
                    .map(|()| snapshot.lock().clone())
            }
            "start" | "end" | "press" | "release" | "select" => {
                let command = match operation.as_str() {
                    "start" => Command::Start(tx),
                    "end" => Command::End(Some(tx)),
                    "press" => Command::Ptt(true, tx),
                    "release" => Command::Ptt(false, tx),
                    "select" => {
                        let conversation = snapshot
                            .lock()
                            .shared_conversation_id
                            .clone()
                            .expect("select requires a conversation");
                        Command::SelectVoice(snapshot.attachment_epoch(), conversation, tx)
                    }
                    _ => unreachable!(),
                };
                worker.send(command).expect("submit Frontend command");
                bounded(Duration::from_secs(10), rx).expect("Frontend worker closed command")
            }
            _ => panic!("unknown Frontend file-audio command"),
        };
        let current = snapshot.lock().clone();
        emit(json!({
            "event": operation,
            "ok": result.is_ok(),
            "error": result.err().map(|error| error.message),
            "snapshot": current,
            "media": file_audio::device().expect("installed file devices").report(),
        }));
    }
    drop(worker);
}

fn settings_request(editor: general_settings::Editor, line: &str) {
    let update = serde_json::from_str(line.strip_prefix("settings ").unwrap()).unwrap();
    let reply = bounded(
        Duration::from_secs(5),
        editor.request(&editor.target, update),
    )
    .expect("Rio reply");
    emit(json!({"event":"settings","ok":true,"reply":reply}));
}

fn base_definition_request(
    worker: &ClientTransport,
    snapshot: &SnapshotSource,
    op: &str,
    identity: &mut Option<client_base_definition::Identity>,
) {
    use client_base_definition::{Definition, Identity, Operation, StatusTool};
    let epoch = snapshot.attachment_epoch();
    let conversation = snapshot
        .lock()
        .shared_conversation_id
        .clone()
        .expect("shared conversation");
    if op == "observations" {
        let (reply, receive) = oneshot::channel();
        worker
            .send(Command::BaseObservations(epoch, conversation, reply))
            .expect("request base observations");
        let result = receive
            .blocking_recv()
            .expect("base observation channel")
            .expect("read base observations");
        emit(json!({"event":"base", "observations":result}));
        return;
    }
    let (reply, receive) = oneshot::channel();
    let empty = Definition {
        instructions: String::new(),
        status_tools: vec![],
        source_snapshot: None,
    };
    let requested = match op {
        "status" => Operation::Status,
        "empty" => Operation::Register(empty),
        "replace-a" | "replace-b" => Operation::Replace {
            expected: identity.clone().expect("registered definition"),
            definition: Definition {
                instructions: String::new(),
                status_tools: vec![StatusTool {
                    name: "workspace_status".into(),
                    description: "Read conversation status".into(),
                }],
                source_snapshot: None,
            },
        },
        "general-b" => Operation::General {
            expected: identity.clone(),
        },
        "retire" => Operation::Retire(identity.clone().expect("registered definition")),
        _ => panic!("unknown base fixture operation"),
    };
    worker
        .send(Command::BaseDefinition(
            epoch,
            conversation,
            requested,
            reply,
        ))
        .expect("submit base definition");
    let result = receive
        .blocking_recv()
        .expect("base definition reply channel");
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            emit(json!({"event":"base", "ok":false, "error":error.message}));
            return;
        }
    };
    if let (Some(incarnation), Some(revision)) =
        (result["incarnation"].as_str(), result["revision"].as_str())
    {
        *identity = Some(Identity {
            incarnation: incarnation.to_owned(),
            revision: revision.to_owned(),
        });
    }
    emit(json!({"event":"base", "ok":true, "result":result}));
}

fn workspace_request(
    worker: &ClientTransport,
    snapshot: &SnapshotSource,
    command: &str,
) -> Result<Value, DesktopCommandError> {
    use client_activity_transport::{Module, Operation};
    let (_, operation) = command.split_once(' ').expect("workspace operation");
    let module = operation.strip_prefix("install ").map(|id| {
        let (calls, inbox) = mpsc::sync_channel::<client_activity_transport::Invocation>(2);
        thread::spawn(move || {
            for call in inbox {
                assert_eq!(call.capability_id, "workspace-status");
                assert_eq!(call.arguments, json!({}));
                call.result.send(Some(json!({"status":"clean fixture"}))).expect("return the fixture result");
                emit(json!({"event": "workspace-invocation", "call_id": call.call_id}));
                events().changed.notify_one();
            }
        });
        Module {
            id: id.to_owned(),
            revision: "1234567890abcdef1234567890abcdef".to_owned(),
            instructions: "Report the published workspace status.".to_owned(),
            capabilities: vec![json!({
                "id":"workspace-status", "readOnly":true,
                "tool":{"type":"function", "name":"workspace_status", "description":"Read the workspace fixture status.",
                     "parameters":{"type":"object", "properties":{}, "required":[], "additionalProperties":false}}
            })],
            calls,
        }
    });
    let deadline = Instant::now() + Duration::from_secs(7);
    let mut module = module;
    loop {
        let value = match operation {
            "register" => Operation::Register,
            "select" => Operation::Select,
            "start" => Operation::Start,
            "context" => Operation::Context {
                revision: 1,
                detail: "clean fixture".to_owned(),
            },
            "end" => Operation::End,
            "training-start" | "training-end" => {
                let revision = snapshot
                    .lock()
                    .shared_activity
                    .as_ref()
                    .expect("current Training view")
                    .activity_revision
                    .to_string();
                let action = if operation == "training-start" {
                    activity::Operation::Start {
                        activity: activity::Activity::FlightTraining,
                        target: None,
                        activity_revision: revision,
                    }
                } else {
                    activity::Operation::End {
                        activity: activity::Activity::FlightTraining,
                        activity_revision: revision,
                    }
                };
                let conversation = snapshot
                    .lock()
                    .shared_conversation_id
                    .clone()
                    .expect("shared conversation");
                let (reply, receive) = oneshot::channel();
                worker.send(Command::Activity(
                    snapshot.attachment_epoch(),
                    conversation,
                    action,
                    reply,
                ))?;
                return bounded(deadline.saturating_duration_since(Instant::now()), receive)
                    .expect("Activity command closed")
                    .map(|view| json!({"result":"ok","snapshot":view}));
            }
            _ => Operation::Install(module.take().expect("valid workspace command")),
        };
        let conversation = snapshot
            .lock()
            .shared_conversation_id
            .clone()
            .expect("shared conversation");
        let (reply, receive) = oneshot::channel();
        worker.send(Command::ClientActivity(
            snapshot.attachment_epoch(),
            conversation,
            value,
            reply,
        ))?;
        let reply = bounded(deadline.saturating_duration_since(Instant::now()), receive)
            .expect("Frontend workspace command closed");
        if !(Instant::now() < deadline && operation == "register" && reply.is_err()) {
            return reply;
        }
        bounded(
            deadline.saturating_duration_since(Instant::now()),
            events().published.notified(),
        );
    }
}
