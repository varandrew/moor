use crate::sidecar::http::AppState;
use crate::sidecar::mcp::jsonrpc;
use axum::{
    body::Body,
    extract::State,
    http::{header, HeaderMap, Method, StatusCode},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
};
use futures::stream::Stream;
use std::{convert::Infallible, sync::Arc, time::Duration};

const MCP_SESSION_ID_HEADER: &str = "mcp-session-id";

#[derive(serde::Deserialize)]
struct McpQuery {
    profile: Option<String>,
}

/// Total GET SSE stream lifetime; the server closes the stream afterwards and
/// clients are expected to reconnect (MCP Streamable HTTP spec).
const SSE_STREAM_MAX_LIFETIME: Duration = Duration::from_secs(30 * 60);
/// 目录变更通知的去抖窗口。
const TOOLS_CHANGED_DEBOUNCE: Duration = Duration::from_millis(500);

/// Handle incoming MCP Streamable HTTP requests at `/mcp`.
/// Supports POST JSON-RPC, GET SSE streams, and DELETE session teardown.
pub async fn handle_mcp_request(
    State(state): State<Arc<AppState>>,
    req: axum::extract::Request,
) -> Response {
    match *req.method() {
        Method::GET => handle_mcp_get(state, req.headers()).await,
        Method::DELETE => handle_mcp_delete(state, req.headers()).await,
        Method::POST => handle_mcp_post(state, req).await,
        _ => StatusCode::METHOD_NOT_ALLOWED.into_response(),
    }
}

async fn handle_mcp_get(state: Arc<AppState>, headers: &HeaderMap) -> Response {
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if !accept.contains("text/event-stream") {
        return (
            StatusCode::NOT_ACCEPTABLE,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {
                    "code": jsonrpc::INVALID_REQUEST,
                    "message": "GET requires Accept: text/event-stream"
                }
            })
            .to_string(),
        )
            .into_response();
    }

    let session_id = headers
        .get(MCP_SESSION_ID_HEADER)
        .and_then(|v| v.to_str().ok());

    // Anonymous streams have no legitimate use: spec clients always send the
    // session id obtained from initialize. Allowing them lets LAN clients open
    // unlimited keep-alive streams.
    let Some(session_id) = session_id else {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {
                    "code": jsonrpc::INVALID_REQUEST,
                    "message": "Missing Mcp-Session-Id header"
                }
            })
            .to_string(),
        )
            .into_response();
    };

    if !state
        .mcp_sessions
        .validate_and_touch(session_id, session_idle_ttl(&state).await)
        .await
    {
        return (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": {
                    "code": jsonrpc::INVALID_REQUEST,
                    "message": "Unknown MCP session"
                }
            })
            .to_string(),
        )
            .into_response();
    }

    // 事件先进入会话自己的通道，每个流各自合并：窗口内继续到来的变更会推后窗口结束，
    // 因此客户端收到通知时看到的一定是这一批变更的最终状态。
    state
        .mcp_sessions
        .ensure_event_forwarder(state.event_bus.clone())
        .await;
    let Some(receiver) = state.mcp_sessions.subscribe(session_id).await else {
        return (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": jsonrpc::INVALID_REQUEST, "message": "Unknown MCP session" }
            })
            .to_string(),
        )
            .into_response();
    };

    let bounded = futures::StreamExt::take_until(
        merged_tool_notifications(receiver),
        tokio::time::sleep(SSE_STREAM_MAX_LIFETIME),
    );
    sse_keep_alive(bounded).into_response()
}

struct MergeState {
    receiver: tokio::sync::broadcast::Receiver<()>,
    pending: bool,
    deadline: tokio::time::Instant,
}

/// 把窗口内的一串信号合并成一条 `notifications/tools/list_changed`。
fn merged_tool_notifications(
    receiver: tokio::sync::broadcast::Receiver<()>,
) -> impl Stream<Item = Result<Event, Infallible>> {
    futures::stream::unfold(
        MergeState {
            receiver,
            pending: false,
            deadline: tokio::time::Instant::now(),
        },
        |mut state| async move {
            loop {
                if !state.pending {
                    if state.receiver.recv().await.is_err() {
                        return None;
                    }
                    state.pending = true;
                    state.deadline = tokio::time::Instant::now() + TOOLS_CHANGED_DEBOUNCE;
                    continue;
                }
                tokio::select! {
                    _ = tokio::time::sleep_until(state.deadline) => {
                        state.pending = false;
                        return Some((Ok::<_, Infallible>(tools_changed_event()), state));
                    }
                    received = state.receiver.recv() => {
                        if received.is_err() {
                            state.pending = false;
                            return Some((Ok(tools_changed_event()), state));
                        }
                        // 窗口内又有变更：推后结束，保证只播报最终状态。
                        state.deadline = tokio::time::Instant::now() + TOOLS_CHANGED_DEBOUNCE;
                    }
                }
            }
        },
    )
}

fn tools_changed_event() -> Event {
    Event::default().event("message").data(
        serde_json::json!({
            "jsonrpc": "2.0",
            "method": "notifications/tools/list_changed",
        })
        .to_string(),
    )
}

