use log::{error, info, warn};
mod context_radio;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, LazyLock,
};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use axum::{
    extract::{
        connect_info::Connected, rejection::JsonRejection, ConnectInfo, Extension, Query, State,
    },
    http::{HeaderMap, Method, StatusCode},
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, RwLock};

use tower_http::cors::CorsLayer;

use kiki_core::config_registry::NetworkConfig;

use super::stream::{StreamBroadcaster, StreamRegistrationError};
use crate::runtime_trait::ApiRuntime;
use crate::state_contract::{comms_response_data, CommsResponseData};
use crate::world_model::{
    SourceStatus, WorldModel, SOURCE_DCS_BIOS, SOURCE_DCS_LUA, SOURCE_VAICOM_EVENTS,
    SOURCE_VAICOM_STATE,
};
use kiki_core::audio_health::AudioHealthSnapshot;
use kiki_core::contracts::{
    ToolRequest, ToolSchemaValidator, CONTRACT_VERSION, UNIFIED_STATE_VERSION,
};
use kiki_core::intents::capabilities::CallabilityEntry;
use kiki_core::intents::catalog::RecipientClass;
use kiki_core::ipc_token::verify_token;

static SCHEMA_VALIDATOR: LazyLock<ToolSchemaValidator> = LazyLock::new(ToolSchemaValidator::new);

/// Read permission owned by a verified Integration attachment. The HTTP
/// layer restricts methods and paths. Its source owner supplies retirement.
pub trait ScopedRioReadGrant: Send + Sync {
    fn while_active(&self, effect: &mut dyn FnMut()) -> bool;
    fn retired(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>>;
}

pub type ScopedRioReadPolicy =
    dyn Fn(&str, SocketAddr, SocketAddr) -> Option<Arc<dyn ScopedRioReadGrant>> + Send + Sync;

#[derive(Clone, Copy)]
struct HttpPeer {
    local: Option<SocketAddr>,
    remote: SocketAddr,
}

#[derive(Clone, Copy)]
struct ScopedRioRead;

impl Connected<axum::serve::IncomingStream<'_>> for HttpPeer {
    fn connect_info(stream: axum::serve::IncomingStream<'_>) -> Self {
        Self {
            local: stream.local_addr().ok(),
            remote: stream.remote_addr(),
        }
    }
}

#[derive(Clone)]
struct HttpServerState {
    runtime: Arc<RwLock<dyn ApiRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    rio_connected: Arc<AtomicBool>,
    started_at: Arc<Instant>,
    token: Option<Arc<str>>,
    scoped_reads: Option<Arc<ScopedRioReadPolicy>>,
    shutdown: tokio::sync::watch::Receiver<bool>,
}

pub use kiki_desktop_contracts::telemetry::SourceStatusResponse;

#[derive(Debug, Clone, Serialize)]
pub struct SnapshotResponse {
    pub phase: String,
    pub phase_confidence: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusResponse {
    pub dcs_bios: SourceStatusResponse,
    pub vaicom_state: SourceStatusResponse,
    pub vaicom_events: SourceStatusResponse,
    pub dcs_lua: SourceStatusResponse,
    pub rio: SourceStatusResponse,
}

#[derive(Debug, Clone, Serialize)]
pub struct UnifiedStateResponse {
    pub context: kiki_core::mission_context::ContextSnapshot,
    pub version: String,
    pub revision: u64,
    pub status: StatusResponse,
    pub snapshot: SnapshotResponse,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comms: Option<CommsResponseData>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioHealthSnapshot>,
    pub bios: serde_json::Value,
    pub gauges: kiki_core::gauges::GaugeSnapshot,
    pub lua: serde_json::Value,
    pub derived: serde_json::Value,
}

#[derive(Debug, Deserialize, Default)]
struct StreamQuery {
    subscribe: Option<String>,
    client_id: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
struct CapabilitiesQuery {
    recipient_class: Option<String>,
}

#[derive(Debug, Serialize)]
struct CapabilitiesResponse {
    context_protocol: u8,
    version: String,
    entries: Vec<CallabilityEntry>,
}

/// Bind the Core HTTP/SSE server. The bind host and port come solely from
/// the `NetworkConfig` snapshot (`core.bind-addr` / `core.http-port`) so the
/// listener address is the single source of truth shared with env injection
/// (`inject_core_network_env`) and the CLI dial sites.
pub async fn run_http_server(
    runtime: Arc<RwLock<dyn ApiRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    rio_connected: Arc<AtomicBool>,
    shutdown: broadcast::Receiver<()>,
    token: Option<Arc<str>>,
    network: Arc<NetworkConfig>,
) {
    let addr: SocketAddr = match format!("{}:{}", network.bind_host, network.http_port).parse() {
        Ok(a) => a,
        Err(e) => {
            error!(
                "Invalid HTTP bind address '{}:{}': {}. HTTP API disabled.",
                network.bind_host, network.http_port, e
            );
            return;
        }
    };

    if !addr.ip().is_loopback() {
        warn!(
            "Binding to non-loopback address {}. The server will be accessible from the network.",
            addr
        );
    }

    let listener = match TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(e) => {
            error!("Failed to bind: {}. HTTP API disabled.", e);
            return;
        }
    };

    serve_http_listener(
        listener,
        runtime,
        world_model,
        stream_broadcaster,
        rio_connected,
        shutdown,
        token,
    )
    .await;
}

/// Serve an already-bound listener, transferring endpoint ownership to this task.
/// Compositions that require HTTP readiness must retain and supervise this future.
pub async fn serve_http_listener(
    listener: TcpListener,
    runtime: Arc<RwLock<dyn ApiRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    rio_connected: Arc<AtomicBool>,
    shutdown: broadcast::Receiver<()>,
    token: Option<Arc<str>>,
) {
    serve_http_listener_with_scoped_reads(
        listener,
        runtime,
        world_model,
        stream_broadcaster,
        rio_connected,
        shutdown,
        token,
        None,
    )
    .await;
}

#[allow(clippy::too_many_arguments)]
pub async fn serve_http_listener_with_scoped_reads(
    listener: TcpListener,
    runtime: Arc<RwLock<dyn ApiRuntime>>,
    world_model: Arc<RwLock<WorldModel>>,
    stream_broadcaster: Arc<StreamBroadcaster>,
    rio_connected: Arc<AtomicBool>,
    mut shutdown: broadcast::Receiver<()>,
    token: Option<Arc<str>>,
    scoped_reads: Option<Arc<ScopedRioReadPolicy>>,
) {
    let addr = listener.local_addr().ok();
    let (stop_streams, stream_shutdown) = tokio::sync::watch::channel(false);
    let state = HttpServerState {
        runtime,
        world_model,
        stream_broadcaster,
        rio_connected,
        started_at: Arc::new(Instant::now()),
        token,
        scoped_reads,
        shutdown: stream_shutdown,
    };

    let public = Router::new().route("/health", get(health_handler));

    let authed = Router::new()
        .route("/v1/state", get(state_handler))
        .route("/v1/stream", get(stream_handler))
        .route("/v1/command", post(command_handler))
        .route("/v1/tools", get(local_tools_handler))
        .route("/v1/tools/call", post(local_tool_call_handler))
        .route("/v1/capabilities", get(capabilities_handler))
        .route("/v1/context/catalog", get(cockpit_catalog_handler))
        .route("/v1/context/snapshot", get(context_snapshot_handler))
        .route("/v1/context/query", post(context_query_handler))
        .route("/v1/context/radio-sync", post(context_radio::sync_handler))
        .route("/v1/transcripts", get(transcripts_handler))
        .route("/v1/briefing", get(briefing_handler))
        .route("/v1/debug/metrics", get(debug_metrics_handler));

    let authed = if state.token.is_some() || state.scoped_reads.is_some() {
        authed.layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ))
    } else {
        authed
    };

    let app = public
        .merge(authed)
        .layer(CorsLayer::new())
        .with_state(state);
    info!("HTTP server listening on {:?} (CORS: deny-all)", addr);

    let server = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<HttpPeer>(),
    )
    .with_graceful_shutdown(async move {
        let _ = shutdown.recv().await;
        stop_streams.send_replace(true);
        info!("Shutting down server.");
    });

    if let Err(e) = server.await {
        error!("Server error: {}", e);
    }
}

async fn cockpit_catalog_handler(
    State(state): State<HttpServerState>,
    query: Result<
        Query<kiki_core::cockpit_metadata::CockpitCatalogRequest>,
        axum::extract::rejection::QueryRejection,
    >,
) -> (
    StatusCode,
    Json<kiki_core::cockpit_metadata::CockpitCatalogPage>,
) {
    use kiki_core::cockpit_metadata::{CatalogError, CatalogStatus, CockpitCatalogPage};
    let Ok(Query(query)) = query else {
        let mut page = CockpitCatalogPage::unavailable();
        page.status = CatalogStatus::Error;
        page.error = Some(CatalogError::InvalidRequest);
        return (StatusCode::BAD_REQUEST, Json(page));
    };
    if !query.is_valid() {
        let mut page = CockpitCatalogPage::unavailable();
        page.status = CatalogStatus::Error;
        page.error = Some(CatalogError::InvalidRequest);
        return (StatusCode::BAD_REQUEST, Json(page));
    }
    let Some(catalog) = state.stream_broadcaster.cockpit_metadata() else {
        return (StatusCode::OK, Json(CockpitCatalogPage::unavailable()));
    };
    let page = catalog.page(
        &query.aircraft_id,
        query.profile_revision.as_deref(),
        query.cursor.as_deref(),
    );
    let status = match page.error {
        Some(CatalogError::InvalidRequest) => StatusCode::BAD_REQUEST,
        Some(CatalogError::ProfileChanged) => StatusCode::CONFLICT,
        _ => StatusCode::OK,
    };
    (status, Json(page))
}

async fn context_snapshot_handler(
    State(state): State<HttpServerState>,
    axum::extract::RawQuery(query): axum::extract::RawQuery,
) -> Response {
    let snapshot = state.world_model.read().await.context_snapshot();
    if query.is_some_and(|query| !query.is_empty()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(context_error(snapshot, "http".into(), "invalid_request")),
        )
            .into_response();
    }
    Json(snapshot).into_response()
}

fn context_error(
    snapshot: kiki_core::mission_context::ContextSnapshot,
    call_id: String,
    error: &str,
) -> kiki_core::mission_context::QueryResult {
    kiki_core::mission_context::QueryResult {
        version: 1,
        call_id,
        binding: snapshot.binding,
        observation_id: snapshot.observation_id,
        status: "error".into(),
        error: Some(error.into()),
        data: None,
        limitations: Vec::new(),
        omitted_count: 0,
        next_cursor: None,
    }
}

