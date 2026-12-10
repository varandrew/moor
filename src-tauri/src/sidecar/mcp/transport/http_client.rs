use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::Mutex;

use super::format_timeout_duration;
use super::request_error::{parse_response, RequestError};

static ENV_PATTERN: OnceLock<regex_lite::Regex> = OnceLock::new();
const MCP_SESSION_ID_HEADER: &str = "mcp-session-id";
const REMOTE_MCP_ERROR_PREFIX: &str = "Remote MCP server error: ";
pub const HTTP_PROTOCOL_VERSION: &str = "2025-03-26";
pub const LEGACY_PROTOCOL_VERSION: &str = "2024-11-05";

pub trait HttpCredentialProvider: Send + Sync {
    fn headers(
        &self,
    ) -> futures::future::BoxFuture<'static, Result<HashMap<String, String>, RequestError>>;

    fn on_unauthorized(&self) -> futures::future::BoxFuture<'static, Result<bool, RequestError>> {
        Box::pin(async { Ok(false) })
    }

    fn on_insufficient_scope(
        &self,
        _challenge: Option<String>,
    ) -> futures::future::BoxFuture<'static, Result<(), RequestError>> {
        Box::pin(async { Ok(()) })
    }
}

/// MCP Client over HTTP transport (Streamable HTTP or SSE).
/// Uses reqwest to communicate with HTTP-based MCP servers.
pub struct HttpClientTransport {
    url: String,
    headers: HashMap<String, String>,
    credential_provider: Option<Arc<dyn HttpCredentialProvider>>,
    client: reqwest::Client,
    mode: Mutex<HttpMode>,
    session_id: Mutex<Option<String>>,
    request_timeout: Duration,
    protocol_version: String,
}

enum HttpMode {
    Unknown,
    Streamable,
    Sse(SseState),
}

struct SseState {
    endpoint: String,
    response: reqwest::Response,
    buffer: String,
}

struct SseEvent {
    event: Option<String>,
    data: String,
}

enum StreamableError {
    Unsupported(RequestError),
    Failed(RequestError),
}

impl HttpClientTransport {
    pub fn new(url: &str, headers: HashMap<String, String>, request_timeout: Duration) -> Self {
        Self::with_optional_credential_provider(url, headers, None, request_timeout)
    }

    #[cfg(test)]
    pub fn with_credential_provider(
        url: &str,
        credential_provider: Arc<dyn HttpCredentialProvider>,
        request_timeout: Duration,
    ) -> Self {
        Self::with_credential_provider_and_headers(
            url,
            HashMap::new(),
            credential_provider,
            request_timeout,
        )
    }

    pub fn with_credential_provider_and_headers(
        url: &str,
        headers: HashMap<String, String>,
        credential_provider: Arc<dyn HttpCredentialProvider>,
        request_timeout: Duration,
    ) -> Self {
        Self::with_optional_credential_provider(
            url,
            headers,
            Some(credential_provider),
            request_timeout,
        )
    }

    fn with_optional_credential_provider(
        url: &str,
        headers: HashMap<String, String>,
        credential_provider: Option<Arc<dyn HttpCredentialProvider>>,
        request_timeout: Duration,
    ) -> Self {
        Self {
            url: url.to_string(),
            headers,
            credential_provider,
            client: reqwest::Client::new(),
            mode: Mutex::new(HttpMode::Unknown),
            session_id: Mutex::new(None),
            request_timeout,
            protocol_version: HTTP_PROTOCOL_VERSION.to_string(),
        }
    }

    pub fn protocol_version(&self) -> &str {
        &self.protocol_version
    }

    pub fn set_protocol_version(&mut self, version: &str) {
        self.protocol_version = version.to_string();
    }

    pub fn restart_with_protocol_version(&mut self, version: &str) {
        *self = Self::with_optional_credential_provider(
            &self.url,
            self.headers.clone(),
            self.credential_provider.clone(),
            self.request_timeout,
        );
        self.set_protocol_version(version);
    }

    pub fn set_request_timeout(&mut self, request_timeout: Duration) {
        self.request_timeout = request_timeout;
    }

