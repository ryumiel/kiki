use super::*;
use std::cell::RefCell;
use std::net::{Ipv4Addr, TcpListener};

#[test]
fn start_status_rejects_a_protected_replacement() {
    let mut status = serde_json::json!({
        "type": "status", "version": 1, "state": "ready",
        "provider": "deterministic", "roster": "standalone",
        "instance": "0123456789abcdef0123456789abcdef", "address": "127.0.0.1:5151"
    });
    assert!(standalone_ready(&serde_json::to_vec(&status).unwrap()).is_ok());
    status["profile"] = serde_json::json!("protected");
    for provider in ["deterministic", "openai", "grok"] {
        status["provider"] = serde_json::json!(provider);
        assert!(standalone_ready(&serde_json::to_vec(&status).unwrap()).is_err());
    }
}

#[tokio::test]
async fn stop_accepts_only_the_exact_standalone_preview() {
    for roster in [
        "Connected clients: none\n",
        "Connected clients:\n  Unpaired voice attachment (18446744073709551615)\n",
        "Connected clients:\n  Frontend [iPhone] (1)\n  Integration · PC (3)\n",
    ] {
        let message = format!("{IMPACT}\n{roster}{PROMPT}");
        let text = read_preview(&mut message.as_bytes()).await.unwrap();
        assert!(text.contains(roster));
    }
    for message in [
        format!("{IMPACT}\nConnected clients: none\n"),
        format!("{IMPACT}\nConnected clients:\n  Frontend (1)\n  Integration (1)\n{PROMPT}"),
        format!("{IMPACT}\nConnected clients:\n  Unpaired voice attachment (01)\n{PROMPT}"),
        format!("{}]", "x".repeat(PREVIEW_LIMIT as usize)),
    ] {
        assert!(read_preview(&mut message.as_bytes()).await.is_err());
    }
}

async fn fixture(binary: &Path) -> io::Result<Ready> {
    let reservation = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let address = reservation.local_addr()?;
    drop(reservation);
    succeeded(
        command(binary, "start")
            .args(["-listen", &address.to_string()])
            .output(),
    )
    .await?;
    let ready = status(binary).await?;
    if ready.address != address {
        return Err(io::Error::other("Local Rio is not the fixture"));
    }
    Ok(ready)
}

#[tokio::test]
async fn trailing_output_and_early_eof_cannot_be_confirmed() {
    for suffix in ["Rio stopped.\n", ""] {
        let (mut writer, reader) = tokio::io::duplex(1024);
        let preview = format!("{IMPACT}\nConnected clients: none\n{PROMPT}{suffix}");
        writer.write_all(preview.as_bytes()).await.unwrap();
        drop(writer);
        let mut output = BufReader::new(reader);
        read_preview(&mut output).await.unwrap();
        assert!(ensure_waiting(&mut output).await.is_err());
    }
}

#[tokio::test]
async fn stop_preview_keeps_the_selected_instance_and_rejects_replacements() {
    const FIRST: &str = "0123456789abcdef0123456789abcdef";
    const REPLACEMENT: &str = "1123456789abcdef0123456789abcdef";
    for (selected, initial, after, want_open, want_success) in [
        (Some(FIRST), FIRST, FIRST, true, true),
        (None, FIRST, FIRST, true, true),
        (Some(FIRST), REPLACEMENT, REPLACEMENT, false, false),
        (Some(FIRST), FIRST, REPLACEMENT, true, false),
        (None, FIRST, REPLACEMENT, true, false),
    ] {
        let observations = RefCell::new(vec![after, initial]);
        let events = RefCell::new(Vec::new());
        let preview = bind_stop_preview(
            selected,
            || async {
                events.borrow_mut().push("status");
                let instance = observations.borrow_mut().pop().unwrap();
                stop_instance(&serde_json::to_vec(&serde_json::json!({
                    "type": "status", "version": 1, "state": "ready",
                    "provider": "deterministic", "roster": "standalone",
                    "instance": instance, "address": "0.0.0.0:5151", "profile": "existing-profile"
                })).unwrap())
            },
            || async {
                events.borrow_mut().push("preview");
                Ok(())
            },
        )
        .await;
        assert_eq!(preview.is_ok(), want_success);
        assert_eq!(
            events.into_inner(),
            if want_open {
                vec!["status", "preview", "status"]
            } else {
                vec!["status"]
            }
        );
        if let Ok(((), instance)) = preview {
            assert_eq!(instance, FIRST);
        }
    }
}

#[tokio::test]
#[ignore = "requires a built deterministic CLI and an unused same-user endpoint"]
async fn cli_preview_cancel_confirm_and_replacement() -> io::Result<()> {
    let binary = PathBuf::from(
        std::env::var_os("KIKI_TEST_RIO_LIFECYCLE_EXE")
            .expect("set KIKI_TEST_RIO_LIFECYCLE_EXE to the native deterministic CLI fixture"),
    );
    assert!(binary.is_absolute() && binary.is_file());
    assert!(!bounded(command(&binary, "status").output())
        .await?
        .status
        .success());

    let original = fixture(&binary).await?;
    let exercise = exercise_original(&binary, &original).await;
    fixture_preview(&binary, &original).await?.confirm().await?;
    let stale = exercise?;

    let replacement = fixture(&binary).await?;
    let rejected = stale.confirm().await.is_err();
    let observed = status(&binary).await;
    fixture_preview(&binary, &replacement)
        .await?
        .confirm()
        .await?;
    assert!(rejected);
    assert_eq!(observed?.instance, replacement.instance);
    assert_ne!(replacement.instance, original.instance);
    Ok(())
}

async fn exercise_original(binary: &Path, original: &Ready) -> io::Result<StopPreview> {
    let voice = attach_fixture_voice(original).await?;
    let canceled = fixture_preview(binary, original).await?;
    let roster_displayed =
        canceled.text.contains("Unpaired voice attachment") && canceled.text.contains(IMPACT);
    drop(canceled);
    drop(voice);
    if !roster_displayed {
        return Err(io::Error::other("Fixture roster was not displayed"));
    }

    // An explicit listen makes the CLI reuse this exact fixture configuration.
    succeeded(
        command(binary, "start")
            .args(["-listen", &original.address.to_string()])
            .output(),
    )
    .await?;
    bounded(async {
        loop {
            let preview = fixture_preview(binary, original).await?;
            if preview.text.contains("Connected clients: none") {
                return Ok(preview);
            }
            drop(preview);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
}

async fn fixture_preview(binary: &Path, expected: &Ready) -> io::Result<StopPreview> {
    StopPreview::open_selected(binary, Some(&expected.instance)).await
}

async fn attach_fixture_voice(ready: &Ready) -> io::Result<BufReader<tokio::net::TcpStream>> {
    bounded(async {
        let mut voice = BufReader::new(tokio::net::TcpStream::connect(ready.address).await?);
        voice
            .write_all(b"{\"type\":\"hello\",\"request_id\":1,\"version\":3}\n")
            .await?;
        let mut reply = String::new();
        voice.read_line(&mut reply).await?;
        let reply: serde_json::Value = serde_json::from_str(&reply)?;
        if reply["type"] != "hello_reply" {
            return Err(io::Error::other("Fixture voice client was not admitted"));
        }
        Ok(voice)
    })
    .await
}