async fn context_query_handler(
    State(state): State<HttpServerState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Response {
    use kiki_core::mission_context::{validate_query_request, QueryRequest};
    let radio_request = payload
        .as_ref()
        .is_ok_and(|Json(v)| v["query"]["kind"] == "radio");
    let unsupported_radio = radio_request
        && payload.as_ref().is_ok_and(|Json(v)| {
            v.get("version")
                .is_some_and(|version| version.is_u64() && version != 1)
        });
    // Validate all bounds and selectors before looking at any domain data.
    let request = match payload {
        Ok(Json(value)) if validate_query_request(&value) => {
            serde_json::from_value::<QueryRequest>(value).ok()
        }
        _ => None,
    };
    if request.as_ref().is_some_and(|r| r.query["kind"] == "radio") {
        let model = state.world_model.read().await;
        let result = context_radio::history(&model, request.expect("validated radio request"));
        let status = context_query_status(&result);
        return (status, Json(result)).into_response();
    }
    if radio_request {
        let model = state.world_model.read().await;
        let error = if unsupported_radio {
            "unsupported"
        } else {
            "invalid_request"
        };
        let status = if unsupported_radio {
            StatusCode::UPGRADE_REQUIRED
        } else {
            StatusCode::BAD_REQUEST
        };
        return (
            status,
            Json(context_error(
                model.context_snapshot(),
                "http".into(),
                error,
            )),
        )
            .into_response();
    }
    let model = state.world_model.read().await;
    let result = match request {
        Some(request) => query_context(&model, request),
        None => context_error(model.context_snapshot(), "http".into(), "invalid_request"),
    };
    let status = context_query_status(&result);
    (status, Json(result)).into_response()
}

/// Evaluate an already validated context query against one locked world snapshot.
/// Cursor stores are shared with the HTTP endpoint and survive across calls.
pub fn query_context(
    model: &WorldModel,
    request: kiki_core::mission_context::QueryRequest,
) -> kiki_core::mission_context::QueryResult {
    query_context_qualified(model, request).0
}

pub fn query_context_qualified(
    model: &WorldModel,
    request: kiki_core::mission_context::QueryRequest,
) -> (
    kiki_core::mission_context::QueryResult,
    crate::world_model::QueryNavigationEvidence,
) {
    let mut evidence = crate::world_model::QueryNavigationEvidence::default();
    if request.query["kind"] == "radio" {
        return (context_radio::history(model, request), evidence);
    }
    if request.query["kind"] == "mission" {
        return (model.mission_queries.query(model, &request), evidence);
    }
    let snapshot = model.context_snapshot();
    let mut result = context_error(snapshot.clone(), "http".into(), "invalid_request");
    {
        result.call_id = request.call_id;
        let player_scope = matches!(request.query["kind"].as_str(), Some("cockpit"))
            || (request.query["kind"] == "navigation" && request.query["select"] != "references");
        let matches = model.context.observation_is_current()
            && snapshot.lifecycle.status == kiki_core::mission_context::LifecycleStatus::Active
            && if player_scope {
                model.context.player_available()
                    && snapshot.binding.player_matches(&request.binding)
            } else {
                snapshot.binding.mission_matches(&request.binding)
            };
        if matches && request.query["kind"] == "navigation" && request.query["select"] == "ownship"
        {
            let (data, expired) = model.ownship_context_qualified();
            evidence.expired = expired;
            let position = data["ownship"]["position"].is_object();
            let heading = data["ownship"]["magnetic_heading_deg"].is_number();
            result.status = match (position, heading) {
                (true, true) => "ok",
                (false, false) => "unavailable",
                _ => "partial",
            }
            .into();
            result.error = None;
            if !position {
                result
                    .limitations
                    .push("Ownship position unavailable".into());
            }
            if !heading {
                result
                    .limitations
                    .push("DCS magnetic heading unavailable".into());
            }
            result.data = Some(data);
            return (result, evidence);
        }
        if matches
            && request.query["kind"] == "navigation"
            && matches!(
                request.query["select"].as_str(),
                Some("references" | "relative_geometry")
            )
        {
            let ids: Vec<String> = request.query["reference_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect();
            return model.navigation_query_qualified(
                request.query["select"].as_str().unwrap_or_default(),
                &ids,
                result.call_id,
            );
        }
        result.error = Some(
            if !matches {
                "binding_changed"
            } else {
                "unsupported"
            }
            .into(),
        );
        if matches && request.query["kind"] == "cockpit" {
            evidence.expired = model.query_cockpit_qualified(&mut result, &request.query);
        }
    }
    (result, evidence)
}

fn context_query_status(result: &kiki_core::mission_context::QueryResult) -> StatusCode {
    match result.error.as_deref() {
        Some("invalid_request") => StatusCode::BAD_REQUEST,
        Some("binding_changed" | "profile_changed") => StatusCode::CONFLICT,
        Some("cursor_expired") => StatusCode::GONE,
        Some("unsupported") => StatusCode::UPGRADE_REQUIRED,
        _ => StatusCode::OK,
    }
}

async fn health_handler(State(state): State<HttpServerState>) -> Json<Value> {
    let wm = state.world_model.read().await;
    let rio_connected = state.rio_connected.load(Ordering::SeqCst);
    let uptime_seconds = state.started_at.elapsed().as_secs();

    let dcs_bios = source_status_to_response(wm.sources.get(SOURCE_DCS_BIOS));
    let dcs_lua = source_status_to_response(wm.sources.get(SOURCE_DCS_LUA));
    let vaicom_state = source_status_to_response(wm.sources.get(SOURCE_VAICOM_STATE));
    let vaicom_events = source_status_to_response(wm.sources.get(SOURCE_VAICOM_EVENTS));

    let any_source_live = dcs_bios.connected
        || dcs_lua.connected
        || vaicom_state.connected
        || vaicom_events.connected;
    let ready = rio_connected && any_source_live;

    Json(json!({
        "status": "ok",
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_seconds": uptime_seconds,
        "ready": ready,
        "subsystems": {
            "dcs_bios": dcs_bios,
            "dcs_lua": dcs_lua,
            "vaicom_state": vaicom_state,
            "vaicom_events": vaicom_events,
            "rio": SourceStatusResponse {
                connected: rio_connected,
                stale: !rio_connected,
                epoch: 0,
            },
        }
    }))
}

async fn auth_middleware(
    State(state): State<HttpServerState>,
    mut request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    let provided = request
        .headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));

    let authorized = match (&state.token, provided) {
        (Some(expected), Some(provided)) => verify_token(expected, provided),
        _ => false,
    };

    if authorized {
        return next.run(request).await;
    }
    if is_scoped_rio_read(request.method(), request.uri()) {
        if let (
            Some(token),
            Some(policy),
            Some(ConnectInfo(HttpPeer {
                local: Some(local),
                remote,
            })),
        ) = (
            provided,
            state.scoped_reads.as_ref(),
            request.extensions().get::<ConnectInfo<HttpPeer>>(),
        ) {
            if let Some(grant) = policy(token, *local, *remote) {
                request.extensions_mut().insert(ScopedRioRead);
                request.extensions_mut().insert(grant.clone());
                return guard_rio_read(next.run(request).await, grant);
            }
        }
    }
    (
        StatusCode::UNAUTHORIZED,
        Json(json!({
            "error": {
                "code": "AUTH_REQUIRED",
                "message": "Valid Authorization: Bearer <token> header required"
            }
        })),
    )
        .into_response()
}

fn is_scoped_rio_read(method: &Method, uri: &axum::http::Uri) -> bool {
    match (uri.path(), uri.query()) {
        ("/v1/state" | "/v1/context/snapshot" | "/v1/tools", None)
        | ("/v1/stream", Some("subscribe=context")) => method == Method::GET,
        ("/v1/context/query" | "/v1/tools/call", None) => method == Method::POST,
        _ => false,
    }
}

fn guard_rio_read(response: Response, grant: Arc<dyn ScopedRioReadGrant>) -> Response {
    use futures_util::{Stream, StreamExt};
    let (parts, body) = response.into_parts();
    let mut stream = Box::pin(body.into_data_stream());
    let retirement = grant.clone();
    let stream = futures_util::stream::poll_fn(move |cx| {
        let mut result = std::task::Poll::Ready(None);
        grant.while_active(&mut || result = stream.as_mut().poll_next(cx));
        result
    })
    .take_until(async move { retirement.retired().await });
    Response::from_parts(parts, axum::body::Body::from_stream(stream))
}

async fn state_handler(State(state): State<HttpServerState>) -> Json<Value> {
    let world_model = state.world_model.read().await;
    let rio_connected = state.rio_connected.load(Ordering::SeqCst);
    Json(build_unified_state(&world_model, rio_connected, None))
}

/// Build the full unified state response as a typed struct.
///
/// Shared by `build_unified_state()` (HTTP path) and the Tauri event watcher.
/// Pass `Some(snapshot)` from the Tauri side where `AudioCapture` is
/// accessible; the HTTP handler passes `None`.
pub fn build_unified_state_typed(
    world_model: &WorldModel,
    rio_connected: bool,
    audio: Option<AudioHealthSnapshot>,
) -> UnifiedStateResponse {
    let published_snapshot = world_model.snapshot_for_publication();
    let snapshot = &published_snapshot;
    let revision = world_model.revision;

    let status = StatusResponse {
        dcs_bios: source_status_to_response(world_model.sources.get(SOURCE_DCS_BIOS)),
        vaicom_state: source_status_to_response(world_model.sources.get(SOURCE_VAICOM_STATE)),
        vaicom_events: source_status_to_response(world_model.sources.get(SOURCE_VAICOM_EVENTS)),
        dcs_lua: source_status_to_response(world_model.sources.get(SOURCE_DCS_LUA)),
        rio: SourceStatusResponse {
            connected: rio_connected,
            stale: !rio_connected,
            epoch: 0,
        },
    };

    let snapshot_response = SnapshotResponse {
        phase: kiki_core::context::phase_str(snapshot.derived.phase).to_string(),
        phase_confidence: snapshot.derived.phase_confidence as f64,
    };

    let comms = world_model.comms.as_ref().map(comms_response_data);

    UnifiedStateResponse {
        context: world_model.context_snapshot(),
        version: UNIFIED_STATE_VERSION.to_string(),
        revision,
        status,
        snapshot: snapshot_response,
        comms,
        audio,
        bios: serde_json::to_value(&snapshot.bios).unwrap_or_default(),
        gauges: snapshot.gauges.clone(),
        lua: serde_json::to_value(&snapshot.lua).unwrap_or_default(),
        derived: serde_json::to_value(&snapshot.derived).unwrap_or_default(),
    }
}

/// Build the full unified state response as a JSON value.
///
/// Shared by both the HTTP `/v1/state` handler and the Tauri IPC command.
/// Pass `Some(snapshot)` from the Tauri command side where `AudioCapture` is
/// accessible; the HTTP handler passes `None` (audio capture runs in the
/// desktop process, not the core HTTP server process).
pub fn build_unified_state(
    world_model: &WorldModel,
    rio_connected: bool,
    audio: Option<AudioHealthSnapshot>,
) -> Value {
    serde_json::to_value(build_unified_state_typed(world_model, rio_connected, audio))
        .unwrap_or_default()
}

async fn stream_handler(
    State(state): State<HttpServerState>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
    scoped: Option<Extension<ScopedRioRead>>,
) -> Response {
    let last_event_id = headers.get("last-event-id").and_then(|v| v.to_str().ok());
    let model = state.world_model.read().await;
    let snapshot = model.context_snapshot();
    let response = if scoped.is_some() {
        super::stream::sse_response_for_owned_context(
            state.stream_broadcaster,
            last_event_id,
            snapshot,
        )
    } else {
        super::stream::sse_response_with_initial_context(
            state.stream_broadcaster,
            query.subscribe,
            query.client_id,
            last_event_id,
            snapshot,
        )
    };
    match response {
        Ok(response) => {
            use futures_util::StreamExt;
            let mut shutdown = state.shutdown;
            let (parts, body) = response.into_response().into_parts();
            let stream = body.into_data_stream().take_until(async move {
                let _ = shutdown.wait_for(|stopping| *stopping).await;
            });
            Response::from_parts(parts, axum::body::Body::from_stream(stream))
        }
        Err(StreamRegistrationError::MaxClientsReached) => error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "MAX_SSE_CLIENTS_REACHED",
            "Maximum SSE clients reached",
            Value::String(StreamRegistrationError::MaxClientsReached.to_string()),
        ),
        Err(error) => error_response(
            StatusCode::BAD_REQUEST,
            "SSE_REGISTRATION_FAILED",
            "Failed to register SSE stream client",
            Value::String(error.to_string()),
        ),
    }
}