    /// Send a JSON-RPC request and get the response.
    /// First attempts Streamable HTTP, falls back to SSE on failure.
    pub async fn send_request(
        &self,
        id: i64,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, RequestError> {
        self.send_request_with_timeout(id, method, params, self.request_timeout)
            .await
    }

    pub async fn send_request_with_timeout(
        &self,
        id: i64,
        method: &str,
        params: Option<Value>,
        timeout: Duration,
    ) -> Result<Value, RequestError> {
        let mut fallback_error = None;
        tokio::time::timeout(
            timeout,
            self.send_request_inner(id, method, params, &mut fallback_error),
        )
        .await
        .map_err(|_| {
            let error = RequestError::timeout(format!(
                "HTTP request timed out after {}",
                format_timeout_duration(timeout)
            ));
            match fallback_error {
                Some(original) => RequestError {
                    kind: error.kind,
                    ..original.with_fallback_error(&error)
                },
                None => error,
            }
        })?
    }

    async fn send_request_inner(
        &self,
        id: i64,
        method: &str,
        params: Option<Value>,
        fallback_error: &mut Option<RequestError>,
    ) -> Result<Value, RequestError> {
        let mut mode = self.mode.lock().await;
        match &mut *mode {
            HttpMode::Streamable => self
                .send_streamable_request(id, method, params)
                .await
                .map_err(StreamableError::into_request_error),
            HttpMode::Sse(state) => self.send_sse_request(state, id, method, params).await,
            HttpMode::Unknown => match self
                .send_streamable_request(id, method, params.clone())
                .await
            {
                Ok(value) => {
                    *mode = HttpMode::Streamable;
                    Ok(value)
                }
                Err(StreamableError::Unsupported(original)) if method == "initialize" => {
                    *fallback_error = Some(original.clone());
                    let fallback: Result<Value, RequestError> = async {
                        let mut state = self.open_sse().await?;
                        let value = self
                            .send_sse_request(&mut state, id, method, params)
                            .await?;
                        *mode = HttpMode::Sse(state);
                        Ok(value)
                    }
                    .await;
                    fallback.map_err(|error| original.with_fallback_error(&error))
                }
                Err(StreamableError::Unsupported(error)) => Err(error),
                Err(StreamableError::Failed(message)) => Err(message),
            },
        }
    }

    async fn send_streamable_request(
        &self,
        id: i64,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, StreamableError> {
        self.send_streamable_request_inner(id, method, params, true)
            .await
    }

    async fn send_streamable_request_inner(
        &self,
        id: i64,
        method: &str,
        params: Option<Value>,
        allow_retry: bool,
    ) -> Result<Value, StreamableError> {
        let mut request_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
        });
        if let Some(params) = params.clone() {
            request_body["params"] = params;
        }

        let builder = self
            .streamable_post_builder()
            .await?
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", &self.protocol_version);

        let response = builder
            .json(&request_body)
            .send()
            .await
            .map_err(|e| StreamableError::Failed(format!("HTTP request failed: {e}").into()))?;

        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED
            && allow_retry
            && self
                .handle_unauthorized()
                .await
                .map_err(StreamableError::Failed)?
        {
            return Box::pin(self.send_streamable_request_inner(id, method, params, false)).await;
        }
        if status == reqwest::StatusCode::FORBIDDEN {
            self.handle_insufficient_scope(response.headers())
                .await
                .map_err(StreamableError::Failed)?;
        }
        if !status.is_success() {
            return Err(http_response_error(response).await);
        }

        self.capture_streamable_session_id(method, response.headers())
            .await;

        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        if content_type.contains("text/event-stream") {
            let mut response = response;
            let mut buffer = String::new();
            read_sse_jsonrpc_response(&mut response, &mut buffer, Some(id), self.request_timeout)
                .await
                .map_err(StreamableError::Failed)
        } else {
            let body = response.json::<Value>().await.map_err(|e| {
                StreamableError::Failed(
                    format!("Failed to parse JSON response ({status}): {e}").into(),
                )
            })?;

            parse_response(&body).map_err(StreamableError::Failed)
        }
    }

    pub async fn send_notification(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<(), RequestError> {
        let mut mode = self.mode.lock().await;
        match &mut *mode {
            HttpMode::Streamable => self
                .send_streamable_notification(method, params)
                .await
                .map_err(StreamableError::into_request_error),
            HttpMode::Sse(state) => self.send_sse_notification(state, method, params).await,
            HttpMode::Unknown => match self
                .send_streamable_notification(method, params.clone())
                .await
            {
                Ok(()) => {
                    *mode = HttpMode::Streamable;
                    Ok(())
                }
                Err(error) => Err(error.into_request_error()),
            },
        }
    }

    async fn send_streamable_notification(
        &self,
        method: &str,
        params: Option<Value>,
    ) -> Result<(), StreamableError> {
        self.send_streamable_notification_inner(method, params, true)
            .await
    }

    async fn send_streamable_notification_inner(
        &self,
        method: &str,
        params: Option<Value>,
        allow_retry: bool,
    ) -> Result<(), StreamableError> {
        let request_body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params.clone().unwrap_or(Value::Null),
        });

        let response = self
            .streamable_post_builder()
            .await?
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", &self.protocol_version)
            .json(&request_body)
            .send()
            .await
            .map_err(|e| {
                StreamableError::Failed(format!("HTTP notification failed: {e}").into())
            })?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            && allow_retry
            && self
                .handle_unauthorized()
                .await
                .map_err(StreamableError::Failed)?
        {
            return Box::pin(self.send_streamable_notification_inner(method, params, false)).await;
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            self.handle_insufficient_scope(response.headers())
                .await
                .map_err(StreamableError::Failed)?;
        }
        if !response.status().is_success() {
            return Err(http_response_error(response).await);
        }
        Ok(())
    }

    async fn streamable_post_builder(&self) -> Result<reqwest::RequestBuilder, StreamableError> {
        let headers = self
            .request_headers()
            .await
            .map_err(StreamableError::Failed)?;
        let session_id = self.session_id.lock().await.clone();
        let mut builder = self.client.post(&self.url);
        for (key, value) in headers {
            builder = builder.header(key, value);
        }
        if let Some(session_id) = session_id {
            builder = builder.header(MCP_SESSION_ID_HEADER, session_id);
        }
        Ok(builder)
    }

    async fn handle_unauthorized(&self) -> Result<bool, RequestError> {
        match &self.credential_provider {
            Some(provider) => provider.on_unauthorized().await,
            None => Ok(false),
        }
    }

    async fn handle_insufficient_scope(
        &self,
        headers: &reqwest::header::HeaderMap,
    ) -> Result<(), RequestError> {
        let Some(provider) = &self.credential_provider else {
            return Ok(());
        };
        let challenge = headers
            .get("www-authenticate")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        provider.on_insufficient_scope(challenge).await
    }

    async fn capture_streamable_session_id(
        &self,
        method: &str,
        headers: &reqwest::header::HeaderMap,
    ) {
        if method != "initialize" {
            return;
        }
        let Some(session_id) = headers
            .get(MCP_SESSION_ID_HEADER)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        *self.session_id.lock().await = Some(session_id.to_string());
    }

    async fn request_headers(&self) -> Result<HashMap<String, String>, RequestError> {
        let mut headers = self.headers.clone();
        if let Some(provider) = &self.credential_provider {
            headers.retain(|name, _| !name.eq_ignore_ascii_case("authorization"));
            headers.extend(provider.headers().await?);
        }
        Ok(headers)
    }

    async fn open_sse(&self) -> Result<SseState, RequestError> {
        self.open_sse_inner(true).await
    }

    async fn open_sse_inner(&self, allow_retry: bool) -> Result<SseState, RequestError> {
        let mut builder = self.client.get(&self.url);
        for (key, value) in self.request_headers().await? {
            builder = builder.header(key, value);
        }
        let response = builder
            .header("accept", "text/event-stream")
            .header("mcp-protocol-version", &self.protocol_version)
            .send()
            .await
            .map_err(|e| format!("SSE connection failed: {e}"))?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            && allow_retry
            && self.handle_unauthorized().await?
        {
            return Box::pin(self.open_sse_inner(false)).await;
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            self.handle_insufficient_scope(response.headers()).await?;
        }
        if !response.status().is_success() {
            return Err(http_response_error(response).await.into_request_error());
        }

        if !response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|value| value.contains("text/event-stream"))
        {
            return Err("Legacy SSE endpoint did not return text/event-stream".into());
        }

        let mut state = SseState {
            endpoint: String::new(),
            response,
            buffer: String::new(),
        };
        loop {
            let event =
                read_next_sse_event(&mut state.response, &mut state.buffer, self.request_timeout)
                    .await?;
            if event.event.as_deref() == Some("endpoint") {
                state.endpoint = resolve_sse_endpoint(&self.url, &event.data)?;
                return Ok(state);
            }
        }
    }

    async fn send_sse_request(
        &self,
        state: &mut SseState,
        id: i64,
        method: &str,
        params: Option<Value>,
    ) -> Result<Value, RequestError> {
        let mut request_body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
        });
        if let Some(params) = params {
            request_body["params"] = params;
        }
        self.post_sse_message(state, &request_body).await?;
        read_sse_jsonrpc_response(
            &mut state.response,
            &mut state.buffer,
            Some(id),
            self.request_timeout,
        )
        .await
    }

    async fn send_sse_notification(
        &self,
        state: &mut SseState,
        method: &str,
        params: Option<Value>,
    ) -> Result<(), RequestError> {
        let request_body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params.unwrap_or(Value::Null),
        });
        self.post_sse_message(state, &request_body).await
    }

    async fn post_sse_message(
        &self,
        state: &SseState,
        message: &Value,
    ) -> Result<(), RequestError> {
        self.post_sse_message_inner(state, message, true).await
    }

    async fn post_sse_message_inner(
        &self,
        state: &SseState,
        message: &Value,
        allow_retry: bool,
    ) -> Result<(), RequestError> {
        let mut builder = self.client.post(&state.endpoint);
        for (key, value) in self.request_headers().await? {
            builder = builder.header(key, value);
        }
        let response = builder
            .header("accept", "application/json")
            .header("mcp-protocol-version", &self.protocol_version)
            .json(message)
            .send()
            .await
            .map_err(|e| format!("SSE message post failed: {e}"))?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            && allow_retry
            && self.handle_unauthorized().await?
        {
            return Box::pin(self.post_sse_message_inner(state, message, false)).await;
        }
        if response.status() == reqwest::StatusCode::FORBIDDEN {
            self.handle_insufficient_scope(response.headers()).await?;
        }
        if response.status().is_success() {
            Ok(())
        } else {
            Err(http_response_error(response).await.into_request_error())
        }
    }
}

