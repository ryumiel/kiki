mod isolation;

use super::*;
use serde_json::{json, Value};
use tokio::io::{duplex, AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

const INSTANCE: &str = "109dba87d71be98cba841038ea4c3108";
const REPLACEMENT: &str = "209dba87d71be98cba841038ea4c3108";
const REVISION: &str = "18446744073709551615";

#[test]
fn launcher_search_stays_beside_integration_or_in_its_checkout() -> io::Result<()> {
    let checkout = tempfile::tempdir()?;
    let target = checkout.path().join("target").join("debug");
    let rio = checkout.path().join("kiki-rio");
    std::fs::create_dir_all(&target)?;
    std::fs::create_dir(&rio)?;
    let executable = target.join("kiki-integration.exe");
    let development = rio.join("kiki-rio.exe");
    let colocated = target.join("kiki-rio.exe");
    std::fs::write(&executable, [])?;
    std::fs::write(&development, [])?;
    assert_eq!(
        find_rio(&executable).unwrap_err().kind(),
        io::ErrorKind::NotFound
    );

    std::fs::write(checkout.path().join(".git"), b"gitdir: fixture")?;
    std::fs::write(checkout.path().join("Cargo.toml"), [])?;
    std::fs::write(rio.join("go.mod"), [])?;
    assert_eq!(find_rio(&executable)?, development);

    std::fs::write(&colocated, [])?;
    assert_eq!(find_rio(&executable)?, colocated);
    Ok(())
}

#[tokio::test]
async fn stop_uses_the_preview_identity_and_revision_on_the_same_stream() {
    let (client, server) = duplex(1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        send_preview(&mut server).await;
        assert_eq!(
            read_json(&mut server).await,
            json!({"type":"stop","version":1,"instance":INSTANCE,"revision":REVISION})
        );
        send_json(
            &mut server,
            json!({"type":"retired","version":1,"instance":INSTANCE}),
        )
        .await;
    });

    let mut stream = BufReader::new(client);
    let (ready, _) = wire::inspect_managed(&mut stream, false).await.unwrap();
    wire::retire(&mut stream, &ready.unwrap()).await.unwrap();
    peer.await.unwrap();
}

#[tokio::test]
async fn stop_requires_a_matching_receipt_followed_by_eof() {
    for (id, trailing) in [(REPLACEMENT, false), (INSTANCE, true)] {
        let (client, server) = duplex(1024);
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            send_preview(&mut server).await;
            assert_eq!(read_json(&mut server).await["instance"], INSTANCE);
            send_json(
                &mut server,
                json!({"type":"retired","version":1,"instance":id}),
            )
            .await;
            if trailing {
                server.write_all(b"x").await.unwrap();
            }
        });
        let mut stream = BufReader::new(client);
        let (ready, _) = wire::inspect_managed(&mut stream, false).await.unwrap();
        assert_eq!(
            wire::retire(&mut stream, &ready.unwrap())
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        peer.await.unwrap();
    }
}

#[tokio::test]
async fn openai_general_ready_status_is_accepted() {
    let (client, server) = duplex(1024);
    let peer = tokio::spawn(async move {
        let mut server = BufReader::new(server);
        assert_eq!(
            read_json(&mut server).await,
            json!({"type":"status","version":1})
        );
        send_json(&mut server, ready_status("openai")).await;
    });
    let (ready, _) = wire::inspect_managed(&mut BufReader::new(client), false)
        .await
        .unwrap();
    let ready = ready.unwrap();
    assert_eq!(ready.instance, INSTANCE);
    assert_eq!(ready.address, "127.0.0.1:58971");
    peer.await.unwrap();
}

#[tokio::test]
async fn legacy_management_rejects_protected_general_profiles() {
    for provider in ["deterministic", "openai", "grok"] {
        let (client, server) = duplex(1024);
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            assert_eq!(
                read_json(&mut server).await,
                json!({"type":"status","version":1})
            );
            let mut ready = ready_status(provider);
            ready["profile"] = json!("protected");
            send_json(&mut server, ready).await;
        });
        assert!(wire::inspect_managed(&mut BufReader::new(client), false)
            .await
            .is_err());
        peer.await.unwrap();
    }
}

#[tokio::test]
async fn protected_management_reuses_only_the_selected_profile_and_bound_address() {
    let address = "127.0.0.1:58971".parse().unwrap();
    for (target, profile, accepted) in [
        (address, "protected", true),
        (address, "different", false),
        ("127.0.0.1:58972".parse().unwrap(), "protected", false),
    ] {
        let (client, server) = duplex(1024);
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            assert_eq!(read_json(&mut server).await["type"], "status");
            let mut ready = ready_status("grok");
            ready["profile"] = json!("protected");
            ready["clients"] = json!([
                {"id":"1","label":"Integration · Flight PC"},
                {"id":"2","label":"Frontend · iPhone"}
            ]);
            send_json(&mut server, ready).await;
        });
        let (ready, _) = wire::inspect_managed(&mut BufReader::new(client), true)
            .await
            .unwrap();
        let ready = ready.unwrap();
        assert_eq!(ready.instance, INSTANCE);
        assert_eq!(ready.clients.len(), 2);
        assert_eq!(
            selected_ready(ready, Some((target, profile))).is_ok(),
            accepted
        );
        peer.await.unwrap();
    }
}

