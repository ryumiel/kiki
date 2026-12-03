//! Same-user pairing controls for both desktop app roles.
#[cfg(windows)]
use crate::integration_rio::{native::Connection, wire as managed_wire};
#[cfg(target_os = "macos")]
use crate::{managed_darwin, managed_rio_wire as managed_wire};
use serde::{Deserialize, Serialize};
use std::{collections::HashSet, future::Future, io, net::SocketAddr, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};

const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Serialize)]
struct Request<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    version: u8,
    instance: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LANReply {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    instance: String,
    result: String,
    #[serde(default)]
    address: Option<SocketAddr>,
}

impl LANReply {
    fn bound_address(&self) -> io::Result<Option<SocketAddr>> {
        match (self.result.as_str(), self.address) {
            ("enabled", Some(address)) if valid_lan(address) => Ok(Some(address)),
            ("disabled" | "unavailable", None) => Ok(None),
            _ => Err(invalid()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InvitationReply {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    instance: String,
    address: SocketAddr,
    code: String,
}

#[derive(Serialize)]
pub(super) struct Invitation {
    address: SocketAddr,
    code: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Installation {
    id: String,
    device: String,
    app: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListReply {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    instance: String,
    result: String,
    installations: Vec<Installation>,
}

#[derive(Serialize)]
pub(super) struct InstallationList {
    instance: String,
    installations: Vec<Installation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeReply {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    instance: String,
    result: String,
    id: String,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Local Rio pairing response could not be verified",
    )
}

fn response(kind: &str, version: u8, instance: &str, request: &Request<'_>) -> bool {
    kind == request.kind && version == request.version && instance == request.instance
}

fn valid_enrollment_handle(id: &str) -> bool {
    // Enrollment handles use canonical unpadded base64url for 16 bytes.
    id.len() == 22
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && id.ends_with(['A', 'Q', 'g', 'w'])
}

fn valid_text(label: &str) -> bool {
    (1..=128).contains(&label.len())
}

fn validate_code(code: &str) -> io::Result<()> {
    use crate::protected_rio::{short_enrollment::normalize_code, PairingError};
    match normalize_code(code) {
        Ok(_) => Ok(()),
        Err(error @ PairingError::RioUpdateRequired) => Err(io::Error::other(error)),
        Err(_) => Err(invalid()),
    }
}

fn valid_lan(address: SocketAddr) -> bool {
    address.port() != 0
        && match address {
            SocketAddr::V4(address) => address.ip().is_private(),
            SocketAddr::V6(address) => address.scope_id() == 0 && address.ip().is_unique_local(),
        }
}

async fn exchange<S, T>(
    stream: &mut BufReader<S>,
    kind: &str,
    expected: Option<&str>,
    id: Option<&str>,
    read: impl AsyncFnOnce(&mut BufReader<S>, &Request<'_>, &managed_wire::Ready) -> io::Result<T>,
) -> io::Result<T>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let ready = managed_wire::inspect_protected(stream).await?;
    if expected.is_some_and(|value| value != ready.instance) {
        return Err(io::Error::other(
            "Local Rio changed. Refresh its pairing list and try again.",
        ));
    }
    let request = Request {
        kind,
        version: 1,
        instance: &ready.instance,
        id,
    };
    managed_wire::write_frame(stream, &request).await?;
    read(stream, &request, &ready).await
}

async fn bounded<T>(action: impl Future<Output = io::Result<T>>) -> Result<T, String> {
    match tokio::time::timeout(TIMEOUT, action).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) if error.kind() == io::ErrorKind::Other => Err(error.to_string()),
        _ => Err("Local Rio pairing control is unavailable or unconfirmed.".into()),
    }
}

#[cfg(windows)]
type ControlStream = tokio::net::windows::named_pipe::NamedPipeClient;
#[cfg(target_os = "macos")]
type ControlStream = tokio::net::UnixStream;

async fn exchange_local<T>(
    kind: &str,
    expected: Option<&str>,
    id: Option<&str>,
    read: impl AsyncFnOnce(
        &mut BufReader<ControlStream>,
        &Request<'_>,
        &managed_wire::Ready,
    ) -> io::Result<T>,
) -> io::Result<T> {
    #[cfg(windows)]
    let mut control = Connection::open()?;
    #[cfg(windows)]
    let stream = &mut control.stream;
    #[cfg(target_os = "macos")]
    let (mut control, _) = managed_darwin::open_control()?;
    #[cfg(target_os = "macos")]
    let stream = &mut control;
    exchange(stream, kind, expected, id, read).await
}

#[tauri::command]
pub(super) async fn host_rio_pair_code() -> Result<Invitation, String> {
    bounded(async {
        let (lan, instance) =
            exchange_local("lanstatus", None, None, async |stream, request, _| {
                let reply: LANReply = managed_wire::read_frame(stream).await?;
                if !response(&reply.kind, reply.version, &reply.instance, request) {
                    return Err(invalid());
                }
                Ok((reply.bound_address()?, reply.instance))
            })
            .await?;
        exchange_local(
            "paircode",
            Some(&instance),
            None,
            async |stream, request, ready| {
                let reply: InvitationReply = managed_wire::read_frame(stream).await?;
                if !response(&reply.kind, reply.version, &reply.instance, request)
                    || ready.address.parse::<SocketAddr>().ok() != Some(reply.address)
                {
                    return Err(invalid());
                }
                validate_code(&reply.code)?;
                Ok(Invitation {
                    address: lan.unwrap_or(reply.address),
                    code: reply.code,
                })
            },
        )
        .await
    })
    .await
}

#[tauri::command]
pub(super) async fn host_rio_pair_list() -> Result<InstallationList, String> {
    bounded(async {
        exchange_local("pairlist", None, None, async |stream, request, _| {
            let reply: ListReply = managed_wire::read_frame(stream).await?;
            let mut seen = HashSet::new();
            if !response(&reply.kind, reply.version, &reply.instance, request)
                || reply.result != "listed"
                || !reply.installations.iter().all(|entry| {
                    valid_enrollment_handle(&entry.id)
                        && valid_text(&entry.device)
                        && valid_text(&entry.app)
                        && seen.insert(&entry.id)
                })
            {
                return Err(invalid());
            }
            Ok(InstallationList {
                instance: reply.instance,
                installations: reply.installations,
            })
        })
        .await
    })
    .await
}

#[tauri::command]
pub(super) async fn host_rio_pair_revoke(instance: String, id: String) -> Result<(), String> {
    if !valid_enrollment_handle(&id) {
        return Err("Refresh the pairing list and select an installation.".into());
    }
    bounded(async {
        exchange_local(
            "pairrevoke",
            Some(&instance),
            Some(&id),
            async |stream, request, _| {
                let reply: RevokeReply = managed_wire::read_frame(stream).await?;
                if !response(&reply.kind, reply.version, &reply.instance, request)
                    || Some(reply.id.as_str()) != request.id
                    || reply.result != "revoked"
                {
                    return Err(invalid());
                }
                Ok(())
            },
        )
        .await
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn add_client_surfaces_the_legacy_host_update_diagnostic() {
        use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};

        let mut legacy = [0u8; 56];
        legacy[7] = 1;
        let code = format!("kiki1.{}", URL_SAFE_NO_PAD.encode(legacy));
        assert_eq!(
            bounded(async { validate_code(&code) }).await.unwrap_err(),
            "Update the Rio host, then request a new eight-character pairing code."
        );
        assert!(validate_code("2345-ABCD").is_ok());
        assert_eq!(
            validate_code("invalid").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const INSTANCE: &str = "1234567890abcdef1234567890abcdef";

    async fn ready_peer(mut server: tokio::io::DuplexStream, next: bool) {
        let mut request = BufReader::new(&mut server);
        let value: serde_json::Value = managed_wire::read_frame(&mut request).await.unwrap();
        assert_eq!(value, serde_json::json!({"type":"status","version":1}));
        let ready = serde_json::json!({
            "type":"status","version":1,"instance":INSTANCE,"state":"ready",
            "address":"127.0.0.1:4321","listen":"127.0.0.1:0","provider":"grok",
            "profile":"fixture","roster":"standalone","revision":"0","clients":[],
            "impact":"Stopping Rio ends the conversation for everyone."
        });
        managed_wire::write_frame(&mut request, &ready)
            .await
            .unwrap();
        if next {
            let value: serde_json::Value = managed_wire::read_frame(&mut request).await.unwrap();
            assert_eq!(
                value,
                serde_json::json!({
                    "type":"pairrevoke","version":1,"instance":INSTANCE,
                    "id":"AAAAAAAAAAAAAAAAAAAAAA"
                })
            );
        } else {
            assert_eq!(request.read(&mut [0]).await.unwrap(), 0);
        }
    }

    #[test]
    fn unavailable_lan_allows_only_the_verified_local_address() {
        let mut reply = LANReply {
            kind: "lanstatus".into(),
            version: 1,
            instance: INSTANCE.into(),
            result: "unavailable".into(),
            address: None,
        };
        assert!(reply.bound_address().unwrap().is_none());
        reply.address = Some("192.168.1.2:4321".parse().unwrap());
        assert!(reply.bound_address().is_err());
        reply.result = "enabled".into();
        assert_eq!(reply.bound_address().unwrap(), reply.address);
    }

    #[tokio::test]
    async fn revoke_preflight_binds_the_displayed_instance() {
        for (expected, sends) in [
            (INSTANCE, true),
            ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", false),
        ] {
            let (client, server) = tokio::io::duplex(4096);
            let mut client = BufReader::new(client);
            let peer = tokio::spawn(ready_peer(server, sends));
            let sent = exchange(
                &mut client,
                "pairrevoke",
                Some(expected),
                Some("AAAAAAAAAAAAAAAAAAAAAA"),
                async |stream, _, _| {
                    stream.shutdown().await?;
                    Ok(())
                },
            )
            .await;
            assert_eq!(sent.is_ok(), sends);
            drop(client);
            peer.await.unwrap();
        }
    }
}