impl StreamableError {
    fn into_request_error(self) -> RequestError {
        match self {
            Self::Unsupported(error) => error,
            Self::Failed(error) => error,
        }
    }
}

async fn http_response_error(mut response: reqwest::Response) -> StreamableError {
    const MAX_ERROR_BODY_BYTES: usize = 16 * 1024;
    let status = response.status();
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut read_error = None;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = MAX_ERROR_BODY_BYTES - bytes.len();
                bytes.extend_from_slice(&chunk[..chunk.len().min(remaining)]);
                if chunk.len() > remaining {
                    truncated = true;
                    break;
                }
            }
            Ok(None) => break,
            Err(error) => {
                read_error = Some(error);
                break;
            }
        }
    }
    let body = serde_json::from_slice::<Value>(&bytes).ok();
    let rpc = body
        .as_ref()
        .and_then(|body| body.get("error").map(RequestError::from_rpc));
    let mut error = rpc.unwrap_or_else(|| {
        let message = body
            .as_ref()
            .map(|body| {
                crate::sidecar::services::audit_redaction::redact_for_audit(body).to_string()
            })
            .unwrap_or_else(|| String::from_utf8_lossy(&bytes).trim().to_string());
        if message.is_empty() {
            format!("HTTP request failed: {status}").into()
        } else {
            message.into()
        }
    });
    error.http_status = Some(status.as_u16());
    if error.kind == super::request_error::RequestErrorKind::Rpc {
        error.message = format!("{REMOTE_MCP_ERROR_PREFIX}{}", error.message);
    }
    if truncated {
        error.message.push_str(" [response truncated]");
    }
    if let Some(read_error) = read_error {
        error
            .message
            .push_str(&format!("; response body read failed: {read_error}"));
    }
    if is_streamable_unsupported_status(status)
        && error.kind != super::request_error::RequestErrorKind::Rpc
        && !error.is_protocol_version_error()
    {
        StreamableError::Unsupported(error)
    } else {
        StreamableError::Failed(error)
    }
}

fn is_streamable_unsupported_status(status: reqwest::StatusCode) -> bool {
    matches!(status.as_u16(), 400 | 404 | 405 | 406 | 415)
}

async fn read_sse_jsonrpc_response(
    response: &mut reqwest::Response,
    buffer: &mut String,
    expected_id: Option<i64>,
    idle_timeout: Duration,
) -> Result<Value, RequestError> {
    loop {
        let event = read_next_sse_event(response, buffer, idle_timeout).await?;
        if event
            .event
            .as_deref()
            .is_some_and(|event| event != "message")
        {
            continue;
        }
        let parsed: Value =
            serde_json::from_str(&event.data).map_err(|e| format!("Invalid SSE data JSON: {e}"))?;
        if let Some(expected_id) = expected_id {
            if parsed.get("id").and_then(|v| v.as_i64()) != Some(expected_id) {
                continue;
            }
        }
        return parse_response(&parsed);
    }
}

async fn read_next_sse_event(
    response: &mut reqwest::Response,
    buffer: &mut String,
    idle_timeout: Duration,
) -> Result<SseEvent, RequestError> {
    loop {
        if let Some(event) = take_sse_event(buffer) {
            return Ok(event);
        }
        let chunk = tokio::time::timeout(idle_timeout, response.chunk())
            .await
            .map_err(|_| {
                RequestError::timeout(format!(
                    "SSE response timed out after {}",
                    format_timeout_duration(idle_timeout)
                ))
            })?
            .map_err(|e| RequestError::from(format!("Failed to read SSE response: {e}")))?;
        let Some(chunk) = chunk else {
            return Err("SSE stream closed before a response event".into());
        };
        buffer.push_str(&String::from_utf8_lossy(&chunk));
    }
}