/// Compute source status at read time using [`SourceStatus::realtime_stale`].
///
/// Staleness is derived from `last_seen_at.elapsed()` rather than the
/// stored `stale` field (which is never reset to `true` when a source
/// goes silent).  A source that was once connected but stopped sending
/// data will correctly report `stale: true` and `connected: false`.
pub fn source_status_to_response(status: Option<&SourceStatus>) -> SourceStatusResponse {
    match status {
        Some(s) => {
            let stale = s.realtime_stale();
            SourceStatusResponse {
                connected: s.connected && !stale,
                stale,
                epoch: s.epoch,
            }
        }
        None => SourceStatusResponse {
            connected: false,
            stale: true,
            epoch: 0,
        },
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LocalToolCall {
    #[serde(default)]
    include_observation: bool,
    #[serde(default)]
    trace_id: Option<uuid::Uuid>,
    name: String,
    arguments: Value,
    binding: Value,
}

async fn local_tools_handler(
    State(state): State<HttpServerState>,
    scoped: Option<Extension<ScopedRioRead>>,
) -> Response {
    if state.token.is_none() && scoped.is_none() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "AUTH_UNAVAILABLE",
            "Local tool authentication is unavailable",
            Value::Null,
        );
    }
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(250);
    let mut first = true;
    loop {
        if !first && tokio::time::Instant::now() >= deadline {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "CORE_BUSY",
                "Core tool is busy",
                Value::Null,
            );
        }
        first = false;
        if let (Ok(world), Ok(runtime)) = (state.world_model.try_read(), state.runtime.try_read()) {
            return Json(runtime.local_tool_catalog(&world)).into_response();
        }
        if tokio::time::Instant::now() >= deadline {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "CORE_BUSY",
                "Core tool catalog is busy",
                Value::Null,
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
}

async fn local_tool_call_handler(
    State(state): State<HttpServerState>,
    grant: Option<Extension<Arc<dyn ScopedRioReadGrant>>>,
    payload: Result<Json<LocalToolCall>, JsonRejection>,
) -> Response {
    if state.token.is_none() && grant.is_none() {
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            "AUTH_UNAVAILABLE",
            "Local tool authentication is unavailable",
            Value::Null,
        );
    }
    let Ok(Json(call)) = payload else {
        return error_response(
            StatusCode::BAD_REQUEST,
            "INVALID_REQUEST",
            "Expected name, arguments and binding",
            Value::Null,
        );
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(250);
    let mut first = true;
    loop {
        if !first && tokio::time::Instant::now() >= deadline {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "CORE_BUSY",
                "Core tool is busy",
                Value::Null,
            );
        }
        first = false;
        let readonly = if let (Ok(world), Ok(runtime)) =
            (state.world_model.try_read(), state.runtime.try_read())
        {
            let catalog = runtime.local_tool_catalog(&world);
            if catalog["binding"].is_null() || catalog["binding"] != call.binding {
                return error_response(
                    StatusCode::CONFLICT,
                    "BINDING_CHANGED",
                    "Context changed",
                    Value::Null,
                );
            }
            if !call.arguments.is_object() {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "INVALID_ARGUMENTS",
                    "Tool arguments must be an object",
                    Value::Null,
                );
            }
            match catalog["tools"]
                .as_array()
                .and_then(|tools| tools.iter().find(|t| t["id"] == call.name))
                .and_then(|tool| tool["readOnly"].as_bool())
            {
                Some(true) => {
                    let output = if call.include_observation {
                        runtime.call_local_observed_read(
                            &world,
                            &call.name,
                            &call.arguments,
                            &call.binding,
                        )
                    } else {
                        runtime.call_local_read(&world, &call.name, &call.arguments, &call.binding)
                    };
                    return local_tool_result(output);
                }
                Some(false) => Some(false),
                None => {
                    return error_response(
                        StatusCode::NOT_FOUND,
                        "TOOL_NOT_FOUND",
                        "Tool is not available",
                        Value::Null,
                    )
                }
            }
        } else {
            None
        };
        if readonly == Some(false) {
            if tokio::time::Instant::now() >= deadline {
                return error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "CORE_BUSY",
                    "Core tool is busy",
                    Value::Null,
                );
            }
            if let (Ok(world), Ok(mut runtime)) =
                (state.world_model.try_read(), state.runtime.try_write())
            {
                let mut result = None;
                let mut dispatch = || {
                    result = runtime.call_local_tool(
                        &world,
                        &call.name,
                        &call.arguments,
                        &call.binding,
                        call.trace_id.map(|id| id.to_string()).as_deref(),
                    );
                };
                if let Some(Extension(grant)) = &grant {
                    if !grant.while_active(&mut dispatch) {
                        return error_response(
                            StatusCode::UNAUTHORIZED,
                            "AUTH_REQUIRED",
                            "Attachment retired",
                            Value::Null,
                        );
                    }
                } else {
                    dispatch();
                }
                return local_tool_result(result);
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                "CORE_BUSY",
                "Core tool is busy",
                Value::Null,
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
}

fn local_tool_result(output: Option<Value>) -> Response {
    match output {
        Some(output) => Json(output).into_response(),
        None => error_response(
            StatusCode::CONFLICT,
            "TOOL_REJECTED",
            "Tool unavailable, arguments invalid or context changed",
            Value::Null,
        ),
    }
}

async fn command_handler(
    State(state): State<HttpServerState>,
    payload: Result<Json<Value>, JsonRejection>,
) -> Response {
    let payload = match payload {
        Ok(Json(value)) => value,
        Err(rejection) => {
            return error_response(
                StatusCode::BAD_REQUEST,
                "INVALID_JSON",
                "Malformed JSON request body",
                Value::String(rejection.to_string()),
            );
        }
    };

    let payload = apply_defaults(payload);

    if let Err(errors) = SCHEMA_VALIDATOR.validate_request(&payload) {
        return error_response(
            StatusCode::UNPROCESSABLE_ENTITY,
            "SCHEMA_VALIDATION_FAILED",
            "Request failed schema validation",
            json!(errors),
        );
    }

    let request: ToolRequest = match serde_json::from_value(payload) {
        Ok(request) => request,
        Err(error) => {
            return error_response(
                StatusCode::UNPROCESSABLE_ENTITY,
                "INVALID_REQUEST",
                "Request payload could not be parsed",
                Value::String(error.to_string()),
            );
        }
    };

    let validation_ctx = {
        let wm = state.world_model.read().await;
        wm.validation_context()
    };

    let mut rt = state.runtime.write().await;
    let response = rt.process_tool_request(&validation_ctx, request);
    (StatusCode::OK, Json(response)).into_response()
}

async fn capabilities_handler(
    State(state): State<HttpServerState>,
    Query(query): Query<CapabilitiesQuery>,
) -> Response {
    let recipient_class = match query.recipient_class {
        Some(value) => match value.parse::<RecipientClass>() {
            Ok(parsed) => Some(parsed),
            Err(_) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    "INVALID_RECIPIENT_CLASS",
                    "Unknown recipient_class filter",
                    Value::String(value),
                );
            }
        },
        None => None,
    };

    let validation_ctx = {
        let wm = state.world_model.read().await;
        wm.validation_context()
    };

    let entries = {
        let rt = state.runtime.read().await;
        rt.resolve_capabilities(&validation_ctx, recipient_class)
    };

    (
        StatusCode::OK,
        Json(CapabilitiesResponse {
            context_protocol: 1,
            version: CONTRACT_VERSION.to_string(),
            entries,
        }),
    )
        .into_response()
}

fn apply_defaults(payload: Value) -> Value {
    let mut payload = match payload {
        Value::Object(map) => map,
        other => return other,
    };

    ensure_field(&mut payload, "context_id", || {
        Value::String("http".to_string())
    });
    ensure_field(&mut payload, "trace_id", || {
        Value::String(uuid::Uuid::new_v4().to_string())
    });
    ensure_field(&mut payload, "timestamp", default_timestamp_value);
    ensure_field(&mut payload, "payload", || Value::Object(Map::new()));

    Value::Object(payload)
}

fn ensure_field<F>(payload: &mut Map<String, Value>, key: &str, default: F)
where
    F: FnOnce() -> Value,
{
    if !payload.contains_key(key) || payload.get(key).is_some_and(Value::is_null) {
        payload.insert(key.to_string(), default());
    }
}

fn default_timestamp_value() -> Value {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| format_rfc3339_utc(duration.as_secs()))
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string());
    Value::String(timestamp)
}

fn format_rfc3339_utc(seconds: u64) -> String {
    let days = (seconds / 86_400) as i64;
    let seconds_in_day = (seconds % 86_400) as u32;
    let hour = seconds_in_day / 3_600;
    let minute = (seconds_in_day % 3_600) / 60;
    let second = seconds_in_day % 60;

    let (year, month, day) = civil_from_days(days);

    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
        year, month, day, hour, minute, second
    )
}

fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    (year as i32, month as u32, day as u32)
}

fn error_response(status: StatusCode, code: &str, message: &str, details: Value) -> Response {
    let body = json!({
        "error": {
            "code": code,
            "message": message,
            "details": details,
        }
    });
    (status, Json(body)).into_response()
}

#[derive(Debug, Deserialize, Default)]
struct TranscriptsQuery {
    category: Option<String>,
}

#[derive(Debug, Serialize)]
struct TranscriptsResponse {
    entries: Vec<TranscriptEntryResponse>,
    total: usize,
    capacity: usize,
}

#[derive(Debug, Serialize)]
struct TranscriptEntryResponse {
    text: String,
    speaker: Option<String>,
    category: String,
    timestamp: u64,
    is_final: Option<bool>,
}

#[derive(Debug, Serialize)]
struct BriefingResponse {
    theatre: Option<String>,
    title: Option<String>,
    briefing: Option<String>,
    details: Option<String>,
    multiplayer: Option<bool>,
}

async fn transcripts_handler(
    State(state): State<HttpServerState>,
    Query(query): Query<TranscriptsQuery>,
) -> Response {
    use kiki_core::transcript::TranscriptCategory;

    let wm = state.world_model.read().await;
    let (entries_raw, capacity) = match &wm.comms {
        Some(comms) => {
            let category_filter = match query.category.as_deref() {
                Some("in_game" | "ingame") => Some(TranscriptCategory::InGame),
                Some("rio") => Some(TranscriptCategory::Rio),
                Some("local_recognition") => Some(TranscriptCategory::LocalRecognition),
                Some("all") | None => None,
                Some(unknown) => {
                    return error_response(
                        StatusCode::BAD_REQUEST,
                        "INVALID_CATEGORY",
                        "Valid categories: in_game, rio, local_recognition, all",
                        Value::String(unknown.to_string()),
                    );
                }
            };

            let filtered: Vec<_> = match &category_filter {
                Some(cat) => comms
                    .transcripts
                    .filter_by_category(cat)
                    .into_iter()
                    .cloned()
                    .collect(),
                None => comms.transcripts.entries().iter().cloned().collect(),
            };

            (filtered, kiki_core::transcript::DEFAULT_TRANSCRIPT_CAPACITY)
        }
        None => (vec![], kiki_core::transcript::DEFAULT_TRANSCRIPT_CAPACITY),
    };

    let total = entries_raw.len();
    let entries = entries_raw
        .into_iter()
        .map(|e| {
            let cat = match e.category {
                TranscriptCategory::InGame => "in_game",
                TranscriptCategory::Rio => "rio",
                TranscriptCategory::LocalRecognition => "local_recognition",
            };
            TranscriptEntryResponse {
                text: e.text,
                speaker: e.speaker,
                category: cat.to_string(),
                timestamp: e.timestamp,
                is_final: e.is_final,
            }
        })
        .collect();

    (
        StatusCode::OK,
        Json(TranscriptsResponse {
            entries,
            total,
            capacity,
        }),
    )
        .into_response()
}

async fn briefing_handler(State(state): State<HttpServerState>) -> Json<BriefingResponse> {
    let wm = state.world_model.read().await;
    match &wm.comms {
        Some(comms) => Json(BriefingResponse {
            theatre: comms.mission.theatre.clone(),
            title: comms.mission.title.clone(),
            briefing: comms.mission.briefing.clone(),
            details: comms.mission.details.clone(),
            multiplayer: comms.mission.multiplayer,
        }),
        None => Json(BriefingResponse {
            theatre: None,
            title: None,
            briefing: None,
            details: None,
            multiplayer: None,
        }),
    }
}