async fn handle_mcp_delete(state: Arc<AppState>, headers: &HeaderMap) -> Response {
    let Some(session_id) = headers
        .get(MCP_SESSION_ID_HEADER)
        .and_then(|v| v.to_str().ok())
    else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    if state.mcp_sessions.remove(session_id).await {
        StatusCode::OK.into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn handle_mcp_post(state: Arc<AppState>, req: axum::extract::Request) -> Response {
    let requested_profile_id = match axum::extract::Query::<McpQuery>::try_from_uri(req.uri()) {
        Ok(query) => query.0.profile.filter(|profile_id| !profile_id.is_empty()),
        Err(_) => return (StatusCode::BAD_REQUEST, "Invalid Profile query").into_response(),
    };
    let headers = req.headers().clone();
    let accept = headers
        .get(header::ACCEPT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();

    let agent_info = headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let body_bytes = match axum::body::to_bytes(req.into_body(), 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => return (StatusCode::BAD_REQUEST, "Request body too large").into_response(),
    };

    if body_bytes.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            [(header::CONTENT_TYPE, "application/json")],
            jsonrpc::make_error(
                jsonrpc::Id::Number(0),
                jsonrpc::PARSE_ERROR,
                "Invalid JSON-RPC",
            )
            .to_string(),
        )
            .into_response();
    }

    let accepts_sse = accept.contains("text/event-stream");

    let raw_message: serde_json::Value = match serde_json::from_slice(&body_bytes) {
        Ok(v) => v,
        Err(_) => {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                jsonrpc::make_error(
                    jsonrpc::Id::Number(0),
                    jsonrpc::PARSE_ERROR,
                    "Invalid JSON-RPC",
                )
                .to_string(),
            )
                .into_response()
        }
    };

    let method_name = raw_message.get("method").and_then(|m| m.as_str());
    let mut session_profile_id = None;
    if method_name != Some("initialize") {
        if let Some(session_id) = headers
            .get(MCP_SESSION_ID_HEADER)
            .and_then(|v| v.to_str().ok())
        {
            match state
                .mcp_sessions
                .validate_and_touch_context(session_id, session_idle_ttl(&state).await)
                .await
            {
                Some(context) => session_profile_id = context.profile_id,
                None => return StatusCode::NOT_FOUND.into_response(),
            }
        }
    }

    if raw_message.get("id").is_none() {
        return StatusCode::ACCEPTED.into_response();
    }

    let parsed = match jsonrpc::parse_request_value(&raw_message) {
        Some(p) => p,
        None => {
            return (
                StatusCode::BAD_REQUEST,
                [(header::CONTENT_TYPE, "application/json")],
                jsonrpc::make_error(
                    jsonrpc::Id::Number(0),
                    jsonrpc::INVALID_REQUEST,
                    "Invalid JSON-RPC request",
                )
                .to_string(),
            )
                .into_response()
        }
    };

    let (id, method, params) = parsed;
    let new_session_id = if method == "initialize" {
        if let Some(profile_id) = requested_profile_id.as_deref() {
            match crate::sidecar::db::profile_repo::ProfileRepository::new(&state.db)
                .exists(profile_id)
            {
                Ok(true) => {}
                Ok(false) => {
                    return build_post_response(
                        jsonrpc::make_error(
                            id,
                            jsonrpc::INVALID_PARAMS,
                            &format!("Unknown Profile: {profile_id}"),
                        ),
                        accepts_sse,
                        None,
                    );
                }
                Err(_) => {
                    return build_post_response(
                        jsonrpc::make_error(
                            id,
                            jsonrpc::INTERNAL_ERROR,
                            "Unable to validate Profile",
                        ),
                        accepts_sse,
                        None,
                    );
                }
            }
        }
        let created = match requested_profile_id.clone() {
            Some(profile_id) => {
                state
                    .mcp_sessions
                    .create_with_profile(Some(profile_id))
                    .await
            }
            None => state.mcp_sessions.create().await,
        };
        match created {
            Some(id) => Some(id),
            None => {
                return (
                    StatusCode::SERVICE_UNAVAILABLE,
                    [(header::CONTENT_TYPE, "application/json")],
                    jsonrpc::make_error(
                        id,
                        jsonrpc::INTERNAL_ERROR,
                        "MCP session capacity reached",
                    )
                    .to_string(),
                )
                    .into_response();
            }
        }
    } else {
        None
    };

    let response = match session_profile_id.as_deref() {
        Some(profile_id) => {
            crate::sidecar::mcp::server::handle_request_with_profile(
                id,
                &method,
                params,
                state.clone(),
                agent_info.as_deref(),
                Some(profile_id),
            )
            .await
        }
        None => {
            crate::sidecar::mcp::server::handle_request(
                id,
                &method,
                params,
                state.clone(),
                agent_info.as_deref(),
            )
            .await
        }
    };

    build_post_response(response, accepts_sse, new_session_id.as_deref())
}

fn build_post_response(
    response: serde_json::Value,
    accepts_sse: bool,
    session_id: Option<&str>,
) -> Response {
    let mut builder = Response::builder();

    if let Some(session_id) = session_id {
        if let Ok(value) = header::HeaderValue::from_str(session_id) {
            builder = builder.header(MCP_SESSION_ID_HEADER, value);
        }
    }

    if accepts_sse {
        let sse_data = format!("event: message\ndata: {}\n\n", response);
        builder
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "text/event-stream")
            .header(header::CACHE_CONTROL, "no-cache")
            .body(Body::from(sse_data))
            .unwrap()
    } else {
        builder
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(response.to_string()))
            .unwrap()
    }
}

/// Live session idle TTL from settings; falls back to the default when the
/// settings store is unreadable, so expiry checks never panic.
async fn session_idle_ttl(state: &AppState) -> Duration {
    crate::sidecar::services::settings::get_settings(state.db.as_ref())
        .map(|settings| Duration::from_millis(settings.advanced.mcp_session_idle_ttl_ms as u64))
        .unwrap_or(Duration::from_millis(
            crate::sidecar::services::settings::MCP_SESSION_IDLE_TTL_MS_DEFAULT as u64,
        ))
}