fn take_sse_event(buffer: &mut String) -> Option<SseEvent> {
    loop {
        let (index, delimiter_len) = find_sse_event_boundary(buffer)?;
        let raw = buffer[..index].to_string();
        buffer.drain(..index + delimiter_len);
        if let Some(event) = parse_sse_event(&raw) {
            return Some(event);
        }
    }
}

fn find_sse_event_boundary(buffer: &str) -> Option<(usize, usize)> {
    let bytes = buffer.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let first_len = match bytes[index] {
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => 2,
            b'\r' | b'\n' => 1,
            _ => {
                index += 1;
                continue;
            }
        };
        let second = index + first_len;
        let second_len = match bytes.get(second) {
            Some(b'\r') if bytes.get(second + 1) == Some(&b'\n') => 2,
            Some(b'\r') | Some(b'\n') => 1,
            _ => {
                index += first_len;
                continue;
            }
        };
        return Some((index, first_len + second_len));
    }
    None
}

fn parse_sse_event(raw: &str) -> Option<SseEvent> {
    let mut event = None;
    let mut data = Vec::new();
    for line in raw.lines() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(value) = line.strip_prefix("event:") {
            event = Some(value.trim_start().to_string());
        } else if let Some(value) = line.strip_prefix("data:") {
            data.push(value.trim_start().to_string());
        }
    }
    if data.is_empty() {
        None
    } else {
        Some(SseEvent {
            event,
            data: data.join("\n"),
        })
    }
}

fn resolve_sse_endpoint(base_url: &str, endpoint: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(base_url).map_err(|e| format!("Invalid SSE URL: {e}"))?;
    let resolved = parsed
        .join(endpoint)
        .map_err(|e| format!("Invalid SSE endpoint: {e}"))?;
    if parsed.scheme() != resolved.scheme()
        || parsed.host_str() != resolved.host_str()
        || parsed.port_or_known_default() != resolved.port_or_known_default()
    {
        return Err("SSE endpoint must be on the same origin as the configured URL".to_string());
    }
    Ok(resolved.to_string())
}

/// Resolve header values that may contain `{env:VAR_NAME}` patterns.
pub fn resolve_http_headers(
    headers: Option<&HashMap<String, String>>,
    env: Option<&HashMap<String, String>>,
) -> HashMap<String, String> {
    resolve_http_headers_with_process_env(headers, env, |name| std::env::var(name).ok())
}

fn resolve_http_headers_with_process_env<F>(
    headers: Option<&HashMap<String, String>>,
    env: Option<&HashMap<String, String>>,
    process_env: F,
) -> HashMap<String, String>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(headers) = headers else {
        return HashMap::new();
    };
    headers
        .iter()
        .filter_map(|(k, v)| {
            let resolved = resolve_header_value_with_process_env(v, env, &process_env)?;
            Some((k.clone(), resolved))
        })
        .collect()
}