#[tokio::test]
async fn protected_stop_without_a_start_profile_confirms_the_held_roster() {
    for (address, profile, protected, accepted) in [
        (None, None, true, false),
        (None, None, false, true),
        (Some("127.0.0.1:58971"), None, true, true),
        (Some("127.0.0.1:58971"), Some("protected"), true, true),
        (Some("127.0.0.1:58971"), Some("other-profile"), true, false),
        (Some("127.0.0.1:58972"), None, true, false),
        (Some("192.168.1.5:58971"), None, true, false),
        (Some("127.0.0.1:58971"), None, false, false),
    ] {
        let target = address.map(|address| LaunchTarget {
            address: address.parse().unwrap(),
            local_profile: profile.map(str::to_owned),
        });
        let (client, server) = duplex(2048);
        let peer = tokio::spawn(async move {
            let mut server = BufReader::new(server);
            assert_eq!(read_json(&mut server).await["type"], "status");
            let mut ready = ready_status("deterministic");
            if protected {
                ready["profile"] = json!("protected");
            }
            ready["clients"] = json!([
                {"id": "1", "label": "Integration · Flight PC"},
                {"id": "2", "label": "Frontend · iPhone"}
            ]);
            send_json(&mut server, ready).await;
            if accepted {
                assert_eq!(
                    read_json(&mut server).await,
                    json!({"type":"stop","version":1,"instance":INSTANCE,"revision":REVISION})
                );
                send_json(
                    &mut server,
                    json!({"type":"retired","version":1,"instance":INSTANCE}),
                )
                .await;
            } else {
                let mut line = String::new();
                assert_eq!(server.read_line(&mut line).await.unwrap(), 0);
            }
        });
        let mut stream = BufReader::new(client);
        let preview = inspect_stop(&mut stream, target.as_ref()).await;
        assert_eq!(preview.is_ok(), accepted);
        if accepted {
            let (ready, _) = preview.unwrap();
            assert_eq!(ready.clients.len(), 2);
            wire::retire(&mut stream, &ready).await.unwrap();
        }
        drop(stream);
        peer.await.unwrap();
    }
}

async fn read_json(stream: &mut BufReader<DuplexStream>) -> Value {
    let mut line = String::new();
    stream.read_line(&mut line).await.unwrap();
    serde_json::from_str(&line).unwrap()
}

async fn send_json(stream: &mut BufReader<DuplexStream>, value: Value) {
    let frame = format!("{value}\n");
    stream.write_all(frame.as_bytes()).await.unwrap();
}

async fn send_preview(stream: &mut BufReader<DuplexStream>) {
    assert_eq!(
        read_json(stream).await,
        json!({"type":"status","version":1})
    );
    send_json(stream, ready_status("deterministic")).await;
}

fn ready_status(provider: &str) -> Value {
    json!({
        "type":"status", "version":1, "instance":INSTANCE, "state":"ready",
        "address":"127.0.0.1:58971", "listen":"127.0.0.1:0",
        "provider":provider, "roster":"standalone", "revision":REVISION,
        "clients":[{"id":"client-1","label":"Fixture"}],
        "impact":"Stopping Rio ends the conversation for everyone."
    })
}

#[tokio::test]
#[ignore = "requires a built Windows verification Rio CLI and a private namespace"]
async fn native_cli_start_reuse_cancel_stop_and_replacement() -> io::Result<()> {
    let binary = std::env::var_os("KIKI_TEST_RIO_LIFECYCLE_EXE")
        .map(PathBuf::from)
        .expect("set KIKI_TEST_RIO_LIFECYCLE_EXE to the built deterministic Rio executable");
    assert!(binary.is_absolute() && binary.is_file());
    if !matches!(Connection::open(), Err(error) if error.kind() == io::ErrorKind::NotFound) {
        return Err(io::Error::other(
            "Fixture requires an unused private endpoint",
        ));
    }

    let (listen, original) = launch_fixture(&binary).await?;
    let instance = original.ready.instance.clone();
    drop(original);
    let result = exercise_original(&binary, &listen, &instance).await;
    stop_fixture(&listen, &instance).await?;
    let stale = result?;

    let (_, replacement) = launch_fixture(&binary).await?;
    let replacement_id = replacement.ready.instance.clone();
    let stale_result = stale.confirm().await;
    let observed = preview_stop(None).await;
    replacement.confirm().await?;
    assert_ne!(replacement_id, instance);
    assert!(stale_result.is_err());
    assert_eq!(observed?.ready.instance, replacement_id);
    Ok(())
}

