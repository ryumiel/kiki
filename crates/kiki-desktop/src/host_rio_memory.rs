//! Read one local service's immutable Memory startup report on demand.
#[cfg(windows)]
use crate::integration_rio::{native::Connection, wire};
#[cfg(target_os = "macos")]
use crate::{managed_darwin, managed_rio_wire as wire};
use serde::{Deserialize, Serialize};
use std::{io, time::Duration};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Outcome {
    id: String,
    code: Code,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Code {
    LocalOnly,
    SyncFailed,
    OriginUnavailable,
    Diverged,
    LocalAhead,
    UpToDate,
    Pulled,
    BranchMismatch,
    DirtyCheckout,
    CheckoutBlocked,
    Held,
    Timeout,
    Cancelled,
    Unavailable,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(rename = "type")]
    kind: String,
    version: u8,
    instance: String,
    state: String,
    results: Vec<Outcome>,
}

#[derive(Serialize)]
pub(super) struct Report {
    instance: String,
    results: Option<Vec<Outcome>>,
}

async fn read_report<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut BufReader<S>,
) -> io::Result<Report> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidData);
    let (ready, _) = wire::inspect_managed(stream, true).await?;
    let instance = ready.ok_or_else(invalid)?.instance;
    let request = serde_json::json!({"type":"memorystartup","version":1,"instance":instance});
    wire::write_frame(stream, &request).await?;
    let mut rows: Vec<Outcome> = Vec::new();
    loop {
        let page: Page = wire::read_frame(stream).await?;
        if page.kind != "memorystartup"
            || page.version != 1
            || page.instance != instance
            || page.results.len() > 512
            || rows.len() + page.results.len() > 32768
        {
            return Err(invalid());
        }
        let count = page.results.len();
        for row in page.results {
            if !(1..=64).contains(&row.id.len())
                || !row
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
                || rows.last().is_some_and(|previous| previous.id >= row.id)
            {
                return Err(invalid());
            }
            rows.push(row);
        }
        match page.state.as_str() {
            "more" if count == 512 => continue,
            "complete" => {
                return Ok(Report {
                    instance,
                    results: Some(rows),
                })
            }
            "pending" if rows.is_empty() => {
                return Ok(Report {
                    instance,
                    results: None,
                })
            }
            _ => return Err(invalid()),
        }
    }
}

#[tauri::command]
pub(super) async fn host_rio_memory_startup() -> Result<Report, String> {
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        #[cfg(windows)]
        let mut control = Connection::open()?;
        #[cfg(windows)]
        let stream = &mut control.stream;
        #[cfg(target_os = "macos")]
        let (mut control, _) = managed_darwin::open_control()?;
        #[cfg(target_os = "macos")]
        let stream = &mut control;
        read_report(stream).await
    })
    .await;
    match result {
        Ok(Ok(report)) => Ok(report),
        _ => Err("Local Rio startup results are unavailable.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[tokio::test]
    async fn reads_only_a_complete_report_for_the_observed_process() {
        let instance = "123456789abcdeffedcba98765432100";
        for trial in [
            "complete",
            "wrong-instance",
            "extra",
            "unknown",
            "truncated",
        ] {
            let (client, server) = tokio::io::duplex(4096);
            let mut server = BufReader::new(server);
            let peer = async move {
                let status: Value = wire::read_frame(&mut server).await.unwrap();
                assert_eq!(status, json!({"type":"status","version":1}));
                wire::write_frame(
                    &mut server,
                    &json!({
                        "type":"status","version":1,"instance":instance,"state":"ready",
                        "address":"127.0.0.1:4321","listen":"127.0.0.1:0","provider":"openai",
                        "roster":"standalone","revision":"0","clients":[],
                        "impact":"Stopping Rio ends the conversation for everyone."
                    }),
                )
                .await
                .unwrap();
                let req: Value = wire::read_frame(&mut server).await.unwrap();
                assert_eq!(
                    req,
                    json!({"type":"memorystartup","version":1,"instance":instance})
                );
                let mut reply = json!({"type":"memorystartup","version":1,"instance":instance,
                    "state":"complete","results":[{"id":"guide","code":"sync_failed"},{"id":"notes","code":"unavailable"}]});
                match trial {
                    "wrong-instance" => {
                        reply["instance"] = json!("00000000000000000000000000000000")
                    }
                    "extra" => reply["results"][0]["path"] = json!("private"),
                    "unknown" => reply["results"][0]["code"] = json!("raw diagnostic"),
                    "truncated" => reply["state"] = json!("more"),
                    _ => {}
                }
                wire::write_frame(&mut server, &reply).await.unwrap();
            };
            let mut stream = BufReader::new(client);
            let (_, result) = tokio::join!(peer, read_report(&mut stream));
            if trial == "complete" {
                let report = result.unwrap();
                assert_eq!(report.instance, instance);
                assert_eq!(report.results.unwrap().len(), 2);
            } else {
                assert!(result.is_err(), "{trial}");
            }
        }
    }
}