fn resolve_header_value_with_process_env<F>(
    value: &str,
    env: Option<&HashMap<String, String>>,
    process_env: &F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut missing = false;
    let re = ENV_PATTERN.get_or_init(|| {
        regex_lite::Regex::new(r"\{env:([A-Za-z_][A-Za-z0-9_]*)\}")
            .expect("static env placeholder regex must compile")
    });
    let resolved = re
        .replace_all(value, |caps: &regex_lite::Captures| {
            let var_name = &caps[1];
            if let Some(val) = env
                .and_then(|server_env| server_env.get(var_name))
                .cloned()
                .or_else(|| process_env(var_name))
            {
                return val;
            }
            missing = true;
            String::new()
        })
        .to_string();

    if missing {
        None
    } else {
        Some(resolved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::mcp::transport::mcp_client::{HttpConnectConfig, McpClient};
    use axum::{
        extract::State,
        http::{HeaderMap, StatusCode},
        response::{sse::Event, IntoResponse, Sse},
        routing::{get, post},
        Json, Router,
    };
    use futures::{stream::Stream, StreamExt};
    use std::convert::Infallible;
    use std::sync::Arc;
    use tokio::sync::{mpsc, Mutex};

    #[derive(Clone)]
    struct SseTestState {
        sender: mpsc::UnboundedSender<Value>,
        receiver: Arc<Mutex<Option<mpsc::UnboundedReceiver<Value>>>>,
    }

    async fn sse_endpoint(
        State(state): State<SseTestState>,
    ) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
        let receiver = state
            .receiver
            .lock()
            .await
            .take()
            .expect("test opens one SSE stream");
        let endpoint = futures::stream::once(async {
            Ok(Event::default().event("endpoint").data("/messages"))
        });
        let messages =
            tokio_stream::wrappers::UnboundedReceiverStream::new(receiver).map(|value| {
                Ok(Event::default()
                    .event("message")
                    .data(serde_json::to_string(&value).expect("json response should serialize")))
            });
        Sse::new(endpoint.chain(messages))
    }

    async fn message_endpoint(
        State(state): State<SseTestState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        state
            .sender
            .send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "ok": true }
            }))
            .expect("sse response should be queued");
        StatusCode::ACCEPTED
    }

    async fn delayed_progress_message_endpoint(
        State(state): State<SseTestState>,
        Json(body): Json<Value>,
    ) -> impl IntoResponse {
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        let sender = state.sender.clone();
        tokio::spawn(async move {
            for _ in 0..20 {
                tokio::time::sleep(Duration::from_millis(10)).await;
                let _ = sender.send(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": -1,
                    "result": { "keepalive": true }
                }));
            }
            let _ = sender.send(serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "ok": true }
            }));
        });
        StatusCode::ACCEPTED
    }

    async fn streamable_unsupported() -> impl IntoResponse {
        StatusCode::METHOD_NOT_ALLOWED
    }

    async fn delayed_streamable_json(Json(body): Json<Value>) -> impl IntoResponse {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        Json(serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "ok": true }
        }))
    }

    async fn streamable_session_endpoint(
        headers: HeaderMap,
        Json(body): Json<Value>,
    ) -> axum::response::Response {
        const SESSION_ID: &str = "test-session-123";

        let method = body.get("method").and_then(Value::as_str).unwrap_or("");
        let id = body.get("id").cloned().unwrap_or(Value::Null);
        let has_session = headers
            .get("mcp-session-id")
            .and_then(|value| value.to_str().ok())
            == Some(SESSION_ID);

        match method {
            "initialize" => (
                [("mcp-session-id", SESSION_ID)],
                Json(serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2024-11-05",
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "session-test", "version": "1.0.0" }
                    }
                })),
            )
                .into_response(),
            "notifications/initialized" if has_session => StatusCode::ACCEPTED.into_response(),
            "tools/list" if has_session => Json(serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [{
                        "name": "resolve-library-id",
                        "description": "Resolve docs",
                        "inputSchema": { "type": "object" }
                    }]
                }
            }))
            .into_response(),
            _ => session_required_error_response(),
        }
    }

    async fn streamable_jsonrpc_error() -> impl IntoResponse {
        session_required_error_response()
    }

    fn session_required_error_response() -> axum::response::Response {
        (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "jsonrpc": "2.0",
                "error": {
                    "code": -32000,
                    "message": "Bad Request: No valid session ID provided"
                },
                "id": null
            })),
        )
            .into_response()
    }

    #[test]
    fn sse_parser_skips_comments_and_accepts_crlf_delimiters() {
        let mut buffer =
            ": keep-alive\r\n\r\nevent: endpoint\r\ndata: /messages\r\n\r\n".to_string();

        let event = take_sse_event(&mut buffer).expect("endpoint event should parse");

        assert_eq!(event.event.as_deref(), Some("endpoint"));
        assert_eq!(event.data, "/messages");
        assert!(buffer.is_empty());
    }

    #[test]
    fn sse_parser_accepts_mixed_line_end_boundaries() {
        for delimiter in [
            "\r\n\r\n", "\r\n\n", "\r\n\r", "\n\r\n", "\n\n", "\n\r", "\r\r\n", "\r\r",
        ] {
            let mut buffer = format!(
                "event: message\r\ndata: first{delimiter}event: message\r\ndata: second{delimiter}"
            );

            let first = take_sse_event(&mut buffer).expect("first event should parse");
            let second = take_sse_event(&mut buffer).expect("second event should parse");

            assert_eq!(first.data, "first");
            assert_eq!(second.data, "second");
            assert!(buffer.is_empty());
        }
    }

    #[test]
    fn sse_parser_waits_for_split_mixed_boundary() {
        let mut buffer = "event: message\r\ndata: payload\n".to_string();
        assert!(take_sse_event(&mut buffer).is_none());

        buffer.push_str("\r\n");
        let event = take_sse_event(&mut buffer).expect("split boundary should parse");

        assert_eq!(event.data, "payload");
        assert!(buffer.is_empty());
    }

    #[test]
    fn sse_endpoint_must_stay_on_the_configured_origin() {
        assert_eq!(
            resolve_sse_endpoint("http://127.0.0.1:3000/sse", "/messages")
                .expect("relative endpoint should resolve"),
            "http://127.0.0.1:3000/messages"
        );
        assert_eq!(
            resolve_sse_endpoint(
                "http://127.0.0.1:3000/sse",
                "http://127.0.0.1:3000/messages"
            )
            .expect("same-origin absolute endpoint should resolve"),
            "http://127.0.0.1:3000/messages"
        );
        assert_eq!(
            resolve_sse_endpoint(
                "http://127.0.0.1:3000/sse",
                "https://attacker.example/messages"
            )
            .expect_err("cross-origin endpoint should be rejected"),
            "SSE endpoint must be on the same origin as the configured URL"
        );
    }

    #[test]
    fn resolve_http_headers_prefers_server_env_then_process_env_and_drops_missing_values() {
        let mut headers = HashMap::new();
        headers.insert(
            "Authorization".to_string(),
            "Bearer {env:MOOR_HEADER_TOKEN}".to_string(),
        );
        headers.insert(
            "X-Process".to_string(),
            "{env:MOOR_PROCESS_HEADER_TOKEN}".to_string(),
        );
        headers.insert(
            "X-Missing".to_string(),
            "{env:MOOR_MISSING_HEADER_TOKEN}".to_string(),
        );
        headers.insert("X-Static".to_string(), "static".to_string());

        let mut server_env = HashMap::new();
        server_env.insert("MOOR_HEADER_TOKEN".to_string(), "server-token".to_string());

        let resolved =
            resolve_http_headers_with_process_env(Some(&headers), Some(&server_env), |name| {
                match name {
                    "MOOR_HEADER_TOKEN" => Some("process-token".to_string()),
                    "MOOR_PROCESS_HEADER_TOKEN" => Some("process-fallback".to_string()),
                    _ => None,
                }
            });

        assert_eq!(
            resolved.get("Authorization").map(String::as_str),
            Some("Bearer server-token")
        );
        assert_eq!(
            resolved.get("X-Process").map(String::as_str),
            Some("process-fallback")
        );
        assert_eq!(resolved.get("X-Static").map(String::as_str), Some("static"));
        assert!(!resolved.contains_key("X-Missing"));
    }

    #[tokio::test]
    async fn independent_probe_timeout_preserves_tool_timeout_and_rpc_codes() {
        let app = Router::new().route("/mcp", post(|Json(body): Json<Value>| async move {
            if body["method"] == "ping" {
                tokio::time::sleep(Duration::from_millis(100)).await;
                Json(serde_json::json!({ "jsonrpc": "2.0", "id": body["id"], "error": { "code": -32601, "message": "Method not found" } }))
            } else { Json(serde_json::json!({ "jsonrpc": "2.0", "id": body["id"], "result": {} })) }
        }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let transport = HttpClientTransport::new(
            &format!("http://{addr}/mcp"),
            HashMap::new(),
            Duration::from_secs(30),
        );
        assert!(transport
            .send_request_with_timeout(1, "ping", None, Duration::from_millis(20))
            .await
            .unwrap_err()
            .message
            .contains("timed out"));
        assert_eq!(transport.request_timeout, Duration::from_secs(30));
        assert_eq!(
            transport
                .send_request_with_timeout(2, "ping", None, Duration::from_secs(1))
                .await
                .unwrap_err()
                .code,
            Some(-32601)
        );
        assert_eq!(
            transport
                .send_request(3, "tools/call", Some(serde_json::json!({})))
                .await
                .unwrap(),
            serde_json::json!({})
        );
        server.abort();
    }

    #[tokio::test]
    async fn request_falls_back_to_legacy_sse_transport() {
        let (sender, receiver) = mpsc::unbounded_channel();
        let state = SseTestState {
            sender,
            receiver: Arc::new(Mutex::new(Some(receiver))),
        };
        let app = Router::new()
            .route("/sse", get(sse_endpoint).post(streamable_unsupported))
            .route("/messages", post(message_endpoint))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("failed to bind test server");
        let addr = listener.local_addr().expect("failed to read local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("test server failed");
        });

        let transport = HttpClientTransport::new(
            &format!("http://{addr}/sse"),
            HashMap::new(),
            Duration::from_secs(30),
        );
        let result = transport
            .send_request(1, "initialize", Some(serde_json::json!({})))
            .await
            .expect("SSE fallback request should succeed");

        assert_eq!(result["ok"], true);
        server.abort();
    }

    #[tokio::test]
    async fn streamable_http_reuses_session_id_after_initialize() {
        let app = Router::new().route("/mcp", post(streamable_session_endpoint));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("failed to bind test server");
        let addr = listener.local_addr().expect("failed to read local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("test server failed");
        });

        let client = McpClient::connect_http(HttpConnectConfig {
            server_name: "session-test".to_string(),
            url: format!("http://{addr}/mcp"),
            headers: HashMap::new(),
            credential_provider: None,
            request_timeout_ms: 30_000,
        })
        .await
        .expect("handshake should reuse session header for initialized notification");
        let tools = client
            .list_tools()
            .await
            .expect("tools/list should reuse session header");

        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "resolve-library-id");
        server.abort();
    }

    #[tokio::test]
    async fn handshake_accepts_newer_negotiated_protocol_versions() {
        for (version, use_sse) in ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"]
            .into_iter()
            .flat_map(|version| [false, true].map(|use_sse| (version, use_sse)))
        {
            let negotiated = version.to_string();
            let methods = Arc::new(Mutex::new(Vec::new()));
            let received = methods.clone();
            let app = Router::new().route(
                "/mcp",
                post(move |headers: HeaderMap, Json(body): Json<Value>| {
                    let negotiated = negotiated.clone();
                    let received = received.clone();
                    async move {
                        let method = body["method"].as_str().unwrap_or_default();
                        received.lock().await.push(method.to_string());
                        if method == "initialize" {
                            assert_eq!(body["params"]["protocolVersion"], "2025-03-26");
                            assert_eq!(headers["mcp-protocol-version"], "2025-03-26");
                        } else {
                            assert_eq!(headers["mcp-protocol-version"], negotiated);
                            assert_eq!(headers["mcp-session-id"], "version-session");
                        }
                        let result = match method {
                            "initialize" => serde_json::json!({
                                "protocolVersion": negotiated,
                                "capabilities": { "tools": {} },
                                "serverInfo": { "name": "version-test", "version": "1.0.0" }
                            }),
                            "notifications/initialized" => {
                                return StatusCode::ACCEPTED.into_response();
                            }
                            "tools/list" => serde_json::json!({
                                "tools": [{ "name": "echo", "inputSchema": { "type": "object" } }]
                            }),
                            "tools/call" => {
                                assert_eq!(body["params"]["name"], "echo");
                                assert_eq!(body["params"]["arguments"], serde_json::json!({}));
                                serde_json::json!({ "content": [{ "type": "text", "text": "ok" }] })
                            }
                            _ => panic!("unexpected request: {method}"),
                        };
                        let response = serde_json::json!({
                            "jsonrpc": "2.0",
                            "id": body["id"],
                            "result": result
                        });
                        let response = if use_sse {
                            Sse::new(futures::stream::once(async move {
                                Ok::<_, Infallible>(Event::default().data(response.to_string()))
                            }))
                            .into_response()
                        } else {
                            Json(response).into_response()
                        };
                        ([("mcp-session-id", "version-session")], response).into_response()
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("failed to bind test server");
            let addr = listener.local_addr().expect("failed to read local addr");
            let server = tokio::spawn(async move {
                axum::serve(listener, app)
                    .await
                    .expect("test server failed");
            });

            let client = McpClient::connect_http(HttpConnectConfig {
                server_name: format!("version-{version}"),
                url: format!("http://{addr}/mcp"),
                headers: HashMap::new(),
                credential_provider: None,
                request_timeout_ms: 5_000,
            })
            .await
            .unwrap_or_else(|error| {
                panic!("handshake should accept negotiated version {version}: {error}")
            });
            let tools = client
                .list_tools()
                .await
                .unwrap_or_else(|error| panic!("tools/list should succeed for {version}: {error}"));
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0].name, "echo");
            let result = client
                .call_tool("echo", serde_json::json!({}))
                .await
                .expect("tools/call should use the negotiated session");
            assert_eq!(result["content"][0]["text"], "ok");
            assert_eq!(
                *methods.lock().await,
                [
                    "initialize",
                    "notifications/initialized",
                    "tools/list",
                    "tools/call"
                ]
            );
            server.abort();
        }
    }

    #[tokio::test]
    async fn handshake_rejects_unknown_negotiated_protocol_version() {
        for result in [
            serde_json::json!({ "protocolVersion": "2099-01-01" }),
            serde_json::json!({ "protocolVersion": 20251125 }),
            serde_json::json!({}),
        ] {
            let requests = Arc::new(Mutex::new(Vec::new()));
            let received = requests.clone();
            let app = Router::new().route(
                "/mcp",
                post(move |Json(body): Json<Value>| {
                    let result = result.clone();
                    let received = received.clone();
                    async move {
                        received.lock().await.push(body["method"].clone());
                        Json(serde_json::json!({
                            "jsonrpc": "2.0", "id": body["id"], "result": result
                        }))
                    }
                }),
            );
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("failed to bind test server");
            let addr = listener.local_addr().expect("failed to read local addr");
            let server = tokio::spawn(async move {
                axum::serve(listener, app)
                    .await
                    .expect("test server failed");
            });

            let error = match McpClient::connect_http(HttpConnectConfig {
                server_name: "future".to_string(),
                url: format!("http://{addr}/mcp"),
                headers: HashMap::new(),
                credential_provider: None,
                request_timeout_ms: 5_000,
            })
            .await
            {
                Ok(_) => panic!("unknown negotiated protocol version should fail"),
                Err(error) => error,
            };

            assert!(
                error.message.contains("protocolVersion")
                    || error
                        .message
                        .contains("Unsupported negotiated MCP protocol version")
            );
            assert_eq!(*requests.lock().await, [serde_json::json!("initialize")]);
            server.abort();
        }
    }

    #[tokio::test]
    async fn handshake_retries_only_explicit_protocol_version_errors() {
        for (version_error, fallback_fails) in [(true, false), (true, true), (false, false)] {
            let versions = Arc::new(Mutex::new(Vec::new()));
            let received = versions.clone();
            let app = Router::new().route("/mcp", post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let received = received.clone();
                async move {
                    assert_eq!(headers["x-client-token"], "test-token");
                    let method = body["method"].as_str().unwrap();
                    if method == "notifications/initialized" {
                        assert_eq!(headers["mcp-protocol-version"], "2024-11-05");
                        return StatusCode::ACCEPTED.into_response();
                    }
                    assert_eq!(method, "initialize");
                    assert!(headers.get("mcp-session-id").is_none());
                    let version = body["params"]["protocolVersion"].as_str().unwrap();
                    assert_eq!(headers["mcp-protocol-version"], version);
                    let mut versions = received.lock().await;
                    versions.push(version.to_string());
                    let result = if versions.len() == 1 {
                        serde_json::json!({ "error": {
                            "code": -32602,
                            "message": if version_error { "Unsupported protocol version" } else { "Invalid parameters" }
                        } })
                    } else if fallback_fails {
                        serde_json::json!({ "error": {
                            "code": -32001, "message": "Legacy initialization failed", "data": { "attempt": "legacy" }
                        } })
                    } else {
                        serde_json::json!({ "result": {
                            "protocolVersion": "2024-11-05", "capabilities": {},
                            "serverInfo": { "name": "legacy", "version": "1" }
                        } })
                    };
                    let mut response = result;
                    response["jsonrpc"] = "2.0".into();
                    response["id"] = body["id"].clone();
                    ([("mcp-session-id", "attempt-session")], Json(response)).into_response()
                }
            }));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            let result = McpClient::connect_http(HttpConnectConfig {
                server_name: "fallback-test".to_string(),
                url: format!("http://{addr}/mcp"),
                headers: HashMap::from([("x-client-token".to_string(), "test-token".to_string())]),
                credential_provider: None,
                request_timeout_ms: 5_000,
            })
            .await;
            if version_error && !fallback_fails {
                assert!(result.is_ok(), "legacy fallback should succeed");
            } else {
                let error = result.err().expect("initialization should fail");
                assert_eq!(
                    error.code,
                    Some(if fallback_fails { -32001 } else { -32602 })
                );
                if fallback_fails {
                    assert!(error.message.contains("Legacy initialization failed"));
                    assert!(error.message.contains("initial version attempt failed"));
                    assert_eq!(error.data, Some(serde_json::json!({ "attempt": "legacy" })));
                }
            }
            let expected = if version_error {
                vec!["2025-03-26", "2024-11-05"]
            } else {
                vec!["2025-03-26"]
            };
            assert_eq!(*versions.lock().await, expected);
            server.abort();
        }
    }

    #[tokio::test]
    async fn streamable_http_error_response_uses_jsonrpc_message() {
        let app = Router::new().route("/mcp", post(streamable_jsonrpc_error));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("failed to bind test server");
        let addr = listener.local_addr().expect("failed to read local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("test server failed");
        });

        let transport = HttpClientTransport::new(
            &format!("http://{addr}/mcp"),
            HashMap::new(),
            Duration::from_secs(30),
        );
        let err = transport
            .send_request(1, "tools/list", Some(serde_json::json!({})))
            .await
            .expect_err("JSON-RPC error body should be returned as a transport error");

        assert_eq!(
            err.message,
            "Remote MCP server error: Bad Request: No valid session ID provided"
        );
        server.abort();
    }

    #[tokio::test]
    async fn streamable_json_response_uses_configured_request_timeout() {
        let app = Router::new().route("/mcp", post(delayed_streamable_json));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("failed to bind test server");
        let addr = listener.local_addr().expect("failed to read local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("test server failed");
        });

        let transport = HttpClientTransport::new(
            &format!("http://{addr}/mcp"),
            HashMap::new(),
            Duration::from_millis(50),
        );
        let err = transport
            .send_request(1, "initialize", Some(serde_json::json!({})))
            .await
            .expect_err("slow JSON response should time out");

        assert_eq!(
            err.kind,
            crate::sidecar::mcp::transport::request_error::RequestErrorKind::Timeout,
            "{:?}",
            err.message
        );
        assert!(err.message.contains("timed out"));
        server.abort();
    }

    #[tokio::test]
    async fn sse_fallback_request_uses_overall_request_timeout() {
        let (sender, receiver) = mpsc::unbounded_channel();
        let state = SseTestState {
            sender,
            receiver: Arc::new(Mutex::new(Some(receiver))),
        };
        let app = Router::new()
            .route("/sse", get(sse_endpoint).post(streamable_unsupported))
            .route("/messages", post(delayed_progress_message_endpoint))
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("failed to bind test server");
        let addr = listener.local_addr().expect("failed to read local addr");
        let server = tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("test server failed");
        });

        let transport = HttpClientTransport::new(
            &format!("http://{addr}/sse"),
            HashMap::new(),
            Duration::from_millis(50),
        );
        let err = transport
            .send_request(1, "initialize", Some(serde_json::json!({})))
            .await
            .expect_err("SSE fallback request should use the overall request timeout");

        assert!(err.message.contains("timed out after 50ms"));
        server.abort();
    }

    struct RotatingCredentials {
        next: std::sync::atomic::AtomicUsize,
    }

    impl HttpCredentialProvider for RotatingCredentials {
        fn headers(
            &self,
        ) -> futures::future::BoxFuture<'static, Result<HashMap<String, String>, RequestError>>
        {
            let next = self.next.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            Box::pin(async move {
                Ok(HashMap::from([(
                    "authorization".to_string(),
                    format!("Bearer token-{next}"),
                )]))
            })
        }
    }

    #[tokio::test]
    async fn streamable_requests_resolve_credentials_for_each_request() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let app = Router::new().route(
            "/mcp",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let sender = sender.clone();
                async move {
                    sender
                        .send(
                            headers
                                .get("authorization")
                                .and_then(|value| value.to_str().ok())
                                .unwrap_or_default()
                                .to_string(),
                        )
                        .unwrap();
                    Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": body["id"],
                        "result": {}
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let transport = HttpClientTransport::with_credential_provider(
            &format!("http://{addr}/mcp"),
            Arc::new(RotatingCredentials {
                next: std::sync::atomic::AtomicUsize::new(0),
            }),
            Duration::from_secs(1),
        );

        transport.send_request(1, "ping", None).await.unwrap();
        transport.send_request(2, "ping", None).await.unwrap();

        assert_eq!(receiver.recv().await.as_deref(), Some("Bearer token-1"));
        assert_eq!(receiver.recv().await.as_deref(), Some("Bearer token-2"));
        server.abort();
    }

    #[tokio::test]
    async fn legacy_sse_connection_and_messages_resolve_credentials_for_each_request() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let (rpc_sender, rpc_receiver) = mpsc::unbounded_channel();
        let state = SseTestState {
            sender: rpc_sender,
            receiver: Arc::new(Mutex::new(Some(rpc_receiver))),
        };
        let sse_sender = sender.clone();
        let message_sender = sender.clone();
        let app = Router::new()
            .route(
                "/sse",
                get(move |state: State<SseTestState>, headers: HeaderMap| {
                    let sender = sse_sender.clone();
                    async move {
                        sender
                            .send(
                                headers
                                    .get("authorization")
                                    .and_then(|value| value.to_str().ok())
                                    .unwrap_or_default()
                                    .to_string(),
                            )
                            .unwrap();
                        sse_endpoint(state).await
                    }
                })
                .post(streamable_unsupported),
            )
            .route(
                "/messages",
                post(
                    move |state: State<SseTestState>, headers: HeaderMap, body: Json<Value>| {
                        let sender = message_sender.clone();
                        async move {
                            sender
                                .send(
                                    headers
                                        .get("authorization")
                                        .and_then(|value| value.to_str().ok())
                                        .unwrap_or_default()
                                        .to_string(),
                                )
                                .unwrap();
                            message_endpoint(state, body).await
                        }
                    },
                ),
            )
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        let transport = HttpClientTransport::with_credential_provider(
            &format!("http://{addr}/sse"),
            Arc::new(RotatingCredentials {
                next: std::sync::atomic::AtomicUsize::new(0),
            }),
            Duration::from_secs(1),
        );

        transport
            .send_request(1, "initialize", Some(serde_json::json!({})))
            .await
            .unwrap();

        assert_eq!(receiver.recv().await.as_deref(), Some("Bearer token-2"));
        assert_eq!(receiver.recv().await.as_deref(), Some("Bearer token-3"));
        server.abort();
    }

    #[tokio::test]
    async fn mcp_client_uses_server_credential_provider_throughout_handshake() {
        let (sender, mut receiver) = mpsc::unbounded_channel();
        let app = Router::new().route(
            "/mcp",
            post(move |headers: HeaderMap, Json(body): Json<Value>| {
                let sender = sender.clone();
                async move {
                    assert_eq!(headers.get_all("authorization").iter().count(), 1);
                    sender
                        .send((
                            headers
                                .get("authorization")
                                .and_then(|value| value.to_str().ok())
                                .unwrap_or_default()
                                .to_string(),
                            headers
                                .get("x-custom")
                                .and_then(|value| value.to_str().ok())
                                .unwrap_or_default()
                                .to_string(),
                        ))
                        .unwrap();
                    let method = body["method"].as_str().unwrap_or_default();
                    let result = match method {
                        "initialize" => serde_json::json!({
                            "protocolVersion": HTTP_PROTOCOL_VERSION,
                            "capabilities": { "tools": {} },
                            "serverInfo": { "name": "protected", "version": "1.0.0" }
                        }),
                        "tools/list" => serde_json::json!({ "tools": [] }),
                        _ => serde_json::json!({}),
                    };
                    Json(serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": body["id"],
                        "result": result
                    }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = McpClient::connect_http(HttpConnectConfig {
            server_name: "protected".to_string(),
            url: format!("http://{addr}/mcp"),
            headers: HashMap::from([
                ("Authorization".to_string(), "Bearer manual".to_string()),
                ("x-custom".to_string(), "preserved".to_string()),
            ]),
            credential_provider: Some(Arc::new(RotatingCredentials {
                next: std::sync::atomic::AtomicUsize::new(0),
            })),
            request_timeout_ms: 1_000,
        })
        .await
        .unwrap();
        client.list_tools().await.unwrap();

        for token in ["Bearer token-1", "Bearer token-2", "Bearer token-3"] {
            assert_eq!(
                receiver.recv().await,
                Some((token.to_string(), "preserved".to_string()))
            );
        }
        server.abort();
    }
}