async fn launch_fixture(binary: &Path) -> io::Result<(String, StopPreview)> {
    let reservation = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
    let listen = reservation.local_addr()?.to_string();
    drop(reservation);
    launch_at(binary, &listen).await?;
    let preview = preview_stop(None).await?;
    if preview.ready.listen != listen || preview.ready.address != listen {
        return Err(io::Error::other(
            "Endpoint is not the fixture's exclusive listen address",
        ));
    }
    Ok((listen, preview))
}

async fn launch_at(binary: &Path, listen: &str) -> io::Result<()> {
    let mut command = start_command(binary);
    command.args(["-listen", listen]).stderr(Stdio::inherit());
    launch(command, &Mutex::new(false)).await
}

async fn exercise_original(binary: &Path, listen: &str, instance: &str) -> io::Result<StopPreview> {
    let reused = ensure_running(None, &Mutex::new(false), |_| None)
        .await
        .map_err(|error| io::Error::other(format!("{error:?}")))?;
    if reused.instance != instance {
        return Err(io::Error::other(
            "Integration did not reuse the fixture instance",
        ));
    }
    launch_at(binary, listen).await?;
    let voice = attach_fixture_voice(listen).await?;
    let canceled = preview_stop(None).await?;
    if canceled.ready.instance != instance || canceled.ready.clients.len() != 1 {
        return Err(io::Error::other(
            "Fixture Stop preview did not show the expected instance and roster",
        ));
    }
    drop(canceled);
    drop(voice);

    timed(IO_TIMEOUT, async {
        loop {
            let stale = preview_stop(None).await?;
            if stale.ready.instance != instance {
                return Err(io::Error::other(
                    "Fixture changed after the preview was canceled",
                ));
            }
            if stale.ready.clients.is_empty() {
                return Ok(stale);
            }
            drop(stale);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
}

async fn stop_fixture(listen: &str, instance: &str) -> io::Result<()> {
    let preview = preview_stop(None).await?;
    if preview.ready.address != listen || preview.ready.instance != instance {
        return Err(io::Error::other(
            "Refusing to stop a different fixture instance",
        ));
    }
    preview.confirm().await
}

async fn attach_fixture_voice(listen: &str) -> io::Result<BufReader<tokio::net::TcpStream>> {
    timed(IO_TIMEOUT, async {
        let mut voice = BufReader::new(tokio::net::TcpStream::connect(listen).await?);
        voice
            .write_all(b"{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n")
            .await?;
        let mut reply = String::new();
        voice.read_line(&mut reply).await?;
        let reply: Value = serde_json::from_str(&reply)?;
        if reply["type"] != "hello_reply" {
            return Err(io::Error::other("Fixture voice client was not admitted"));
        }
        Ok(voice)
    })
    .await
}

#[tokio::test]
async fn closing_refuses_to_spawn_the_launcher() {
    let command = Command::new("nonexistent-rio-launcher.exe");
    let error = launch(command, &Mutex::new(true)).await.unwrap_err();
    assert_eq!(error.to_string(), "Integration is closing");
}

#[test]
fn mismatched_race_ready_preserves_requested_port_diagnostics() {
    let protected = ("127.0.0.1:7202".parse().unwrap(), "protected");
    let ready_at = |address: &str| {
        let mut ready = ready_status("grok");
        ready["address"] = json!(address);
        ready["listen"] = json!(address);
        ready["profile"] = json!("protected");
        Ok(serde_json::from_value(ready).unwrap())
    };
    let other_ready = || ready_at("127.0.0.1:17202");
    let launcher_error = || io::Error::other("launcher did not confirm Start");

    for (observed, expected) in [
        (
            LocalRioPortConflict::CoreAudio,
            LocalRioPortConflict::CoreAudio,
        ),
        (
            LocalRioPortConflict::AddressInUse,
            LocalRioPortConflict::AddressInUse,
        ),
    ] {
        let result = recover_failed_start(launcher_error(), protected, other_ready(), |address| {
            assert_eq!(address, protected.0);
            Some(observed)
        });
        assert!(
            matches!(&result, Err(StartError::PortConflict { address, cause })
                if *address == protected.0 && *cause == expected),
            "unexpected race recovery outcome: {result:?}"
        );
    }

    let error =
        recover_failed_start(launcher_error(), protected, other_ready(), |_| None).unwrap_err();
    assert!(matches!(error, StartError::Other(original)
        if original.to_string() == launcher_error().to_string()));

    let reused = recover_failed_start(
        launcher_error(),
        protected,
        ready_at("127.0.0.1:7202"),
        |_| panic!("matching Ready already recovered the launch"),
    )
    .unwrap();
    assert_eq!(reused.instance, INSTANCE);
}
