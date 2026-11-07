//! Version-1 radio reads share the reducer's model lock, including cursor state.
use super::*;
#[cfg(test)]
mod tests;
use kiki_core::mission_context::{LifecycleStatus, QueryRequest};
use kiki_core::transcript::radio::{
    same_mission_fence, serialized_size, RadioQuery, RadioScope, RadioSyncRequest,
    RadioSyncResponse, MAX_RESPONSE_BYTES,
};

fn source_available(model: &WorldModel) -> bool {
    model.context.observation_is_current()
        && model.context.lifecycle.status == LifecycleStatus::Active
        && model
            .sources
            .get(SOURCE_VAICOM_EVENTS)
            .is_some_and(|s| !s.realtime_stale())
}

fn error_status(error: &str) -> StatusCode {
    match error {
        "binding_changed" => StatusCode::CONFLICT,
        "cursor_expired" => StatusCode::GONE,
        "unsupported" => StatusCode::UPGRADE_REQUIRED,
        _ => StatusCode::BAD_REQUEST,
    }
}

pub(super) async fn history(state: &HttpServerState, request: QueryRequest) -> Response {
    let query: RadioQuery = match serde_json::from_value(request.query) {
        Ok(query) => query,
        Err(_) => {
            let model = state.world_model.read().await;
            return (
                StatusCode::BAD_REQUEST,
                Json(context_error(
                    model.context_snapshot(),
                    request.call_id,
                    "invalid_request",
                )),
            )
                .into_response();
        }
    };
    let mut model = state.world_model.write().await;
    let snapshot = model.context_snapshot();
    let mut result = context_error(snapshot.clone(), request.call_id, "invalid_request");
    let current = matches!(query.scope, RadioScope::Current { .. });
    // Null mission equality only permits an explicit historical read; it never
    // authorizes a current projection or replay handoff.
    let valid = same_mission_fence(&request.binding, &snapshot.binding)
        && (!current
            || (snapshot.lifecycle.status == LifecycleStatus::Active
                && snapshot.binding.mission_id.is_some()
                && model.context.observation_is_current()));
    if !valid {
        result.error = Some("binding_changed".into());
        return (StatusCode::CONFLICT, Json(result)).into_response();
    }
    let available = source_available(&model);
    let now = model.radio_history.now_ms();
    let read = model
        .radio_history
        .history(&snapshot.binding, query, available, now);
    let mut read = match read {
        Ok(read) => read,
        Err(error) => {
            result.error = Some(error.code().into());
            if error.code() == "cursor_expired" {
                result
                    .limitations
                    .push("Radio replay gap; restart history lookup from retained records.".into());
            }
            return (error_status(error.code()), Json(result)).into_response();
        }
    };
    result.error = None;
    // Reserve an actual cursor's size before serializing the whole envelope.
    loop {
        result.status =
            if !read.page.coverage.is_empty() || read.remaining > read.page.records.len() {
                "partial"
            } else if read.page.records.is_empty() {
                "no_match"
            } else {
                "ok"
            }
            .into();
        result.omitted_count = (read.remaining - read.page.records.len()) as u64;
        result.next_cursor = (result.omitted_count > 0).then(|| "0".repeat(36));
        result.limitations = qualifications(&read.page.coverage);
        result.data = Some(serde_json::to_value(&read.page).expect("radio page"));
        if serialized_size(&result) <= MAX_RESPONSE_BYTES {
            break;
        }
        assert!(
            read.page.records.len() > 1,
            "one radio record fits envelope"
        );
        read.page.records.pop();
    }
    let (page, next, omitted) = model.radio_history.finish(read);
    result.data = Some(serde_json::to_value(page).expect("radio page"));
    result.next_cursor = next;
    result.omitted_count = omitted as u64;
    (StatusCode::OK, Json(result)).into_response()
}

fn qualifications(coverage: &[String]) -> Vec<String> {
    coverage
        .iter()
        .map(|flag| {
            match flag.as_str() {
                "source_unavailable" => {
                    "Radio source unavailable; only last recorded captures are known."
                }
                "capture_incomplete" => "Radio capture has known gaps.",
                "retention_evicted" => "Older captured traffic has been evicted.",
                "oversize_omitted" => "Oversize captured text was omitted, not shortened.",
                "replay_gap" => "Radio replay is incomplete.",
                "core_restarted" => "Core restarted; prior capture sequences cannot be compared.",
                _ => unreachable!("finite radio coverage"),
            }
            .to_string()
        })
        .collect()
}

pub(super) async fn sync_handler(
    State(state): State<HttpServerState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Response {
    let unsupported = payload.as_ref().is_ok_and(|Json(value)| {
        value
            .get("version")
            .is_some_and(|version| version.is_u64() && version != 1)
    });
    let request = match payload {
        Ok(Json(value)) if kiki_core::transcript::radio::validate_sync_request(&value) => {
            serde_json::from_value::<RadioSyncRequest>(value).ok()
        }
        _ => None,
    };
    let mut model = state.world_model.write().await;
    let binding = model.context.lifecycle.binding();
    let mut result = RadioSyncResponse {
        version: 1,
        binding: binding.clone(),
        status: "error".into(),
        error: Some("invalid_request".into()),
        data: None,
        next_cursor: None,
    };
    let Some(request) = request else {
        let status = if unsupported {
            StatusCode::UPGRADE_REQUIRED
        } else {
            StatusCode::BAD_REQUEST
        };
        return (status, Json(result)).into_response();
    };
    if !binding.mission_matches(&request.binding)
        || model.context.lifecycle.status != LifecycleStatus::Active
        || !model.context.observation_is_current()
    {
        result.error = Some("binding_changed".into());
        return (StatusCode::CONFLICT, Json(result)).into_response();
    }
    let now = model.radio_history.now_ms();
    let available = source_available(&model);
    let mut read = match model.radio_history.replay(
        &binding,
        request.resume,
        request.cursor.as_deref(),
        available,
        now,
    ) {
        Ok(read) => read,
        Err(error) => {
            result.error = Some(error.code().into());
            return (error_status(error.code()), Json(result)).into_response();
        }
    };
    result.error = None;
    loop {
        result.status =
            if read.page.coverage.is_empty() && read.remaining <= read.page.records.len() {
                "ok"
            } else {
                "partial"
            }
            .into();
        result.next_cursor = (read.remaining > read.page.records.len()).then(|| "0".repeat(36));
        result.data = Some(read.page.clone());
        if serialized_size(&result) <= MAX_RESPONSE_BYTES {
            break;
        }
        assert!(
            read.page.records.len() > 1,
            "one radio record fits envelope"
        );
        read.page.records.pop();
    }
    let (page, next, _) = model.radio_history.finish(read);
    result.data = Some(page);
    result.next_cursor = next;
    (StatusCode::OK, Json(result)).into_response()
}
