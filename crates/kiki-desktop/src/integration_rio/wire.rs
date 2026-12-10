use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{io, net::SocketAddr, time::Instant};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

const VERSION: u8 = 1;
const MAX_FRAME: u64 = 64 * 1024;
const IMPACT: &str = "Stopping Rio ends the conversation for everyone.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Client {
    pub(crate) id: String,
    pub(crate) label: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Ready {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    pub(crate) instance: String,
    state: String,
    pub(crate) address: String,
    pub(crate) listen: String,
    provider: String,
    #[serde(default, deserialize_with = "present_profile")]
    profile: Option<String>,
    #[serde(default, deserialize_with = "present_profile")]
    owner: Option<String>,
    roster: String,
    revision: String,
    pub(crate) clients: Vec<Client>,
    pub(crate) impact: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Unavailable {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    instance: String,
    state: String,
    roster: String,
    impact: String,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Status {
    Ready(Ready),
    Unavailable(Unavailable),
}

#[derive(Serialize)]
struct Request<'a> {
    #[serde(rename = "type")]
    kind: &'a str,
    version: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    instance: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    revision: Option<&'a str>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg(windows)]
struct Receipt {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    instance: String,
}

pub(super) async fn inspect<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
) -> io::Result<(Option<Ready>, Instant)> {
    inspect_managed(stream, false).await
}

pub(crate) async fn inspect_managed<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    allow_protected: bool,
) -> io::Result<(Option<Ready>, Instant)> {
    // Use a conservative expiry measured before asking Rio to create the preview.
    let requested_at = Instant::now();
    write_frame(
        stream,
        &Request {
            kind: "status",
            version: VERSION,
            instance: None,
            revision: None,
        },
    )
    .await?;
    let state = match read_frame::<_, Status>(stream).await? {
        Status::Ready(ready) if ready.is_valid() || (allow_protected && ready.is_protected()) => {
            Some(ready)
        }
        Status::Unavailable(status)
            if valid_status(
                &status.kind,
                status.version,
                &status.instance,
                &status.impact,
            ) && matches!(status.state.as_str(), "starting" | "stopping")
                && status.roster == "unavailable" =>
        {
            None
        }
        _ => return Err(invalid("Rio returned an incompatible service status")),
    };
    Ok((state, requested_at))
}

#[cfg(windows)]
pub(crate) async fn retire<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
    preview: &Ready,
) -> io::Result<()> {
    write_frame(
        stream,
        &Request {
            kind: "stop",
            version: VERSION,
            instance: Some(&preview.instance),
            revision: Some(&preview.revision),
        },
    )
    .await?;
    let receipt: Receipt = read_frame(stream).await?;
    if receipt.kind != "retired"
        || receipt.version != VERSION
        || receipt.instance != preview.instance
    {
        return Err(invalid(
            "Rio returned a retirement receipt for a different request",
        ));
    }
    let mut extra = [0];
    match stream.read(&mut extra).await {
        Ok(0) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(error) => Err(error),
        Ok(_) => Err(invalid("Rio sent data after its retirement receipt")),
    }
}

impl Ready {
    fn is_valid(&self) -> bool {
        self.profile.is_none()
            && self.owner.is_none()
            && matches!(self.provider.as_str(), "deterministic" | "openai")
            && self.valid_ready_shape()
    }

    fn is_protected(&self) -> bool {
        self.profile
            .as_deref()
            .is_some_and(crate::integration_protected_rio::valid_local_profile)
            && matches!(self.provider.as_str(), "deterministic" | "openai" | "grok")
            && self
                .owner
                .as_deref()
                .is_none_or(|owner| owner == "required" && self.provider == "openai")
            && self.valid_ready_shape()
    }

    #[cfg(windows)]
    pub(crate) fn matches_protected_target(
        &self,
        address: SocketAddr,
        profile: Option<&str>,
    ) -> bool {
        self.profile
            .as_deref()
            .is_some_and(|actual| profile.is_none_or(|expected| actual == expected))
            && self.address.parse::<SocketAddr>() == Ok(address)
    }

    fn valid_ready_shape(&self) -> bool {
        valid_status(&self.kind, self.version, &self.instance, &self.impact)
            && self.state == "ready"
            && endpoint(&self.address, true)
            && endpoint(&self.listen, false)
            && self.roster == "standalone"
            && self
                .revision
                .parse::<u64>()
                .is_ok_and(|value| value.to_string() == self.revision)
            && self.clients.len() <= 16
            && self.clients.iter().enumerate().all(|(index, c)| {
                bounded_text(&c.id, 20)
                    && bounded_text(&c.label, 128)
                    && !c
                        .label
                        .chars()
                        .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
                    && !self.clients[..index].iter().any(|other| other.id == c.id)
            })
    }
}

fn present_profile<'de, D: serde::Deserializer<'de>>(input: D) -> Result<Option<String>, D::Error> {
    String::deserialize(input).map(Some)
}

pub(crate) async fn inspect_protected<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
) -> io::Result<Ready> {
    write_frame(
        stream,
        &Request {
            kind: "status",
            version: VERSION,
            instance: None,
            revision: None,
        },
    )
    .await?;
    let ready: Ready = read_frame(stream).await?;
    if !ready.is_protected() {
        return Err(invalid("The local Rio service is not ready for pairing"));
    }
    Ok(ready)
}

fn valid_status(kind: &str, version: u8, instance: &str, impact: &str) -> bool {
    kind == "status"
        && version == VERSION
        && impact == IMPACT
        && instance.len() == 32
        && instance
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn endpoint(value: &str, bound: bool) -> bool {
    bounded_text(value, 255)
        && value
            .parse::<SocketAddr>()
            .is_ok_and(|address| address.ip().is_loopback() && (!bound || address.port() != 0))
}

fn bounded_text(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.chars().count() <= limit
}

pub(crate) async fn read_frame<S: AsyncRead + Unpin, T: DeserializeOwned>(
    stream: &mut BufReader<S>,
) -> io::Result<T> {
    let mut frame = Vec::new();
    let count = stream.take(MAX_FRAME).read_until(b'\n', &mut frame).await?;
    if count == 0 || frame.last() != Some(&b'\n') {
        return Err(invalid("Rio did not send a complete bounded frame"));
    }
    serde_json::from_slice(&frame).map_err(|_| invalid("Rio sent an invalid control frame"))
}

pub(crate) async fn write_frame<S: AsyncWrite + Unpin, T: Serialize>(
    stream: &mut S,
    request: &T,
) -> io::Result<()> {
    let mut frame = serde_json::to_vec(request).map_err(io::Error::other)?;
    frame.push(b'\n');
    stream.write_all(&frame).await
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