/// Periodically drops idle sessions so crashed clients don't leak entries.
pub fn spawn_session_sweeper(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(60));
        loop {
            interval.tick().await;
            let ttl = session_idle_ttl(&state).await;
            state.mcp_sessions.sweep_expired(ttl).await;
        }
    });
}

fn sse_keep_alive<S>(stream: S) -> impl IntoResponse
where
    S: Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(30))
            .text("keep-alive"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::services::event_bus::Evt;
    use axum::{body::Body, http::Request, Router};
    use std::time::SystemTime;
    use tokio_stream::StreamExt as _;
    use tower::ServiceExt;

    fn temp_data_dir(test_name: &str) -> std::path::PathBuf {
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("system time is before unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("moor-mcp-http-{test_name}-{timestamp}"))
    }

    fn test_state(data_dir: std::path::PathBuf) -> Arc<AppState> {
        AppState::for_test(&data_dir)
    }

    #[tokio::test]
    async fn put_returns_method_not_allowed() {
        let data_dir = temp_data_dir("get-sse");
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(test_state(data_dir.clone()));

        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/mcp")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::METHOD_NOT_ALLOWED);
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn get_without_session_returns_bad_request() {
        let data_dir = temp_data_dir("get-no-session");
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(test_state(data_dir.clone()));

        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/mcp")
                    .header(header::ACCEPT, "text/event-stream")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should be readable");
        assert!(String::from_utf8_lossy(&body).contains("Missing Mcp-Session-Id"));
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn post_with_unknown_session_returns_not_found() {
        let data_dir = temp_data_dir("post-unknown-session");
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(test_state(data_dir.clone()));

        let request_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list"
        });

        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .header(MCP_SESSION_ID_HEADER, "forged-session-id")
                    .body(Body::from(request_body.to_string()))
                    .unwrap(),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn initialize_returns_session_and_get_subscribes() {
        let data_dir = temp_data_dir("session-flow");
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(test_state(data_dir.clone()));

        let init_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0" }
            }
        });

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .body(Body::from(init_body.to_string()))
                    .unwrap(),
            )
            .await
            .expect("initialize should succeed");

        assert_eq!(response.status(), StatusCode::OK);
        let session_id = response
            .headers()
            .get(MCP_SESSION_ID_HEADER)
            .expect("initialize should return session id")
            .to_str()
            .expect("session id should be valid header")
            .to_string();

        let get_response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/mcp")
                    .header(header::ACCEPT, "text/event-stream")
                    .header(MCP_SESSION_ID_HEADER, session_id)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("get should succeed");

        assert_eq!(get_response.status(), StatusCode::OK);
        assert_eq!(
            get_response.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/event-stream"
        );
        let _ = std::fs::remove_dir_all(data_dir);
    }

    struct ProfileGateway {
        data_dir: std::path::PathBuf,
        db: Arc<crate::sidecar::db::Database>,
        state: Arc<AppState>,
        active_profile_id: String,
        bound_profile_id: String,
        server_id: String,
    }

    impl Drop for ProfileGateway {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.data_dir);
        }
    }

    async fn start_profile_gateway() -> ProfileGateway {
        use crate::sidecar::db::profile_repo::ProfileRepository;
        use crate::sidecar::db::server_repo::{ServerInsertInput, ServerRepository};
        use crate::sidecar::db::Database;
        use crate::sidecar::services::event_bus::EventBus;
        use crate::sidecar::services::server_manager::ServerManager;

        let data_dir = temp_data_dir("profile-binding");
        std::fs::create_dir_all(&data_dir).expect("failed to create temp data dir");
        let script = data_dir.join("fake-mcp-server.mjs");
        std::fs::write(
            &script,
            r#"
let buffer = "";
process.stdin.setEncoding("utf8");
process.stdin.on("data", (chunk) => {
  buffer += chunk;
  const lines = buffer.split("\n");
  buffer = lines.pop() ?? "";
  for (const line of lines) {
    if (!line.trim()) continue;
    const request = JSON.parse(line);
    if (request.id === undefined) continue;
    let result = {};
    if (request.method === "initialize") {
      result = { protocolVersion: "2024-11-05", capabilities: { tools: {} }, serverInfo: { name: "fake", version: "1.0.0" } };
    } else if (request.method === "tools/list") {
      result = { tools: ["alpha", "beta", "gamma"].map((name) => ({ name, inputSchema: { type: "object" } })) };
    } else if (request.method === "tools/call") {
      result = { content: [{ type: "text", text: request.params.name }] };
    }
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id: request.id, result }) + "\n");
  }
});
"#,
        )
        .expect("failed to write fake MCP server");

        let db = Arc::new(Database::open(&data_dir.join("moor.db")).expect("failed to open db"));
        db.run_migrations().expect("failed to migrate");
        crate::sidecar::services::settings::init_settings(db.as_ref(), &data_dir)
            .expect("failed to initialize settings");
        let profiles = ProfileRepository::new(&db);
        profiles.seed_default().expect("failed to seed profile");
        let active_profile_id = profiles.find_active_id().unwrap().unwrap();
        let bound_profile_id = profiles.create("Bound").unwrap().id;
        let server_id = uuid::Uuid::new_v4().to_string();
        ServerRepository::new(&db)
            .insert_one_with_id(
                &server_id,
                0,
                &ServerInsertInput {
                    name: "fake".into(),
                    connection_type: "stdio".into(),
                    command: Some("node".into()),
                    args: Some(vec![script.to_string_lossy().to_string()]),
                    url: None,
                    env: None,
                    headers: None,
                    working_dir: None,
                    auto_start: false,
                },
            )
            .expect("failed to insert server");
        profiles
            .assign_to_active_profile(std::slice::from_ref(&server_id))
            .expect("failed to assign active profile");
        profiles
            .upsert_profile_server(&bound_profile_id, &server_id, Some(true), None)
            .expect("failed to assign bound profile");
        profiles
            .upsert_profile_server(
                &active_profile_id,
                &server_id,
                None,
                Some(&vec!["beta".into(), "gamma".into()]),
            )
            .unwrap();
        profiles
            .upsert_profile_server(
                &bound_profile_id,
                &server_id,
                None,
                Some(&vec!["alpha".into(), "gamma".into()]),
            )
            .unwrap();

        let event_bus = Arc::new(EventBus::new(16));
        let server_manager = Arc::new(ServerManager::new(db.clone(), event_bus.clone()));
        server_manager.load_from_db().await;
        server_manager
            .start_server(&server_id)
            .await
            .expect("failed to start fake server");
        let state = Arc::new(AppState {
            db: db.clone(),
            api_token: "test-token".to_string(),
            version: "test".to_string(),
            port: 19323,
            mcp_sessions: Arc::new(
                crate::sidecar::mcp::transport::mcp_session::McpSessionStore::new(),
            ),
            event_bus,
            server_manager,
        });
        ProfileGateway {
            data_dir,
            db,
            state,
            active_profile_id,
            bound_profile_id,
            server_id,
        }
    }

    async fn initialize_session(app: &Router, uri: &str) -> String {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(uri)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .body(Body::from(initialize_request_body()))
                    .unwrap(),
            )
            .await
            .expect("initialize should succeed");
        assert_eq!(response.status(), StatusCode::OK);
        response
            .headers()
            .get(MCP_SESSION_ID_HEADER)
            .expect("initialize should return session id")
            .to_str()
            .expect("session id should be valid header")
            .to_string()
    }

    async fn listed_tool_names(app: &Router, session_id: &str) -> Vec<String> {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .header(MCP_SESSION_ID_HEADER, session_id)
                    .body(Body::from(
                        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .expect("tools/list should succeed");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should be readable");
        let value: serde_json::Value = serde_json::from_slice(&body).expect("valid JSON");
        value["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools should be an array: {value}"))
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect()
    }

    async fn json_request(
        app: &Router,
        method: Method,
        uri: &str,
        body: serde_json::Value,
    ) -> serde_json::Value {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(header::CONTENT_TYPE, "application/json")
                    .header("x-moor-token", "test-token")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .expect("API request should succeed");
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should be readable");
        if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("valid JSON")
        }
    }

    async fn call_tool(
        app: &Router,
        session_id: &str,
        name: &str,
        arguments: serde_json::Value,
    ) -> serde_json::Value {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .header(MCP_SESSION_ID_HEADER, session_id)
                    .body(Body::from(
                        serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": 3,
                            "method": "tools/call",
                            "params": { "name": name, "arguments": arguments }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .expect("tools/call should succeed");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should be readable");
        serde_json::from_slice(&body).expect("valid JSON")
    }

    async fn search_tool_names(app: &Router, session_id: &str) -> Vec<String> {
        let response = call_tool(
            app,
            session_id,
            "moor_search_tools",
            serde_json::json!({"query": "", "limit": 10}),
        )
        .await;
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("search should return text");
        let payload: serde_json::Value = serde_json::from_str(text).expect("valid search payload");
        payload["tools"]
            .as_array()
            .expect("search tools should be an array")
            .iter()
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect()
    }

    async fn audit_logs(app: &Router) -> Vec<serde_json::Value> {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/api/logs")
                    .header("x-moor-token", "test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("audit logs should succeed");
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should be readable");
        serde_json::from_slice(&body).expect("valid JSON")
    }

    #[tokio::test]
    async fn composed_profile_unions_and_hot_updates_group_membership() {
        let gateway = start_profile_gateway().await;
        let app = crate::sidecar::http::create_app(gateway.state.clone());
        let bound_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.bound_profile_id)).await;
        crate::sidecar::db::profile_repo::ProfileRepository::new(&gateway.db)
            .upsert_profile_server(
                &gateway.bound_profile_id,
                &gateway.server_id,
                None,
                Some(&vec![]),
            )
            .expect("failed to clear bound deny list");
        let group = json_request(
            &app,
            Method::POST,
            "/api/tool-groups",
            serde_json::json!({"name": "Shared", "tools": [
                {"serverId": gateway.server_id, "toolName": "alpha"},
                {"serverId": gateway.server_id, "toolName": "beta"}
            ]}),
        )
        .await;
        let group_id = group["id"].as_str().unwrap();
        let profile_uri = format!("/api/profiles/{}", gateway.bound_profile_id);
        let invalid_group = json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({"toolGroupIds": ["missing"]}),
        )
        .await;
        assert_eq!(invalid_group["error"]["code"], "VALIDATION_ERROR");
        let invalid_tool = json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({"manualTools": [
                {"serverId": gateway.server_id, "toolName": "missing"}
            ]}),
        )
        .await;
        assert_eq!(invalid_tool["error"]["code"], "VALIDATION_ERROR");
        let unchanged =
            json_request(&app, Method::GET, &profile_uri, serde_json::Value::Null).await;
        assert_eq!(unchanged["membershipMode"], "legacy");
        assert_eq!(unchanged["toolGroupIds"].as_array().unwrap().len(), 0);
        let legacy = json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({"toolGroupIds": [group_id]}),
        )
        .await;
        assert_eq!(legacy["membershipMode"], "legacy", "{legacy}");
        assert_eq!(legacy["toolGroupIds"].as_array().unwrap().len(), 1);
        assert_eq!(legacy["manualTools"].as_array().unwrap().len(), 0);
        let profiles =
            json_request(&app, Method::GET, "/api/profiles", serde_json::Value::Null).await;
        let listed_profile = profiles
            .as_array()
            .unwrap()
            .iter()
            .find(|profile| profile["id"] == gateway.bound_profile_id)
            .expect("bound profile should be listed");
        assert_eq!(listed_profile["toolGroupIds"].as_array().unwrap().len(), 1);
        assert_eq!(
            listed_tool_names(&app, &bound_session).await,
            ["fake__alpha", "fake__beta", "fake__gamma"]
        );
        let updated = json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({
                "membershipMode": "composed",
                "toolGroupIds": [group_id],
                "manualTools": [
                    {"serverId": gateway.server_id, "toolName": "alpha"},
                    {"serverId": gateway.server_id, "toolName": "gamma"}
                ]
            }),
        )
        .await;
        assert_eq!(updated["membershipMode"], "composed", "{updated}");
        assert_eq!(updated["toolGroupIds"].as_array().unwrap().len(), 1);
        assert_eq!(updated["manualTools"].as_array().unwrap().len(), 2);
        assert_eq!(
            listed_tool_names(&app, &bound_session).await,
            ["fake__alpha", "fake__beta", "fake__gamma"]
        );
        let beta = call_tool(&app, &bound_session, "fake__beta", serde_json::json!({})).await;
        assert_eq!(beta["result"]["content"][0]["text"], "beta");
        assert_eq!(search_tool_names(&app, &bound_session).await.len(), 3);
        json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({"exposureMode": "curated", "riskPolicy": "block_destructive"}),
        )
        .await;
        crate::sidecar::db::tool_discovery_repo::ToolDiscoveryRepository::new(&gateway.db)
            .set_tool_risk(
                &gateway.server_id,
                "gamma",
                crate::sidecar::services::tool_risk::RiskLevel::Destructive,
            )
            .expect("failed to mark gamma destructive");
        json_request(
            &app,
            Method::PUT,
            &format!("/api/profiles/{}/servers-state", gateway.bound_profile_id),
            serde_json::json!({"updates": [{
                "serverId": gateway.server_id,
                "disabledTools": ["alpha"],
                "pinnedTools": ["beta"]
            }]}),
        )
        .await;
        let governed = listed_tool_names(&app, &bound_session).await;
        assert_eq!(
            governed
                .iter()
                .filter(|name| name.starts_with("fake__"))
                .count(),
            1
        );
        assert!(governed.contains(&"fake__beta".to_string()));
        assert_eq!(
            search_tool_names(&app, &bound_session).await,
            ["fake__beta"]
        );
        let denied = call_tool(&app, &bound_session, "fake__gamma", serde_json::json!({})).await;
        assert_eq!(denied["error"]["code"], jsonrpc::POLICY_DENIED);
        json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({"exposureMode": "direct", "riskPolicy": "advisory"}),
        )
        .await;
        crate::sidecar::db::tool_discovery_repo::ToolDiscoveryRepository::new(&gateway.db)
            .set_tool_risk(
                &gateway.server_id,
                "gamma",
                crate::sidecar::services::tool_risk::RiskLevel::Safe,
            )
            .expect("failed to mark gamma safe");
        json_request(
            &app,
            Method::PUT,
            &format!("/api/profiles/{}/servers-state", gateway.bound_profile_id),
            serde_json::json!({"updates": [{
                "serverId": gateway.server_id,
                "disabledTools": [],
                "pinnedTools": []
            }]}),
        )
        .await;

        json_request(
            &app,
            Method::PUT,
            &format!("/api/tool-groups/{group_id}"),
            serde_json::json!({"name": "Shared", "tools": [
                {"serverId": gateway.server_id, "toolName": "alpha"}
            ]}),
        )
        .await;
        assert_eq!(
            listed_tool_names(&app, &bound_session).await,
            ["fake__alpha", "fake__gamma"]
        );
        let rejected = call_tool(&app, &bound_session, "fake__beta", serde_json::json!({})).await;
        assert_eq!(rejected["error"]["code"], jsonrpc::INVALID_PARAMS);
        json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({"manualTools": [
                {"serverId": gateway.server_id, "toolName": "gamma"}
            ]}),
        )
        .await;
        json_request(
            &app,
            Method::DELETE,
            &format!("/api/tool-groups/{group_id}"),
            serde_json::Value::Null,
        )
        .await;
        assert_eq!(
            listed_tool_names(&app, &bound_session).await,
            ["fake__gamma"]
        );

        json_request(
            &app,
            Method::PUT,
            &profile_uri,
            serde_json::json!({
                "membershipMode": "composed",
                "exposureMode": "curated",
                "toolGroupIds": [],
                "manualTools": []
            }),
        )
        .await;
        let empty = listed_tool_names(&app, &bound_session).await;
        assert_eq!(empty.len(), 2);
        assert!(empty.contains(&"moor_search_tools".to_string()));
        assert!(empty.contains(&"moor_call_tool".to_string()));
    }

    #[tokio::test]
    async fn bound_sessions_route_calls_search_and_audit_to_their_profile() {
        let gateway = start_profile_gateway().await;
        let app = crate::sidecar::http::create_app(gateway.state.clone());
        let active_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.active_profile_id)).await;
        let bound_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.bound_profile_id)).await;

        let active_call =
            call_tool(&app, &active_session, "fake__alpha", serde_json::json!({})).await;
        assert_eq!(active_call["result"]["content"][0]["text"], "alpha");
        let rejected = call_tool(&app, &bound_session, "fake__alpha", serde_json::json!({})).await;
        assert_eq!(rejected["error"]["code"], jsonrpc::INVALID_PARAMS);
        assert_eq!(
            search_tool_names(&app, &active_session).await,
            ["fake__alpha"]
        );
        assert_eq!(
            search_tool_names(&app, &bound_session).await,
            ["fake__beta"]
        );
        let meta_call = call_tool(
            &app,
            &bound_session,
            "moor_call_tool",
            serde_json::json!({"name": "fake__beta", "arguments": {}}),
        )
        .await;
        assert_eq!(meta_call["result"]["content"][0]["text"], "beta");

        crate::sidecar::db::profile_repo::ProfileRepository::new(&gateway.db)
            .activate(&gateway.bound_profile_id)
            .expect("failed to hot-swap profile");
        let (active_call, bound_call) = tokio::join!(
            call_tool(&app, &active_session, "fake__alpha", serde_json::json!({})),
            call_tool(&app, &bound_session, "fake__beta", serde_json::json!({}))
        );
        assert_eq!(active_call["result"]["content"][0]["text"], "alpha");
        assert_eq!(bound_call["result"]["content"][0]["text"], "beta");
        assert_eq!(
            search_tool_names(&app, &active_session).await,
            ["fake__alpha"]
        );
        assert_eq!(
            search_tool_names(&app, &bound_session).await,
            ["fake__beta"]
        );

        let logs = audit_logs(&app).await;
        assert!(logs.iter().any(|log| {
            log["profileId"] == gateway.active_profile_id
                && log["toolName"] == "fake__alpha"
                && log["via"] == "direct"
        }));
        assert!(logs.iter().any(|log| {
            log["profileId"] == gateway.bound_profile_id
                && log["toolName"] == "fake__beta"
                && log["via"] == "meta"
        }));
        assert!(logs.iter().any(|log| {
            log["profileId"] == gateway.bound_profile_id && log["toolName"] == "moor_search_tools"
        }));
    }

    #[tokio::test]
    async fn bound_profile_governs_curated_policy_and_deleted_profile_errors() {
        use crate::sidecar::db::profile_repo::{ProfileRepository, ProfileUpdate};
        use crate::sidecar::db::tool_discovery_repo::ToolDiscoveryRepository;

        let gateway = start_profile_gateway().await;
        let app = crate::sidecar::http::create_app(gateway.state.clone());
        let active_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.active_profile_id)).await;
        let bound_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.bound_profile_id)).await;
        let profiles = ProfileRepository::new(&gateway.db);
        profiles
            .upsert_profile_server(
                &gateway.active_profile_id,
                &gateway.server_id,
                None,
                Some(&vec!["beta".into()]),
            )
            .unwrap();
        profiles
            .upsert_profile_server(
                &gateway.bound_profile_id,
                &gateway.server_id,
                None,
                Some(&vec!["alpha".into()]),
            )
            .unwrap();
        ToolDiscoveryRepository::new(&gateway.db)
            .set_tool_risk(
                &gateway.server_id,
                "gamma",
                crate::sidecar::services::tool_risk::RiskLevel::Destructive,
            )
            .expect("failed to mark gamma destructive");
        profiles
            .update(
                &gateway.bound_profile_id,
                ProfileUpdate {
                    exposure_mode: Some("curated"),
                    risk_policy: Some("block_destructive"),
                    ..Default::default()
                },
            )
            .expect("failed to update bound profile");

        let active_call =
            call_tool(&app, &active_session, "fake__gamma", serde_json::json!({})).await;
        assert_eq!(active_call["result"]["content"][0]["text"], "gamma");
        for tool_name in ["fake__gamma", "moor_call_tool"] {
            let arguments = if tool_name == "moor_call_tool" {
                serde_json::json!({"name": "fake__gamma", "arguments": {}})
            } else {
                serde_json::json!({})
            };
            let denied = call_tool(&app, &bound_session, tool_name, arguments).await;
            assert_eq!(denied["error"]["code"], jsonrpc::POLICY_DENIED);
        }
        let listed = listed_tool_names(&app, &bound_session).await;
        assert_eq!(listed.len(), 2);
        assert!(listed.contains(&"moor_search_tools".to_string()));
        assert!(listed.contains(&"moor_call_tool".to_string()));
        let logs = audit_logs(&app).await;
        assert!(logs.iter().any(|log| {
            log["profileId"] == gateway.bound_profile_id
                && log["toolName"] == "fake__gamma"
                && log["via"] == "meta"
                && log["refusal"] == "policy_risk"
        }));

        profiles
            .remove(&gateway.bound_profile_id)
            .expect("failed to delete bound profile");
        let deleted = call_tool(&app, &bound_session, "fake__beta", serde_json::json!({})).await;
        assert_eq!(deleted["error"]["code"], jsonrpc::INVALID_PARAMS);
        assert!(deleted["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("Profile not found"));
    }

    #[tokio::test]
    async fn bound_sessions_keep_their_profile_tool_lists_across_hot_swap() {
        let gateway = start_profile_gateway().await;
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(gateway.state.clone());
        let active_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.active_profile_id)).await;
        let bound_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.bound_profile_id)).await;

        assert_eq!(
            listed_tool_names(&app, &active_session).await,
            ["fake__alpha"]
        );
        assert_eq!(
            listed_tool_names(&app, &bound_session).await,
            ["fake__beta"]
        );

        crate::sidecar::db::profile_repo::ProfileRepository::new(&gateway.db)
            .activate(&gateway.bound_profile_id)
            .expect("failed to hot-swap profile");
        assert_eq!(
            listed_tool_names(&app, &active_session).await,
            ["fake__alpha"]
        );
        assert_eq!(
            listed_tool_names(&app, &bound_session).await,
            ["fake__beta"]
        );
    }

    #[tokio::test]
    async fn unbound_session_follows_active_profile_hot_swap() {
        let gateway = start_profile_gateway().await;
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(gateway.state.clone());
        let session_id = initialize_session(&app, "/mcp").await;
        assert_eq!(listed_tool_names(&app, &session_id).await, ["fake__alpha"]);

        crate::sidecar::db::profile_repo::ProfileRepository::new(&gateway.db)
            .activate(&gateway.bound_profile_id)
            .expect("failed to hot-swap profile");
        assert_eq!(listed_tool_names(&app, &session_id).await, ["fake__beta"]);
    }

    #[tokio::test]
    async fn initialize_with_unknown_profile_is_rejected_without_a_session() {
        let data_dir = temp_data_dir("unknown-profile");
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(test_state(data_dir.clone()));

        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp?profile=missing%2Fprofile")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .body(Body::from(initialize_request_body()))
                    .unwrap(),
            )
            .await
            .expect("request should succeed");

        assert_eq!(response.status(), StatusCode::OK);
        assert!(response.headers().get(MCP_SESSION_ID_HEADER).is_none());
        let body = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should be readable");
        let value: serde_json::Value = serde_json::from_slice(&body).expect("valid JSON");
        assert_eq!(value["error"]["code"], jsonrpc::INVALID_PARAMS);
        assert_eq!(
            value["error"]["message"],
            "Unknown Profile: missing/profile"
        );
        let _ = std::fs::remove_dir_all(data_dir);
    }

    fn initialize_request_body() -> String {
        serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0" }
            }
        })
        .to_string()
    }

    #[tokio::test(start_paused = true)]
    async fn post_after_idle_ttl_returns_not_found() {
        let data_dir = temp_data_dir("ttl-expiry");
        let state = test_state(data_dir.clone());
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(state.clone());

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .body(Body::from(initialize_request_body()))
                    .unwrap(),
            )
            .await
            .expect("initialize should succeed");
        assert_eq!(response.status(), StatusCode::OK);
        let session_id = response
            .headers()
            .get(MCP_SESSION_ID_HEADER)
            .expect("initialize should return session id")
            .to_str()
            .expect("session id should be valid header")
            .to_string();

        let ttl = crate::sidecar::services::settings::get_settings(state.db.as_ref())
            .expect("settings should be readable")
            .advanced
            .mcp_session_idle_ttl_ms;
        tokio::time::advance(Duration::from_millis(ttl as u64) + Duration::from_secs(1)).await;

        let expired = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .header(MCP_SESSION_ID_HEADER, session_id)
                    .body(Body::from(
                        serde_json::json!({
                            "jsonrpc": "2.0", "id": 2, "method": "tools/list"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .expect("request should succeed");
        assert_eq!(expired.status(), StatusCode::NOT_FOUND);
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test(start_paused = true)]
    async fn get_stream_ends_after_max_lifetime() {
        let data_dir = temp_data_dir("sse-lifetime");
        let state = test_state(data_dir.clone());
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(state.clone());

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .body(Body::from(initialize_request_body()))
                    .unwrap(),
            )
            .await
            .expect("initialize should succeed");
        let session_id = response
            .headers()
            .get(MCP_SESSION_ID_HEADER)
            .expect("initialize should return session id")
            .to_str()
            .expect("session id should be valid header")
            .to_string();

        let get_response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/mcp")
                    .header(header::ACCEPT, "text/event-stream")
                    .header(MCP_SESSION_ID_HEADER, session_id)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("get should succeed");
        assert_eq!(get_response.status(), StatusCode::OK);

        // Paused time auto-advances while the body task waits on timers, so
        // consuming the body drives the stream to its lifetime bound.
        let bytes = axum::body::to_bytes(get_response.into_body(), usize::MAX)
            .await
            .expect("stream should end gracefully at max lifetime");
        let body = String::from_utf8_lossy(&bytes);
        assert!(body.contains("keep-alive"));
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn initialize_returns_503_at_session_capacity() {
        let data_dir = temp_data_dir("session-capacity");
        let state = test_state(data_dir.clone());
        while state.mcp_sessions.create().await.is_some() {}

        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(state);
        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json")
                    .body(Body::from(initialize_request_body()))
                    .unwrap(),
            )
            .await
            .expect("request should succeed");
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn get_stream_delivers_tools_list_changed() {
        let data_dir = temp_data_dir("tools-list-changed");
        let state = test_state(data_dir.clone());
        let session_id = state.mcp_sessions.create().await.expect("session created");
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(state.clone());

        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/mcp")
                    .header(header::ACCEPT, "text/event-stream")
                    .header(MCP_SESSION_ID_HEADER, &session_id)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("request should succeed");
        assert_eq!(response.status(), StatusCode::OK);

        let mut stream = response.into_body().into_data_stream();
        state.event_bus.emit(Evt::ToolsChanged {
            reason: "test".into(),
        });

        let frame = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("a notification should arrive within the timeout")
            .expect("stream should yield a frame")
            .expect("frame should be readable");
        let text = String::from_utf8_lossy(&frame);
        assert!(
            text.contains("notifications/tools/list_changed"),
            "unexpected frame: {text}"
        );

        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn profile_edit_notifies_bound_session() {
        let gateway = start_profile_gateway().await;
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(gateway.state.clone());
        let bound_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.active_profile_id)).await;
        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/mcp")
                    .header(header::ACCEPT, "text/event-stream")
                    .header(MCP_SESSION_ID_HEADER, bound_session)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("stream should open");
        let mut stream = response.into_body().into_data_stream();
        gateway.state.event_bus.emit(Evt::ToolsChanged {
            reason: "governance".into(),
        });
        let frame = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("bound session should receive profile edits")
            .expect("stream should yield a frame")
            .expect("frame should be readable");
        assert!(String::from_utf8_lossy(&frame).contains("notifications/tools/list_changed"));
    }

    #[tokio::test]
    async fn active_profile_hot_swap_notifies_only_unbound_sessions() {
        let gateway = start_profile_gateway().await;
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(gateway.state.clone());
        let unbound_session = initialize_session(&app, "/mcp").await;
        let bound_session =
            initialize_session(&app, &format!("/mcp?profile={}", gateway.active_profile_id)).await;
        let open_stream = |session_id: String| {
            let app = app.clone();
            async move {
                app.oneshot(
                    Request::builder()
                        .method(Method::GET)
                        .uri("/mcp")
                        .header(header::ACCEPT, "text/event-stream")
                        .header(MCP_SESSION_ID_HEADER, session_id)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .expect("stream should open")
                .into_body()
                .into_data_stream()
            }
        };
        let mut unbound_stream = open_stream(unbound_session).await;
        let mut bound_stream = open_stream(bound_session).await;

        let unbound_task = tokio::spawn(async move {
            tokio::time::timeout(
                Duration::from_secs(2),
                tokio_stream::StreamExt::next(&mut unbound_stream),
            )
            .await
        });
        let bound_task = tokio::spawn(async move {
            tokio::time::timeout(
                Duration::from_millis(700),
                tokio_stream::StreamExt::next(&mut bound_stream),
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        gateway.state.event_bus.emit(Evt::ProfileActivated {
            profile_id: gateway.bound_profile_id.clone(),
        });

        let unbound_frame = unbound_task
            .await
            .expect("unbound task should finish")
            .expect("unbound session should be notified");
        assert!(String::from_utf8_lossy(
            &unbound_frame
                .expect("stream should yield a frame")
                .expect("frame should be readable")
        )
        .contains("notifications/tools/list_changed"));
        let bound_frame = bound_task.await.expect("bound task should finish");
        assert!(bound_frame.is_err(), "bound session must not be notified");
    }

    #[tokio::test]
    async fn stopping_a_server_also_announces_the_tool_list_change() {
        let data_dir = temp_data_dir("tools-list-changed-stop");
        let state = test_state(data_dir.clone());
        let session_id = state.mcp_sessions.create().await.expect("session created");
        let app = Router::new()
            .route("/mcp", axum::routing::any(handle_mcp_request))
            .with_state(state.clone());

        let response = app
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri("/mcp")
                    .header(header::ACCEPT, "text/event-stream")
                    .header(MCP_SESSION_ID_HEADER, &session_id)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .expect("request should succeed");
        assert_eq!(response.status(), StatusCode::OK);

        let mut stream = response.into_body().into_data_stream();
        state.event_bus.emit(Evt::ServerStatus {
            server_id: "server-1".into(),
            status: "stopped".into(),
            error_message: None,
        });

        let frame = tokio::time::timeout(Duration::from_secs(2), stream.next())
            .await
            .expect("a stopped server must announce the change")
            .expect("stream should yield a frame")
            .expect("frame should be readable");
        assert!(
            String::from_utf8_lossy(&frame).contains("notifications/tools/list_changed"),
            "a stop hides tools, so the list changed"
        );

        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn a_burst_is_announced_once_after_the_window_closes() {
        let data_dir = temp_data_dir("tools-changed-burst");
        let state = test_state(data_dir.clone());
        let session_id = state.mcp_sessions.create().await.expect("session created");
        state
            .mcp_sessions
            .ensure_event_forwarder(state.event_bus.clone())
            .await;
        let receiver = state
            .mcp_sessions
            .subscribe(&session_id)
            .await
            .expect("session has a channel");
        let mut notifications = Box::pin(merged_tool_notifications(receiver));

        for _ in 0..5 {
            state.event_bus.emit(Evt::ToolsChanged {
                reason: "burst".into(),
            });
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        let started = std::time::Instant::now();
        let first = tokio::time::timeout(Duration::from_secs(2), notifications.next())
            .await
            .expect("a merged notification must arrive");
        assert!(first.is_some(), "the burst must produce one notification");
        assert!(
            started.elapsed() >= Duration::from_millis(400),
            "the window must close before announcing, so readers see the final state"
        );

        let second = tokio::time::timeout(Duration::from_millis(300), notifications.next()).await;
        assert!(
            second.is_err(),
            "a single burst must not produce a second notification"
        );

        let _ = std::fs::remove_dir_all(data_dir);
    }
}
