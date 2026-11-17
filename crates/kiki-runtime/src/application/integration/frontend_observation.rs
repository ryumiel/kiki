//! Frontend's read-only use of the common Integration client.
use super::{administration, observation::DOMAIN};
use futures_util::future::BoxFuture;
use kiki_api::integration_admin::{Observation, ObservationStatus};
use kiki_core::paths::AppPaths;
use serde_json::{json, Value};
use tokio::sync::watch;
use uuid::Uuid;

#[derive(PartialEq, Eq)]
struct HistoryScope {
    runtime: String,
    core: String,
    mission: Option<String>,
}

fn history_scope(observation: &Observation) -> Option<HistoryScope> {
    if observation.status != ObservationStatus::Current {
        return None;
    }
    let projection = observation.projections.get(DOMAIN)?;
    Some(HistoryScope {
        runtime: projection.runtime_instance_id.clone()?,
        core: projection
            .state
            .get("core_instance_id")?
            .as_str()?
            .to_owned(),
        mission: projection
            .state
            .get("mission_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

pub async fn observe_dcs(
    paths: &AppPaths,
    target: Uuid,
    mut selection: watch::Receiver<Option<Uuid>>,
    token: Uuid,
    mut send: impl FnMut(Value) -> bool + Send,
) -> Result<(), String> {
    let cancelled = async {
        let _ = selection.wait_for(|current| *current != Some(token)).await;
    };
    tokio::pin!(cancelled);
    let client = tokio::select! {
        biased;
        _ = &mut cancelled => return Ok(()),
        client = administration::connect(paths, Some(target), vec![DOMAIN.into()]) => client,
    }
    .map_err(|_| "Local Integration is unavailable.".to_owned())?;
    let mut updates = client.observation();
    let mut scope = None;
    let mut history: Option<BoxFuture<'_, HistoryReplies>> = None;
    loop {
        let current = updates.borrow_and_update().clone();
        let status = match current.status {
            ObservationStatus::Hydrating => "hydrating",
            ObservationStatus::Current => "current",
            ObservationStatus::Stale => "stale",
            ObservationStatus::Unavailable => "unavailable",
        };
        // The common client owns projection ordering. Its retained fields are
        // eligible for display only while observation is current.
        let projection = current
            .projections
            .get(DOMAIN)
            .filter(|_| current.status == ObservationStatus::Current);
        if !send(json!({
            "kind": "state",
            "status": status,
            "runtime": projection.and_then(|p| p.runtime_instance_id.as_deref()),
            "state": projection.map(|p| &p.state)
        })) || current.status == ObservationStatus::Unavailable
        {
            break;
        }

        let current_scope = history_scope(&current);
        if current_scope != scope {
            scope = current_scope;
            history = scope.as_ref().map(|scope| {
                let client = &client;
                let has_mission = scope.mission.is_some();
                Box::pin(async move {
                    tokio::join!(
                        async {
                            if has_mission {
                                read_history(client, "radio").await
                            } else {
                                None
                            }
                        },
                        read_history(client, "actions"),
                    )
                }) as BoxFuture<'_, HistoryReplies>
            });
        }

        tokio::select! {
            biased;
            _ = &mut cancelled => break,
            update = updates.changed() => if update.is_err() { break; },
            (radio, actions) = wait_history(&mut history) => {
                history = None;
                if let Some(scope) = &scope {
                    // Re-read the authoritative observation after awaiting the
                    // reply, including pending changes not sent to the view yet.
                    if history_scope(&updates.borrow()).as_ref() == Some(scope) {
                        let radio = radio.filter(|result| {
                            result["entries"].as_array().is_some_and(|entries| entries.iter().all(|entry| {
                                entry["source"] == scope.core && entry["data"]["mission_id"].as_str() == scope.mission.as_deref()
                            }))
                        });
                        let actions = actions.filter(|result| {
                            result["entries"].as_array().is_some_and(|entries| entries.iter().all(|entry| entry["source"] == scope.core))
                        });
                        if !send(json!({
                            "kind":"history",
                            "runtime":scope.runtime,
                            "core":scope.core,
                            "mission":scope.mission,
                            "radio":radio,
                            "actions":actions,
                        })) {
                            break;
                        }
                    }
                }
            }
        }
    }
    #[cfg(windows)]
    {
        require_local_receipt(client.begin_retirement().await)
    }
    #[cfg(not(windows))]
    {
        let _ = client.close().await;
        Ok(())
    }
}

#[cfg(windows)]
fn require_local_receipt(receipt: Option<bool>) -> Result<(), String> {
    receipt
        .map(|_| ())
        .ok_or_else(|| "DCS observation local retirement unconfirmed.".into())
}

type HistoryReplies = (Option<Value>, Option<Value>);

async fn read_history(
    client: &kiki_api::integration_admin::AdminClient,
    source: &str,
) -> Option<Value> {
    client
        .request("history", json!({"source":source,"cursor":null,"limit":40}))
        .await
        .ok()
        .and_then(|reply| reply.get("history").cloned())
}

async fn wait_history(history: &mut Option<BoxFuture<'_, HistoryReplies>>) -> HistoryReplies {
    match history {
        Some(query) => query.await,
        None => std::future::pending().await,
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn only_missing_receipt_leaves_local_retirement_unconfirmed() {
        assert!(super::require_local_receipt(Some(true)).is_ok());
        assert!(super::require_local_receipt(Some(false)).is_ok());
        assert!(super::require_local_receipt(None).is_err());
    }
}