/// Debug-only endpoint. Exposes internal source identifiers.
/// Do not promote to a public (non-debug) API path without review.
async fn debug_metrics_handler(State(state): State<HttpServerState>) -> Json<Value> {
    let wm = state.world_model.read().await;
    let uptime_seconds = state.started_at.elapsed().as_secs();
    let rio_connected = state.rio_connected.load(Ordering::SeqCst);
    let stream_clients = state.stream_broadcaster.client_count();
    Json(json!({
        "uptime_seconds": uptime_seconds,
        "world_model_revision": wm.revision,
        "observations": wm.observations,
        "bios_observed_ranges": wm.bios_observed_ranges(),
        "sources": wm.sources.keys().collect::<Vec<_>>(),
        "rio_connected": rio_connected,
        "stream_clients": stream_clients,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world_model::WorldModel;
    use jsonschema::JSONSchema;
    use kiki_core::context::FlightPhase;
    use kiki_core::context_v2::ContextSnapshotV2;
    use kiki_dcs::dcs_bios::DcsControlCatalog;

    fn load_contract_schema(file: &str) -> serde_json::Value {
        let path = std::env::current_dir()
            .expect("test package directory")
            .join("../../contracts")
            .join(file);
        let payload = std::fs::read_to_string(path).expect("missing contract schema");
        serde_json::from_str(&payload).expect("invalid contract schema")
    }

    fn representative_world_model() -> WorldModel {
        let mut world_model = WorldModel::default();
        world_model.revision = 42;
        world_model.snapshot_v2.derived.phase = FlightPhase::Enroute;
        world_model.snapshot_v2.derived.phase_confidence = 0.95;
        world_model.snapshot_v2.lua.altitude_ft = Some(15_000.0);
        world_model.snapshot_v2.lua.ias_kts = Some(350.0);
        world_model.snapshot_v2.lua.aircraft_type = Some("F-14B".to_string());
        world_model.snapshot_v2.derived.power_state = kiki_core::context_v2::PowerState::Running;
        world_model.snapshot_v2.lua.weapon_stations = vec![kiki_core::context_v2::WeaponStation {
            index: 1,
            count: 2,
            weapon_name: Some("AIM-9L".to_string()),
        }];
        // Populate representative BIOS values
        {
            use kiki_core::context_v2::ControlValue;
            let bios = &mut world_model.snapshot_v2.bios;
            bios.insert("EXT_WOW_NOSE".to_string(), ControlValue::Bool(false));
            bios.insert("EXT_WOW_LEFT".to_string(), ControlValue::Bool(false));
            bios.insert("EXT_WOW_RIGHT".to_string(), ControlValue::Bool(false));
            bios.insert("PLT_SPDBRK_IND".to_string(), ControlValue::Float(0.25));
            bios.insert(
                "PLT_FUEL_TOTAL_DISP".to_string(),
                ControlValue::Integer(12500),
            );
            bios.insert("PLT_ENGINE_RPM_L".to_string(), ControlValue::Float(88.0));
            bios.insert("PLT_ENGINE_RPM_R".to_string(), ControlValue::Float(87.0));
            bios.insert("PLT_MASTER_ARM_SW".to_string(), ControlValue::Bool(true));
            bios.insert("PLT_MASTER_CAUTION".to_string(), ControlValue::Bool(true));
            bios.insert(
                "PLT_AIRSPEED_NEEDLE".to_string(),
                ControlValue::Float(350.0),
            );
        }
        world_model.comms = Some(crate::world_model::CommsState {
            mission: crate::world_model::MissionContext {
                theatre: Some("Caucasus".to_string()),
                ..Default::default()
            },
            player: crate::world_model::PlayerInfo {
                callsign: Some("Sniper 1-1".to_string()),
                ..Default::default()
            },
            radios: vec![crate::world_model::CommsRadio {
                name: "UHF".to_string(),
                frequency_mhz: 251.0,
                modulation: Some("AM".to_string()),
                volume: Some(1.0),
                guard: Some(false),
                intercom: Some(false),
                device_id: Some(1),
            }],
            recipients: std::collections::HashMap::from([(
                "ATC".to_string(),
                std::collections::HashMap::from([(
                    1001,
                    kiki_core::comms::CommsRecipient {
                        id: 1001,
                        callsign: "Batumi Tower".to_string(),
                        freq: Some(251.0),
                        ..Default::default()
                    },
                )]),
            )]),
            ..Default::default()
        });
        world_model
    }

    #[test]
    fn test_build_unified_state_has_all_keys() {
        let (world_model, _tx) = WorldModel::new_with_active_tx_sender();
        let value = build_unified_state(&world_model, false, None);

        assert!(value["version"].is_string());
        assert!(value["revision"].is_number());
        assert!(value["status"].is_object());
        assert!(value["snapshot"].is_object());
        assert!(value["bios"].is_object());
        assert!(value["lua"].is_object());
        assert!(value["derived"].is_object());
    }

    #[test]
    fn test_build_unified_state_audio_none_omits_field() {
        let (world_model, _tx) = WorldModel::new_with_active_tx_sender();
        let value = build_unified_state(&world_model, false, None);
        assert!(value.get("audio").is_none());
    }

    #[test]
    fn test_build_unified_state_audio_some_includes_field() {
        use kiki_core::audio_health::AudioHealthSnapshot;
        let (world_model, _tx) = WorldModel::new_with_active_tx_sender();
        let snapshot = AudioHealthSnapshot {
            capture_active: true,
            rms_level: Some(0.5),
            ..Default::default()
        };
        let value = build_unified_state(&world_model, false, Some(snapshot));
        assert!(value["audio"].is_object());
        assert_eq!(value["audio"]["capture_active"], true);
    }

    #[test]
    fn test_dcs_lua_status_reads_from_world_model() {
        let (mut world_model, _tx) = WorldModel::new_with_active_tx_sender();
        world_model.sources.insert(
            "dcs_lua".to_string(),
            SourceStatus {
                connected: true,
                stale: false,
                epoch: 1,
                last_seen_at: Some(std::time::Instant::now()),
                stale_threshold: None,
            },
        );
        let value = build_unified_state(&world_model, false, None);
        assert_eq!(value["status"]["dcs_lua"]["connected"], true);
    }

    #[test]
    fn test_snapshot_v2_no_meta_keys() {
        let snapshot = ContextSnapshotV2::default();
        let value = serde_json::to_value(&snapshot).unwrap();
        let obj = value.as_object().unwrap();
        for key in obj.keys() {
            assert!(
                !key.ends_with("_meta"),
                "Found _meta key in serialized ContextSnapshotV2: {}",
                key
            );
        }
    }

    /// Validate and write the cross-language fixture. The artifact producer
    /// supplies its output path; workspace tests use an isolated temporary file.
    #[test]
    fn test_write_unified_state_fixture() {
        let world_model = representative_world_model();
        let value = serde_json::to_value(build_unified_state_typed(&world_model, true, None))
            .expect("unified state should serialize");

        // Validate against the contract schema before writing
        let schema = JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".to_string(),
                load_contract_schema("cockpit-catalog.schema.json"),
            )
            .with_document(
                "urn:kiki:context".to_string(),
                load_contract_schema("context.schema.json"),
            )
            .with_document(
                "urn:kiki:telemetry-payload".into(),
                load_contract_schema("schemas/telemetry-payload.schema.json"),
            )
            .compile(&load_contract_schema("unified-state.schema.json"))
            .expect("contract schema should compile");
        if let Err(errors) = schema.validate(&value) {
            let messages = errors.map(|error| error.to_string()).collect::<Vec<_>>();
            panic!(
                "fixture would violate contract schema: {}",
                messages.join(" | ")
            );
        }

        let output = std::env::var_os("KIKI_UNIFIED_STATE_FIXTURE_OUTPUT");
        let temporary = output.is_none();
        let fixture_path = output.map(std::path::PathBuf::from).unwrap_or_else(|| {
            std::env::temp_dir().join(format!("kiki-unified-state-{}.json", uuid::Uuid::new_v4()))
        });
        let pretty =
            serde_json::to_string_pretty(&value).expect("fixture should serialize to pretty JSON");
        std::fs::write(&fixture_path, format!("{}\n", pretty)).unwrap_or_else(|e| {
            panic!("failed to write fixture to {}: {e}", fixture_path.display())
        });
        if temporary {
            std::fs::remove_file(&fixture_path).expect("remove temporary fixture");
        }
    }

    #[test]
    fn test_build_unified_state_matches_contract_schema() {
        let schema = JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".to_string(),
                load_contract_schema("cockpit-catalog.schema.json"),
            )
            .with_document(
                "urn:kiki:context".to_string(),
                load_contract_schema("context.schema.json"),
            )
            .with_document(
                "urn:kiki:telemetry-payload".into(),
                load_contract_schema("schemas/telemetry-payload.schema.json"),
            )
            .compile(&load_contract_schema("unified-state.schema.json"))
            .expect("contract schema should compile");
        let world_model = representative_world_model();
        let value = serde_json::to_value(build_unified_state_typed(&world_model, true, None))
            .expect("unified state should serialize");

        if let Err(errors) = schema.validate(&value) {
            let messages = errors.map(|error| error.to_string()).collect::<Vec<_>>();
            panic!("unified state contract drift: {}", messages.join(" | "));
        }

        assert!(value.get("audio").is_none());
        assert!(value["bios"].is_object());
        assert!(value["lua"].is_object());
        assert!(value["derived"]["power_state"].is_string());
        assert_eq!(value["version"], UNIFIED_STATE_VERSION);
        assert!(value["comms"]["recipients"]["ATC"].is_array());
        assert!(value["comms"]["radios"][0]["frequency_mhz"].is_number());
    }

    #[test]
    fn test_build_unified_state_absent_comms_matches_contract_schema() {
        let schema = JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".to_string(),
                load_contract_schema("cockpit-catalog.schema.json"),
            )
            .with_document(
                "urn:kiki:context".to_string(),
                load_contract_schema("context.schema.json"),
            )
            .with_document(
                "urn:kiki:telemetry-payload".into(),
                load_contract_schema("schemas/telemetry-payload.schema.json"),
            )
            .compile(&load_contract_schema("unified-state.schema.json"))
            .expect("contract schema should compile");
        // Default world model has comms = None (VAICOM never connected)
        let (world_model, _tx) = WorldModel::new_with_active_tx_sender();
        assert!(world_model.comms.is_none());

        let value = serde_json::to_value(build_unified_state_typed(&world_model, false, None))
            .expect("unified state should serialize");

        if let Err(errors) = schema.validate(&value) {
            let messages = errors.map(|error| error.to_string()).collect::<Vec<_>>();
            panic!(
                "absent-comms unified state contract drift: {}",
                messages.join(" | ")
            );
        }

        assert!(
            value.get("comms").is_none(),
            "comms should be absent when VAICOM never connected"
        );
        assert!(
            value.get("audio").is_none(),
            "audio should be absent when not capturing"
        );
    }

    #[test]
    fn test_build_unified_state_with_audio_matches_contract_schema() {
        let schema = JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".to_string(),
                load_contract_schema("cockpit-catalog.schema.json"),
            )
            .with_document(
                "urn:kiki:context".to_string(),
                load_contract_schema("context.schema.json"),
            )
            .with_document(
                "urn:kiki:telemetry-payload".into(),
                load_contract_schema("schemas/telemetry-payload.schema.json"),
            )
            .compile(&load_contract_schema("unified-state.schema.json"))
            .expect("contract schema should compile");
        let world_model = representative_world_model();
        for rms_level in [None, Some(0.0), Some(0.5)] {
            let audio = AudioHealthSnapshot {
                capture_active: true,
                rms_level,
                ..Default::default()
            };
            let value =
                serde_json::to_value(build_unified_state_typed(&world_model, true, Some(audio)))
                    .expect("unified state should serialize");

            if let Err(errors) = schema.validate(&value) {
                let messages = errors.map(|error| error.to_string()).collect::<Vec<_>>();
                panic!(
                    "unified state with audio contract drift: {}",
                    messages.join(" | ")
                );
            }

            assert_eq!(value["audio"]["capture_active"], true);
            let serialized_rms = value["audio"].get("rms_level");
            assert_eq!(
                serialized_rms.cloned(),
                rms_level.map(|rms| serde_json::json!(rms))
            );
        }
    }

    // ── auth_middleware tests ────────────────────────────────────────────────

    /// Minimal ApiRuntime stub for HTTP auth tests — returns no-op responses.
    struct StubRuntime;

    #[tokio::test]
    async fn authenticated_stream_selectors_and_retired_routes() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpStream;
        use tokio::time::{timeout, Duration};

        async fn next_frame(reader: &mut BufReader<TcpStream>) -> Value {
            loop {
                let mut line = String::new();
                assert_ne!(reader.read_line(&mut line).await.unwrap(), 0);
                if let Some(data) = line.strip_prefix("data: ") {
                    return serde_json::from_str(data).unwrap();
                }
            }
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let world = Arc::new(RwLock::new(WorldModel::default()));
        let streams = StreamBroadcaster::new(Box::new(DcsControlCatalog::new(Default::default())));
        let (shutdown, stop) = broadcast::channel(1);
        let server = tokio::spawn(serve_http_listener(
            listener,
            Arc::new(RwLock::new(StubRuntime)),
            world.clone(),
            streams.clone(),
            Arc::new(AtomicBool::new(false)),
            stop,
            Some(Arc::from("test-secret")),
        ));

        for (request, status) in [
            ("POST /v1/subscriptions?client_id=old", 404),
            ("GET /v1/stream?subscribe=PLT_GEAR_LEVER", 400),
            ("GET /v1/stream?subscribe=context%2CPLT_GEAR_LEVER", 400),
            ("GET /v1/stream?subscribe=A,B", 400),
            ("GET /v1/stream", 200),
            ("GET /v1/stream?subscribe=telemetry", 200),
            ("GET /v1/stream?subscribe=context", 200),
        ] {
            timeout(Duration::from_secs(3), async {
                let mut client = TcpStream::connect(addr).await.unwrap();
                client.write_all(format!("{request} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer test-secret\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
                let mut reader = BufReader::new(client);
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                assert!(line.starts_with(&format!("HTTP/1.1 {status} ")), "{request}: {line}");
                if status != 200 {
                    assert_eq!(streams.client_count(), 0);
                    return;
                }
                let bootstrap = next_frame(&mut reader).await;
                assert_eq!(bootstrap["payload"]["event"]["kind"], "snapshot");
                let model = world.read().await;
                if request.ends_with("subscribe=context") {
                    streams.emit_event("other", json!({}), &model);
                    streams.emit_context(&model);
                    let live = next_frame(&mut reader).await;
                    assert_eq!(live["payload"]["kind"], "context_event");
                    assert_eq!(live["payload"]["event"]["kind"], "snapshot");
                } else {
                    streams.emit_telemetry(&model);
                    assert_eq!(next_frame(&mut reader).await["type"], "telemetry");
                }
            }).await.unwrap_or_else(|_| panic!("timed out: {request}"));
        }
        shutdown.send(()).unwrap();
        server.await.unwrap();
        assert_eq!(streams.client_count(), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn local_tool_timeout_never_dispatches_after_deadline() {
        use std::sync::atomic::AtomicUsize;
        struct CountRuntime(Arc<AtomicUsize>);
        impl crate::runtime_trait::ApiRuntime for CountRuntime {
            fn local_tool_catalog(&self, _: &WorldModel) -> Value {
                json!({"binding":{"mission":"one"},"tools":[{"id":"write","readOnly":false}]})
            }
            fn call_local_tool(
                &mut self,
                _: &WorldModel,
                _: &str,
                _: &Value,
                _: &Value,
                _: Option<&str>,
            ) -> Option<Value> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Some(json!({"done":true}))
            }
            fn process_tool_request(
                &mut self,
                _: &kiki_core::world_model_types::ToolValidationContext,
                _: ToolRequest,
            ) -> kiki_core::contracts::ToolResponse {
                unreachable!()
            }
            fn resolve_capabilities(
                &self,
                _: &kiki_core::world_model_types::ToolValidationContext,
                _: Option<RecipientClass>,
            ) -> Vec<CallabilityEntry> {
                vec![]
            }
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let world = Arc::new(RwLock::new(WorldModel::default()));
        let (_, shutdown) = tokio::sync::watch::channel(false);
        let state = HttpServerState {
            runtime: Arc::new(RwLock::new(CountRuntime(calls.clone()))),
            world_model: world.clone(),
            stream_broadcaster: StreamBroadcaster::new(Box::new(DcsControlCatalog::new(
                Default::default(),
            ))),
            rio_connected: Arc::new(AtomicBool::new(false)),
            started_at: Arc::new(Instant::now()),
            token: Some(Arc::from("fixture")),
            scoped_reads: None,
            shutdown,
        };
        let guard = world.write().await;
        let call = LocalToolCall {
            include_observation: false,
            trace_id: None,
            name: "write".into(),
            arguments: json!({}),
            binding: json!({"mission":"one"}),
        };
        let operation = local_tool_call_handler(State(state.clone()), None, Ok(Json(call)));
        tokio::pin!(operation);
        assert!(matches!(
            futures_util::poll!(operation.as_mut()),
            std::task::Poll::Pending
        ));
        tokio::time::advance(std::time::Duration::from_millis(251)).await;
        drop(guard);
        assert_eq!(operation.await.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        struct RetiredGrant;
        impl ScopedRioReadGrant for RetiredGrant {
            fn while_active(&self, _: &mut dyn FnMut()) -> bool {
                false
            }
            fn retired(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
                Box::pin(std::future::ready(()))
            }
        }
        let call = LocalToolCall {
            include_observation: false,
            trace_id: None,
            name: "write".into(),
            arguments: json!({}),
            binding: json!({"mission":"one"}),
        };
        let denied = local_tool_call_handler(
            State(state),
            Some(Extension(Arc::new(RetiredGrant))),
            Ok(Json(call)),
        )
        .await;
        assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn local_tools_require_token_and_return_structured_errors() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let world = Arc::new(RwLock::new(WorldModel::default()));
        let (shutdown, stop) = broadcast::channel(1);
        let task = tokio::spawn(serve_http_listener(
            listener,
            Arc::new(RwLock::new(StubRuntime)),
            world,
            StreamBroadcaster::new(Box::new(DcsControlCatalog::new(Default::default()))),
            Arc::new(AtomicBool::new(false)),
            stop,
            Some(Arc::from("fixture-secret")),
        ));
        for (method, path, auth, body, status, code) in [
            ("GET", "/v1/tools", false, "", "401", "AUTH_REQUIRED"),
            (
                "POST",
                "/v1/tools/call",
                false,
                "{}",
                "401",
                "AUTH_REQUIRED",
            ),
            ("GET", "/v1/tools", true, "", "200", "tools"),
            (
                "POST",
                "/v1/tools/call",
                true,
                "{}",
                "400",
                "INVALID_REQUEST",
            ),
            (
                "POST",
                "/v1/tools/call",
                true,
                r#"{"name":"unknown","arguments":{},"binding":{}}"#,
                "409",
                "BINDING_CHANGED",
            ),
        ] {
            let authorization = if auth {
                "Authorization: Bearer fixture-secret\r\n"
            } else {
                ""
            };
            let mut client = TcpStream::connect(addr).await.unwrap();
            client.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{authorization}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            let mut response = String::new();
            client.read_to_string(&mut response).await.unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}")),
                "{response}"
            );
            assert!(response.contains(code), "{response}");
        }
        let _ = shutdown.send(());
        task.await.unwrap();
    }

    #[tokio::test]
    async fn scoped_rio_reads_require_the_accepted_socket_and_end_sse_on_retirement() {
        use std::collections::HashSet;
        use std::sync::Mutex;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpStream;
        use tokio::sync::watch;
        use tokio::time::{timeout, Duration};

        struct Grant(watch::Receiver<bool>);
        impl ScopedRioReadGrant for Grant {
            fn while_active(&self, effect: &mut dyn FnMut()) -> bool {
                let active = self.0.borrow();
                if *active {
                    effect();
                }
                *active
            }

            fn retired(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
                Box::pin(async {
                    let mut active = self.0.clone();
                    let _ = active.wait_for(|active| !*active).await;
                })
            }
        }

        const TOKEN: &str = "integration-dcs:fixture-proof";
        let (active, state) = watch::channel(true);
        let grant = Arc::new(Grant(state));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let allowed = Arc::new(Mutex::new(HashSet::new()));
        let peers = allowed.clone();
        let policy: Arc<ScopedRioReadPolicy> = Arc::new(move |token, local, remote| {
            let valid =
                token == TOKEN && local == address && peers.lock().unwrap().contains(&remote);
            (valid && grant.while_active(&mut || {}))
                .then(|| grant.clone() as Arc<dyn ScopedRioReadGrant>)
        });
        let (shutdown, rx) = broadcast::channel(1);
        let world = Arc::new(RwLock::new(WorldModel::default()));
        let broadcaster = StreamBroadcaster::new(Box::new(
            kiki_dcs::dcs_bios::DcsControlCatalog::new(std::collections::HashMap::new()),
        ));
        let server = tokio::spawn(serve_http_listener_with_scoped_reads(
            listener,
            Arc::new(RwLock::new(StubRuntime)),
            world,
            broadcaster,
            Arc::new(AtomicBool::new(false)),
            rx,
            Some("fixture-general".into()),
            Some(policy),
        ));

        for (method, path, owned, expected) in [
            ("GET", "/v1/context/snapshot", true, "200"),
            ("GET", "/v1/context/snapshot", false, "401"),
            ("POST", "/v1/context/query", true, "400"),
            ("GET", "/v1/tools", true, "200"),
            ("GET", "/v1/tools", false, "401"),
            ("POST", "/v1/tools/call", true, "400"),
            ("POST", "/v1/tools/call", false, "401"),
            ("POST", "/v1/command", true, "401"),
            ("GET", "/v1/stream", true, "401"),
        ] {
            let mut client = TcpStream::connect(address).await.unwrap();
            if owned {
                allowed.lock().unwrap().insert(client.local_addr().unwrap());
            }
            client.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}").as_bytes()).await.unwrap();
            let mut response = String::new();
            timeout(Duration::from_secs(2), client.read_to_string(&mut response))
                .await
                .unwrap()
                .unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {expected}")),
                "{method} {path}: {}",
                response.lines().next().unwrap_or_default()
            );
        }

        let mut client = TcpStream::connect(address).await.unwrap();
        allowed.lock().unwrap().insert(client.local_addr().unwrap());
        client.write_all(format!("GET /v1/stream?subscribe=context HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut response = [0; 2048];
        let bytes = timeout(Duration::from_secs(2), client.read(&mut response))
            .await
            .unwrap()
            .unwrap();
        assert!(response[..bytes].starts_with(b"HTTP/1.1 200"));
        active.send_replace(false);
        timeout(Duration::from_secs(2), client.read_to_end(&mut Vec::new()))
            .await
            .unwrap()
            .unwrap();

        let mut replacement = TcpStream::connect(address).await.unwrap();
        allowed
            .lock()
            .unwrap()
            .insert(replacement.local_addr().unwrap());
        replacement.write_all(format!("GET /v1/state HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
        let mut response = String::new();
        timeout(
            Duration::from_secs(2),
            replacement.read_to_string(&mut response),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(response.starts_with("HTTP/1.1 401"));
        shutdown.send(()).unwrap();
        server.await.unwrap();
    }

    impl crate::runtime_trait::ApiRuntime for StubRuntime {
        fn process_tool_request(
            &mut self,
            _ctx: &kiki_core::world_model_types::ToolValidationContext,
            request: kiki_core::contracts::ToolRequest,
        ) -> kiki_core::contracts::ToolResponse {
            kiki_core::contracts::ToolResponse {
                outcome: None,
                version: request.version,
                executed: false,
                blocked_reason: Some("STUB".to_string()),
                suggestions: None,
                trace_id: request.trace_id,
                timestamp: None,
            }
        }

        fn resolve_capabilities(
            &self,
            _ctx: &kiki_core::world_model_types::ToolValidationContext,
            _filter: Option<kiki_core::intents::catalog::RecipientClass>,
        ) -> Vec<kiki_core::intents::capabilities::CallabilityEntry> {
            vec![]
        }
    }

    #[tokio::test]
    async fn context_routes_share_atomic_binding_and_reject_stale_full_player_reads() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let world = Arc::new(RwLock::new(WorldModel::default()));
        {
            let mut model = world.write().await;
            model.producer_context_enabled = true;
            model.context.active("E1", Some("pilot"));
            model.update_from_associated_vaicom(&crate::world_model::VaicomSnapshot {
                mission: crate::world_model::MissionContext {
                    title: Some("Test mission".into()),
                    briefing: Some("Planned reference only".into()),
                    ..Default::default()
                },
                player: crate::world_model::PlayerInfo {
                    unit_id: Some(42),
                    coalition: Some("blue".into()),
                    ..Default::default()
                },
                aircraft_id: Some("F-14B".into()),
                ..Default::default()
            });
        }
        let before = world.read().await.context.lifecycle.binding();
        let (shutdown, stop) = broadcast::channel(1);
        let task = tokio::spawn(serve_http_listener(
            listener,
            Arc::new(RwLock::new(StubRuntime)),
            world.clone(),
            StreamBroadcaster::new(Box::new(DcsControlCatalog::new(Default::default()))),
            Arc::new(AtomicBool::new(false)),
            stop,
            Some(Arc::from("context-secret")),
        ));
        for (method, path, authorized, payload, expected_status, expected_error) in [
            ("GET", "/v1/context/snapshot", false, None, "401", None),
            ("GET", "/v1/context/snapshot", true, None, "200", None),
            (
                "POST",
                "/v1/context/query",
                false,
                Some(
                    serde_json::json!({"version":1,"call_id":"unauthorized","binding":before,"query":{"kind":"mission","section":"briefing","cursor":null}}),
                ),
                "401",
                None,
            ),
            (
                "POST",
                "/v1/context/query",
                true,
                Some(
                    serde_json::json!({"version":1,"call_id":"mission","binding":before,"query":{"kind":"mission","section":"summary","cursor":null}}),
                ),
                "200",
                None,
            ),
            (
                "POST",
                "/v1/context/query",
                true,
                Some(
                    serde_json::json!({"version":1,"call_id":"expired","binding":before,"query":{"kind":"mission","section":"briefing","cursor":"forged"}}),
                ),
                "410",
                Some("cursor_expired"),
            ),
            (
                "POST",
                "/v1/context/query",
                true,
                Some(
                    serde_json::json!({"version":1,"call_id":"summary-cursor","binding":before,"query":{"kind":"mission","section":"summary","cursor":"forged"}}),
                ),
                "400",
                Some("invalid_request"),
            ),
            (
                "POST",
                "/v1/context/query",
                true,
                Some(
                    serde_json::json!({"version":1,"call_id":"cockpit","binding":before,"query":{"kind":"cockpit","aircraft_id":"F-14B","profile_revision":"test","select":{"systems":["electrical"]}}}),
                ),
                "409",
                Some("binding_changed"),
            ),
            (
                "POST",
                "/v1/context/query",
                true,
                Some(serde_json::json!({"version":1,"binding":before,"query":{}})),
                "400",
                Some("invalid_request"),
            ),
        ] {
            if expected_error == Some("binding_changed") {
                let mut model = world.write().await;
                model.context.player_changed(Some("rio"));
                model.withdraw_context(false);
            }
            let body = payload.map(|value| value.to_string()).unwrap_or_default();
            let auth = if authorized {
                "Authorization: Bearer context-secret\r\n"
            } else {
                ""
            };
            let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
            socket.write_all(format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            let mut response = String::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(2),
                socket.read_to_string(&mut response),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {expected_status}")),
                "{response}"
            );
            if authorized {
                let value: Value =
                    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap();
                if value["call_id"] == "mission" {
                    assert_eq!(value["data"]["meaning"], "planned_reference");
                    assert_eq!(value["data"]["title"], "Test mission");
                    assert!(value.to_string().find("Planned reference only").is_none());
                }
                assert_eq!(
                    value["binding"]["mission_id"],
                    serde_json::to_value(&before.mission_id).unwrap()
                );
                if let Some(error) = expected_error {
                    assert_eq!(value["error"], error);
                    assert!(value["data"].is_null());
                }
                assert!(value.to_string().len() <= 8192);
            }
        }
        shutdown.send(()).unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn detailed_cockpit_http_uses_one_qualified_observation_and_withdraws_on_loss() {
        use kiki_core::control_catalog::ControlCatalog;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let root = std::env::current_dir()
            .expect("test package directory")
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
        let controls = kiki_dcs::dcs_bios::load_aircraft_controls("F-14B", &root).unwrap();
        let catalog = DcsControlCatalog::for_aircraft("F-14B", controls);
        let metadata = catalog.cockpit_metadata().unwrap();
        let profile = metadata.identity().1.to_owned();
        let mut model = WorldModel::default();
        model.context.active("E1", Some("pilot"));
        model.update_from_vaicom(&kiki_core::comms::VaicomSnapshot {
            aircraft_id: Some("F-14B".into()),
            ..Default::default()
        });
        model.set_context_catalog(Some(metadata));
        let gauges = serde_json::from_value(serde_json::json!({
            "source":{"profile_fingerprint":"test","expected_aircraft":"F-14B","expected_dcs_version":"test","expected_sources":{},"observed_fingerprints":{},"exporter_matches":true,"aircraft_matches":true},"unavailable_reason":null,"outputs":[{
                "identifier":"PLT_WARN_LGEN","component_id":"test","output_index":0,"output_spec":{},"role":"lamp","role_status":"verified","raw":1,"export_fraction":null,"draw_argument":null,"argument_number":null,"reading":null,"categorical_state":"lamp_lit","units":null,"status":"source-derived-categorical","reason":"test"
            }]
        })).unwrap();
        model.update_from_reconstructed_telemetry(&Default::default(), gauges);
        let request: kiki_core::mission_context::QueryRequest =
            serde_json::from_value(serde_json::json!({
                "version":1,"call_id":"expired","binding":model.context.lifecycle.binding(),
                "query":{"kind":"cockpit","aircraft_id":"F-14B","profile_revision":profile,
                    "select":{"controls":[{"id":"PLT_WARN_LGEN","output_index":0}]}}
            }))
            .unwrap();
        model
            .sources
            .get_mut(crate::world_model::SOURCE_DCS_BIOS)
            .unwrap()
            .last_seen_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(60));
        let before_clear = model.context_snapshot().observation_validity;
        let (page, evidence) = query_context_qualified(&model, request.clone());
        assert_eq!(page.status, "unavailable");
        assert!(page.data.is_none());
        assert!(evidence.expired);
        let mut other = request.clone();
        other.query["select"] =
            serde_json::json!({"controls":[{"id":"NOT_A_CONTROL","output_index":0}]});
        assert!(!query_context_qualified(&model, other).1.expired);
        let mut search = request.clone();
        search.query["select"] = serde_json::json!({"search":"PLT_WARN_LGEN","seat":null});
        let (search_page, search_evidence) = query_context_qualified(&model, search);
        assert!(!search_evidence.expired);
        assert!(!search_page.data.unwrap()["candidates"]
            .as_array()
            .unwrap()
            .is_empty());
        let mut mismatch = request.clone();
        mismatch.query["profile_revision"] = serde_json::json!("different");
        let (page, evidence) = query_context_qualified(&model, mismatch);
        assert_eq!(page.error.as_deref(), Some("profile_changed"));
        assert!(!evidence.expired);
        let stable = model.context_snapshot().observation_validity;
        let original_gauges = model.snapshot_v2.gauges.clone();
        let mut moved = original_gauges.clone();
        moved.outputs[0].categorical_state = Some("lamp_unlit".into());
        model.project_bios_memory(&Default::default(), moved);
        let moved_proof = model.context_snapshot().observation_validity;
        assert_eq!(stable["profile"], moved_proof["profile"]);
        model.project_bios_memory(&Default::default(), original_gauges);
        let before_lost = model.context_snapshot().observation_validity;
        assert_eq!(stable["profile"], before_lost["profile"]);
        let mut missing = model.snapshot_v2.gauges.clone();
        missing.outputs[0].categorical_state = None;
        let restored = model.snapshot_v2.gauges.clone();
        model.project_bios_memory(&Default::default(), missing.clone());
        assert!(!query_context_qualified(&model, request.clone()).1.expired);
        let lost = model.context_snapshot().observation_validity;
        assert_ne!(before_lost["profile"], lost["profile"]);
        assert_eq!(before_lost["dcs_bios"], lost["dcs_bios"]);
        model.project_bios_memory(&Default::default(), restored.clone());
        let before_cycle = model.context_snapshot().observation_validity;
        model.project_bios_memory(&Default::default(), missing);
        model.project_bios_memory(&Default::default(), restored);
        let after_cycle = model.context_snapshot().observation_validity;
        assert_ne!(before_cycle["profile"], after_cycle["profile"]);
        assert_eq!(before_cycle["dcs_bios"], after_cycle["dcs_bios"]);
        model
            .sources
            .get_mut(crate::world_model::SOURCE_DCS_BIOS)
            .unwrap()
            .connected = false;
        let disconnected = model.context_snapshot().observation_validity;
        assert_ne!(before_clear["dcs_bios"], disconnected["dcs_bios"]);
        assert!(!query_context_qualified(&model, request.clone()).1.expired);
        model
            .sources
            .get_mut(crate::world_model::SOURCE_DCS_BIOS)
            .unwrap()
            .connected = true;
        model.expire_gauges();
        let after_clear = model.context_snapshot().observation_validity;
        assert_ne!(before_clear["profile"], after_clear["profile"]);
        assert_eq!(before_clear["dcs_bios"], after_clear["dcs_bios"]);
        for scope in [
            "dcs_lua",
            "vaicom_state",
            "flight_fields",
            "f14_display",
            "f14_navigation",
        ] {
            assert_eq!(before_clear[scope], after_clear[scope], "{scope}");
        }
        assert!(!query_context_qualified(&model, request).1.expired);
        // Restore the fixture for the HTTP checks below.
        model.update_from_reconstructed_telemetry(&Default::default(), serde_json::from_value(serde_json::json!({
            "source":{"profile_fingerprint":"test","expected_aircraft":"F-14B","expected_dcs_version":"test","expected_sources":{},"observed_fingerprints":{},"exporter_matches":true,"aircraft_matches":true},"unavailable_reason":null,"outputs":[{
                "identifier":"PLT_WARN_LGEN","component_id":"test","output_index":0,"output_spec":{},"role":"lamp","role_status":"verified","raw":1,"export_fraction":null,"draw_argument":null,"argument_number":null,"reading":null,"categorical_state":"lamp_lit","units":null,"status":"source-derived-categorical","reason":"test"
            }]
        })).unwrap());
        let binding = model.context.lifecycle.binding();
        let world = Arc::new(RwLock::new(model));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown, stop) = broadcast::channel(1);
        let task = tokio::spawn(serve_http_listener(
            listener,
            Arc::new(RwLock::new(StubRuntime)),
            world.clone(),
            StreamBroadcaster::new(Box::new(catalog)),
            Arc::new(AtomicBool::new(false)),
            stop,
            Some(Arc::from("query-secret")),
        ));
        let mut times = Vec::new();
        for attempt in 0..25 {
            if attempt == 20 {
                world
                    .write()
                    .await
                    .sources
                    .get_mut(crate::world_model::SOURCE_DCS_BIOS)
                    .unwrap()
                    .connected = false;
            }
            if attempt == 21 {
                world.write().await.context.player_changed(Some("rio"));
            }
            if attempt == 22 {
                world
                    .write()
                    .await
                    .update_from_vaicom(&kiki_core::comms::VaicomSnapshot {
                        aircraft_id: Some("F-14A-135-GR".into()),
                        ..Default::default()
                    });
            }
            let binding = if attempt >= 22 {
                world.read().await.context.lifecycle.binding()
            } else {
                binding.clone()
            };
            let mut value = serde_json::json!({"version":1,"call_id":"read","binding":binding,"query":{"kind":"cockpit","aircraft_id":"F-14B","profile_revision":profile,"select":{"controls":[{"id":"PLT_WARN_LGEN","output_index":0}]}}});
            if attempt == 24 {
                value["query"]["select"] =
                    serde_json::json!({"systems":["electrical","hydraulic","radar"]});
            }
            let body = value.to_string();
            let auth = if attempt == 23 {
                ""
            } else {
                "Authorization: Bearer query-secret\r\n"
            };
            let start = std::time::Instant::now();
            let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
            socket.write_all(format!("POST /v1/context/query HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            let mut text = String::new();
            socket.read_to_string(&mut text).await.unwrap();
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            let (headers, body) = text.split_once("\r\n\r\n").unwrap();
            assert!(body.len() <= 8192);
            let result: serde_json::Value = serde_json::from_str(body).unwrap();
            match attempt {
                0..=19 => {
                    assert!(headers.starts_with("HTTP/1.1 200"));
                    assert_eq!(result["data"]["readings"][0]["value"], true);
                    assert_eq!(result["binding"], serde_json::to_value(&binding).unwrap());
                    assert_eq!(
                        result["observation_id"],
                        world.read().await.context_snapshot().observation_id
                    );
                }
                20 => {
                    assert_eq!(result["status"], "unavailable");
                    assert!(result["data"].is_null());
                }
                21 => {
                    assert!(headers.starts_with("HTTP/1.1 409"));
                    assert_eq!(result["error"], "binding_changed");
                }
                22 => {
                    assert!(headers.starts_with("HTTP/1.1 409"));
                    assert_eq!(result["error"], "profile_changed");
                }
                23 => assert!(headers.starts_with("HTTP/1.1 401")),
                24 => {
                    assert!(headers.starts_with("HTTP/1.1 400"));
                    assert_eq!(result["error"], "invalid_request");
                }
                _ => unreachable!(),
            }
        }
        times.truncate(20);
        times.sort_by(f64::total_cmp);
        eprintln!("Core cockpit loopback fixture: 20 sequential calls, median {:.3} ms, p95 {:.3} ms; no provider round trip",times[10],times[18]);
        shutdown.send(()).unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn navigation_query_uses_mission_scope_for_references_and_player_scope_for_geometry() {
        use tower::ServiceExt;
        let harness = build_health_test_harness();
        let world = harness.world_model.clone();
        let old = {
            let mut model = world.write().await;
            model.context.active("mission", Some("pilot"));
            model.producer_context_enabled = true;
            model.issue_navigation_registration("references".into());
            model.update_from_associated_vaicom(&kiki_core::comms::VaicomSnapshot {
                player: kiki_core::comms::PlayerInfo {
                    unit_id: Some(42),
                    coalition: Some("BLUE".into()),
                    ..Default::default()
                },
                ..Default::default()
            });
            model.context.lifecycle.binding()
        };
        let publication = kiki_core::navigation::ReferencePublication::decode(serde_json::json!({
            "source":"ownship_route","available":true,"omitted_count":0,"limitations":[],
            "references":[{"id":"route:1","label":"WAY PT 1","kind":"waypoint",
                "meaning":"planned_location","position":{"latitude_deg":0,"longitude_deg":1,"altitude_m":null}}]
        })).unwrap();
        let revision = {
            let mut model = world.write().await;
            model.update_navigation_references(publication.clone(), "references");
            let revision = model.context.lifecycle.reference_revision;
            model.context.player_changed(Some("rio"));
            model.withdraw_context(false);
            model.update_from_associated_vaicom(&kiki_core::comms::VaicomSnapshot {
                player: kiki_core::comms::PlayerInfo {
                    unit_id: Some(42),
                    coalition: Some("BLUE".into()),
                    ..Default::default()
                },
                ..Default::default()
            });
            model.update_navigation_references(publication, "references");
            assert_eq!(model.context.lifecycle.reference_revision, revision);
            revision
        };
        for (select, expected) in [("references", "ok"), ("relative_geometry", "error")] {
            let body = serde_json::json!({"version":1,"call_id":"nav","binding":old,
                "query":{"kind":"navigation","select":select,"reference_ids":["route:1"]}});
            let response = harness
                .router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/v1/context/query")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            let bytes = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            let result: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(result["status"], expected);
            assert!(result["binding"]["player_revision"].as_u64().unwrap() > old.player_revision);
            if select == "references" {
                assert_eq!(
                    result["data"]["references"][0]["reference_revision"],
                    revision
                );
                assert_eq!(
                    result["data"]["references"][0]["provenance"],
                    "ownship_route"
                );
                assert!(result["data"]["ownship"].is_null());
            } else {
                assert_eq!(result["error"], "binding_changed");
            }
        }
    }

    #[tokio::test]
    async fn ownship_query_reports_partial_unavailable_and_rejects_old_player_binding() {
        let harness = build_health_test_harness();
        let state_model = harness.world_model.clone();
        let state = {
            let mut model = state_model.write().await;
            model.context.active("mission", Some("pilot"));
            model.producer_context_enabled = true;
            model.update_from_associated_lua(&kiki_core::context_v2::LuaSnapshot {
                magnetic_heading_deg: Some(359.9),
                ..Default::default()
            });
            model.context.lifecycle.binding()
        };
        // Exercise the actual handler through Axum extraction, under the same
        // WorldModel lock as publication. Auth is covered by the route test above.
        let router = harness.router;
        let schema_owner = load_contract_schema("context.schema.json");
        let schema = JSONSchema::options()
            .with_document(
                "urn:kiki:cockpit-catalog:v1".into(),
                load_contract_schema("cockpit-catalog.schema.json"),
            )
            .compile(
                &serde_json::json!({"$defs":schema_owner["$defs"], "$ref":"#/$defs/queryResult"}),
            )
            .unwrap();
        for phase in 0..3 {
            if phase == 1 {
                state_model
                    .write()
                    .await
                    .sources
                    .get_mut(SOURCE_DCS_LUA)
                    .unwrap()
                    .last_seen_at =
                    Some(std::time::Instant::now() - std::time::Duration::from_secs(3));
            } else if phase == 2 {
                let mut model = state_model.write().await;
                model.context.player_changed(Some("rio"));
                model.withdraw_context(false);
            }
            use tower::ServiceExt;
            let request = serde_json::json!({"version":1,"call_id":"ownship","binding":state,"query":{"kind":"navigation","select":"ownship","reference_ids":[]}});
            let response = router
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .method("POST")
                        .uri("/v1/context/query")
                        .header("content-type", "application/json")
                        .body(axum::body::Body::from(request.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if phase == 2 {
                    StatusCode::CONFLICT
                } else {
                    StatusCode::OK
                }
            );
            let body = axum::body::to_bytes(response.into_body(), 8192)
                .await
                .unwrap();
            let result: Value = serde_json::from_slice(&body).unwrap();
            assert!(schema.is_valid(&result), "{result}");
            assert_eq!(result["status"], ["partial", "unavailable", "error"][phase]);
            if phase == 0 {
                assert_eq!(result["data"]["ownship"]["magnetic_heading_deg"], 359.9);
            }
            if phase == 2 {
                assert_eq!(result["error"], "binding_changed");
                assert!(result["data"].is_null());
            }
        }
    }

    #[tokio::test]
    async fn cockpit_metadata_production_route_is_authenticated_bounded_and_read_only() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        struct NoCommands;
        impl crate::runtime_trait::ApiRuntime for NoCommands {
            fn process_tool_request(
                &mut self,
                _: &kiki_core::world_model_types::ToolValidationContext,
                _: kiki_core::contracts::ToolRequest,
            ) -> kiki_core::contracts::ToolResponse {
                panic!("metadata must not execute a command")
            }
            fn resolve_capabilities(
                &self,
                _: &kiki_core::world_model_types::ToolValidationContext,
                _: Option<RecipientClass>,
            ) -> Vec<CallabilityEntry> {
                panic!("metadata must not resolve action capabilities")
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let root = std::env::current_dir()
            .expect("test package directory")
            .join("../../third_party/dcs-bios/Scripts/DCS-BIOS/doc/json");
        let controls = kiki_dcs::dcs_bios::load_aircraft_controls("F-14B", &root).unwrap();
        let (shutdown, stop) = broadcast::channel(1);
        let server = tokio::spawn(serve_http_listener(
            listener,
            Arc::new(RwLock::new(NoCommands)),
            Arc::new(RwLock::new(WorldModel::default())),
            StreamBroadcaster::new(Box::new(DcsControlCatalog::for_aircraft("F-14B", controls))),
            Arc::new(AtomicBool::new(false)),
            stop,
            Some(Arc::from("test-secret")),
        ));
        for (path, authorized, status) in [
            ("/v1/context/catalog?aircraft_id=F-14B", false, "401"),
            ("/v1/context/catalog?aircraft_id=F-14B", true, "200"),
            (
                "/v1/context/catalog?aircraft_id=F-14B&profile_revision=old",
                true,
                "409",
            ),
            ("/v1/context/catalog?aircraft_id=F-14A", true, "409"),
            (
                "/v1/context/catalog?aircraft_id=F-14B&command=press",
                true,
                "400",
            ),
            ("/v1/context/catalog", true, "400"),
        ] {
            let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
            let auth = if authorized {
                "Authorization: Bearer test-secret\r\n"
            } else {
                ""
            };
            client.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Origin: https://example.invalid\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
            let mut response = String::new();
            tokio::time::timeout(
                std::time::Duration::from_secs(3),
                client.read_to_string(&mut response),
            )
            .await
            .unwrap()
            .unwrap();
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}")),
                "{path}: {response}"
            );
            let (headers, body) = response.split_once("\r\n\r\n").unwrap();
            assert!(!headers
                .to_lowercase()
                .contains("access-control-allow-origin"));
            if authorized {
                assert!(body.len() <= kiki_core::cockpit_metadata::CATALOG_MAX_BYTES);
                let page: kiki_core::cockpit_metadata::CockpitCatalogPage =
                    serde_json::from_str(body).unwrap();
                if status == "200" {
                    assert_eq!(page.controls.len(), 64);
                    assert!(page.next_cursor.is_some());
                } else {
                    assert!(page.controls.is_empty());
                }
            }
        }
        shutdown.send(()).unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn bound_listener_stays_reserved_through_server_handoff() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (world, _tx) = WorldModel::new_with_active_tx_sender();
        let (shutdown, stop) = broadcast::channel(1);
        let server = serve_http_listener(
            listener,
            Arc::new(RwLock::new(StubRuntime)),
            Arc::new(RwLock::new(world)),
            StreamBroadcaster::new(Box::new(DcsControlCatalog::new(Default::default()))),
            Arc::new(AtomicBool::new(false)),
            stop,
            None,
        );
        // The server future has not been polled; its endpoint is already owned.
        assert!(TcpListener::bind(addr).await.is_err());
        let mut task = tokio::spawn(server);
        let mut client = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            let mut client = tokio::net::TcpStream::connect(addr).await.unwrap();
            client
                .write_all(b"GET /v1/stream HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .await
                .unwrap();
            let mut client = BufReader::new(client);
            let mut status = String::new();
            client.read_line(&mut status).await.unwrap();
            assert!(status.starts_with("HTTP/1.1 200"));
            client
        })
        .await
        .unwrap();
        let client_addr = client.get_ref().local_addr().unwrap();
        // Keep the streaming connection alive while the server shuts down.
        shutdown.send(()).unwrap();
        if let Ok(joined) = tokio::time::timeout(std::time::Duration::from_secs(2), &mut task).await
        {
            joined.expect("HTTP server task panicked during shutdown");
        } else {
            #[cfg(windows)]
            let sockets = tcp_handoff_snapshot(addr, client_addr).await;
            task.abort();
            let joined = task.await;
            #[cfg(windows)]
            eprintln!("TCP state before abort: {sockets}");
            panic!("HTTP server did not join after shutdown: server={addr}, client={client_addr}, abort={joined:?}");
        }
        let eof = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            client.read_to_end(&mut Vec::new()),
        )
        .await;
        if !matches!(eof, Ok(Ok(_))) {
            #[cfg(windows)]
            eprintln!(
                "TCP state before client cleanup: {}",
                tcp_handoff_snapshot(addr, client_addr).await
            );
            panic!("HTTP stream did not reach EOF after server join: server={addr}, client={client_addr}, read={eof:?}");
        }
        // EOF only closes the read half. Release the client handle at the
        // retirement boundary, before checking that the port is reusable.
        drop(client);
        if let Err(error) = TcpListener::bind(addr).await {
            #[cfg(windows)]
            eprintln!(
                "TCP state after rebind failure: {}",
                tcp_handoff_snapshot(addr, client_addr).await
            );
            panic!(
                "TCP rebind failed: server={addr}, client={client_addr}, parent={}, raw_os_error={:?}, error={error}; shutdown sent, server joined, client EOF observed and handle dropped",
                std::process::id(),
                error.raw_os_error()
            );
        }
    }

    #[cfg(windows)]
    async fn tcp_handoff_snapshot(
        server: std::net::SocketAddr,
        client: std::net::SocketAddr,
    ) -> String {
        let Some(system_root) = std::env::var_os("SystemRoot") else {
            return "SystemRoot unavailable".into();
        };
        let netstat = std::path::PathBuf::from(system_root).join("System32/netstat.exe");
        let output = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            tokio::process::Command::new(netstat)
                .arg("-anoq")
                .kill_on_drop(true)
                .output(),
        )
        .await;
        let output = match output {
            Ok(Ok(output)) if output.status.success() => output.stdout,
            Ok(Ok(output)) => return format!("netstat exited with {}", output.status),
            Ok(Err(error)) => return format!("netstat failed: {error}"),
            Err(_) => return "netstat timed out".into(),
        };
        let any_v4 = format!("0.0.0.0:{}", server.port());
        let any_v6 = format!("[::]:{}", server.port());
        let server = server.to_string();
        let client = client.to_string();
        let table = String::from_utf8_lossy(&output);
        let rows: Vec<_> = table
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                if fields.next()? != "TCP" {
                    return None;
                }
                let local = fields.next()?;
                let remote = fields.next()?;
                let state = fields.next()?;
                let pid = fields.next()?;
                (local == server
                    || local == any_v4
                    || local == any_v6
                    || (local == client && remote == server))
                    .then(|| format!("local={local}, state={state}, pid={pid}"))
            })
            .collect();
        if rows.is_empty() {
            "no matching socket or owner".into()
        } else {
            rows.join(" | ")
        }
    }

    /// Build a minimal router that mirrors the auth split in run_http_server:
    /// /health is public, /v1/state is behind auth_middleware when token is Some.
    fn build_test_router(token: Option<Arc<str>>) -> axum::Router {
        use std::sync::atomic::AtomicBool;
        use tokio::sync::RwLock;

        let (world_model, _tx) = WorldModel::new_with_active_tx_sender();
        let (_stop_streams, stream_shutdown) = tokio::sync::watch::channel(false);
        let state = HttpServerState {
            runtime: Arc::new(RwLock::new(StubRuntime))
                as Arc<RwLock<dyn crate::runtime_trait::ApiRuntime>>,
            world_model: Arc::new(RwLock::new(world_model)),
            stream_broadcaster: crate::stream::StreamBroadcaster::new(Box::new(
                DcsControlCatalog::new(std::collections::HashMap::new()),
            )),
            rio_connected: Arc::new(AtomicBool::new(false)),
            started_at: Arc::new(std::time::Instant::now()),
            token,
            scoped_reads: None,
            shutdown: stream_shutdown,
        };

        let public = axum::Router::new().route("/health", axum::routing::get(health_handler));
        let authed = axum::Router::new().route("/v1/state", axum::routing::get(state_handler));
        let authed = if state.token.is_some() {
            authed.layer(axum::middleware::from_fn_with_state(
                state.clone(),
                auth_middleware,
            ))
        } else {
            authed
        };
        public
            .merge(authed)
            .layer(CorsLayer::new())
            .with_state(state)
    }

    #[tokio::test]
    async fn health_is_accessible_without_auth() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .uri("/health")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    #[tokio::test]
    async fn v1_state_returns_401_without_token_header() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .uri("/v1/state")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn v1_state_returns_401_with_wrong_token() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .uri("/v1/state")
            .header("Authorization", "Bearer wrong-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn v1_state_succeeds_with_correct_bearer_token() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .uri("/v1/state")
            .header("Authorization", "Bearer secret-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    #[tokio::test]
    async fn v1_state_accessible_without_auth_when_no_token_configured() {
        use tower::ServiceExt;

        let app = build_test_router(None);
        let req = axum::http::Request::builder()
            .uri("/v1/state")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    // ── health enrichment tests ─────────────────────────────────────────────

    struct HealthTestHarness {
        world_model: Arc<tokio::sync::RwLock<WorldModel>>,
        rio_connected: Arc<AtomicBool>,
        router: axum::Router,
    }

    fn build_health_test_harness() -> HealthTestHarness {
        use std::sync::atomic::AtomicBool;
        use tokio::sync::RwLock;

        let (world_model, _tx) = WorldModel::new_with_active_tx_sender();
        let world_model = Arc::new(RwLock::new(world_model));
        let rio_connected = Arc::new(AtomicBool::new(false));

        let (_stop_streams, stream_shutdown) = tokio::sync::watch::channel(false);
        let state = HttpServerState {
            runtime: Arc::new(RwLock::new(StubRuntime))
                as Arc<RwLock<dyn crate::runtime_trait::ApiRuntime>>,
            world_model: world_model.clone(),
            stream_broadcaster: crate::stream::StreamBroadcaster::new(Box::new(
                DcsControlCatalog::new(std::collections::HashMap::new()),
            )),
            rio_connected: rio_connected.clone(),
            started_at: Arc::new(std::time::Instant::now()),
            token: None,
            scoped_reads: None,
            shutdown: stream_shutdown,
        };

        let public = axum::Router::new().route("/health", axum::routing::get(health_handler));
        let authed = axum::Router::new()
            .route("/v1/state", axum::routing::get(state_handler))
            .route(
                "/v1/context/query",
                axum::routing::post(context_query_handler),
            );
        let router = public
            .merge(authed)
            .layer(CorsLayer::new())
            .with_state(state);

        HealthTestHarness {
            world_model,
            rio_connected,
            router,
        }
    }

    async fn get_health_json(router: axum::Router) -> Value {
        use tower::ServiceExt;

        let req = axum::http::Request::builder()
            .uri("/health")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = router.oneshot(req).await.unwrap();
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    #[tokio::test]
    async fn health_returns_subsystem_status() {
        let harness = build_health_test_harness();
        let json = get_health_json(harness.router).await;

        assert_eq!(json["status"], "ok");
        assert!(json["version"].is_string());
        assert!(json["uptime_seconds"].is_number());
        assert!(json["ready"].is_boolean());

        let subs = &json["subsystems"];
        for key in &[
            "dcs_bios",
            "dcs_lua",
            "vaicom_state",
            "vaicom_events",
            "rio",
        ] {
            assert!(subs[key].is_object(), "missing subsystem key: {}", key);
            assert!(
                subs[key]["connected"].is_boolean(),
                "{} missing connected",
                key
            );
            assert!(subs[key]["stale"].is_boolean(), "{} missing stale", key);
            assert!(subs[key]["epoch"].is_number(), "{} missing epoch", key);
        }
    }

    #[tokio::test]
    async fn health_ready_true_when_agent_and_source_connected() {
        let harness = build_health_test_harness();
        harness.rio_connected.store(true, Ordering::SeqCst);
        {
            let mut wm = harness.world_model.write().await;
            wm.sources.insert(
                SOURCE_DCS_BIOS.to_string(),
                SourceStatus {
                    connected: true,
                    stale: false,
                    epoch: 1,
                    last_seen_at: Some(std::time::Instant::now()),
                    stale_threshold: None,
                },
            );
        }
        let json = get_health_json(harness.router).await;
        assert_eq!(json["ready"], true);
    }

    #[tokio::test]
    async fn health_ready_false_when_agent_disconnected() {
        let harness = build_health_test_harness();
        // rio_connected defaults to false
        {
            let mut wm = harness.world_model.write().await;
            wm.sources.insert(
                SOURCE_DCS_BIOS.to_string(),
                SourceStatus {
                    connected: true,
                    stale: false,
                    epoch: 1,
                    last_seen_at: Some(std::time::Instant::now()),
                    stale_threshold: None,
                },
            );
        }
        let json = get_health_json(harness.router).await;
        assert_eq!(json["ready"], false);
    }

    #[tokio::test]
    async fn health_ready_false_when_no_sources_connected() {
        let harness = build_health_test_harness();
        harness.rio_connected.store(true, Ordering::SeqCst);
        // No sources inserted — all default to disconnected
        let json = get_health_json(harness.router).await;
        assert_eq!(json["ready"], false);
    }

    #[tokio::test]
    async fn health_stale_when_source_silent() {
        let harness = build_health_test_harness();
        {
            let mut wm = harness.world_model.write().await;
            wm.sources.insert(
                SOURCE_DCS_BIOS.to_string(),
                SourceStatus {
                    connected: true,
                    stale: false,
                    epoch: 5,
                    // last_seen_at is far in the past — well beyond the default 2s threshold
                    last_seen_at: Some(
                        std::time::Instant::now() - std::time::Duration::from_secs(10),
                    ),
                    stale_threshold: None,
                },
            );
        }
        let json = get_health_json(harness.router).await;
        let dcs_bios = &json["subsystems"]["dcs_bios"];
        assert_eq!(
            dcs_bios["stale"], true,
            "source should be stale after 10s silence"
        );
        assert_eq!(
            dcs_bios["connected"], false,
            "stale source should report not connected"
        );
        assert_eq!(dcs_bios["epoch"], 5);
    }

    // ── CORS tests ──────────────────────────────────────────────────────────

    #[tokio::test]
    async fn cors_omits_acao_for_cross_origin_request() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .uri("/v1/state")
            .header("Origin", "http://evil.com")
            .header("Authorization", "Bearer secret-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        // CORS layer does not block the request at HTTP level; it omits the
        // Access-Control-Allow-Origin header, causing the browser to reject.
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert!(
            resp.headers().get("access-control-allow-origin").is_none(),
            "cross-origin request must not receive Access-Control-Allow-Origin"
        );
    }

    #[tokio::test]
    async fn cors_preflight_handled_before_auth() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .method("OPTIONS")
            .uri("/v1/state")
            .header("Origin", "http://evil.com")
            .header("Access-Control-Request-Method", "GET")
            .header("Access-Control-Request-Headers", "Authorization")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        // Preflight must not hit auth middleware (browsers don't send credentials)
        assert_ne!(
            resp.status(),
            axum::http::StatusCode::UNAUTHORIZED,
            "OPTIONS preflight must not be rejected by auth middleware"
        );
        // Deny-all: no Access-Control-Allow-Origin in response
        assert!(
            resp.headers().get("access-control-allow-origin").is_none(),
            "preflight must not include Access-Control-Allow-Origin for denied origin"
        );
    }

    #[tokio::test]
    async fn cors_does_not_affect_same_origin_requests() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .uri("/v1/state")
            .header("Authorization", "Bearer secret-token")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        // No Origin header = same-origin or non-browser; CORS is a no-op
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
    }

    #[tokio::test]
    async fn cors_health_accessible_with_cross_origin() {
        use tower::ServiceExt;

        let app = build_test_router(Some(Arc::from("secret-token")));
        let req = axum::http::Request::builder()
            .uri("/health")
            .header("Origin", "http://evil.com")
            .body(axum::body::Body::empty())
            .unwrap();
        let resp = app.oneshot(req).await.unwrap();
        // /health returns 200 regardless — it's public and CORS doesn't block
        // at the HTTP level. The browser would block the response client-side.
        assert_eq!(resp.status(), axum::http::StatusCode::OK);
        assert!(
            resp.headers().get("access-control-allow-origin").is_none(),
            "/health must not expose Access-Control-Allow-Origin for cross-origin"
        );
    }
}
