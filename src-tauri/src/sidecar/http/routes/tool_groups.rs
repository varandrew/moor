use crate::sidecar::db::tool_group_repo::{
    ToolGroupError, ToolGroupRepository, ToolGroupToolInput,
};
use crate::sidecar::http::app_error::AppError;
use crate::sidecar::http::AppState;
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::Json,
    routing::{get, put},
    Router,
};
use serde::Deserialize;
use std::sync::Arc;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/tool-groups", get(list).post(create))
        .route("/api/tool-groups/{id}", put(update).delete(remove))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolGroupInput {
    name: String,
    tools: Option<Vec<ToolGroupToolInput>>,
}

async fn list(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Vec<crate::sidecar::db::tool_group_repo::ToolGroup>>, AppError> {
    let groups = ToolGroupRepository::new(&state.db)
        .find_all()
        .map_err(map_error)?;
    Ok(Json(groups))
}

async fn create(
    State(state): State<Arc<AppState>>,
    Json(input): Json<ToolGroupInput>,
) -> Result<
    (
        StatusCode,
        Json<crate::sidecar::db::tool_group_repo::ToolGroup>,
    ),
    AppError,
> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::validation("Tool Group name is required"));
    }
    let group = ToolGroupRepository::new(&state.db)
        .create(name, input.tools.as_deref().unwrap_or_default())
        .map_err(map_error)?;
    state
        .event_bus
        .emit(crate::sidecar::services::event_bus::Evt::ToolsChanged {
            reason: "tool_group".into(),
        });
    Ok((StatusCode::CREATED, Json(group)))
}

async fn update(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
    Json(input): Json<ToolGroupInput>,
) -> Result<Json<crate::sidecar::db::tool_group_repo::ToolGroup>, AppError> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(AppError::validation("Tool Group name is required"));
    }
    let group = ToolGroupRepository::new(&state.db)
        .update(&id, name, input.tools.as_deref().unwrap_or_default())
        .map_err(map_error)?;
    state
        .event_bus
        .emit(crate::sidecar::services::event_bus::Evt::ToolsChanged {
            reason: "tool_group".into(),
        });
    Ok(Json(group))
}

async fn remove(
    Path(id): Path<String>,
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, AppError> {
    ToolGroupRepository::new(&state.db)
        .remove(&id)
        .map_err(map_error)?;
    state
        .event_bus
        .emit(crate::sidecar::services::event_bus::Evt::ToolsChanged {
            reason: "tool_group".into(),
        });
    Ok(Json(serde_json::json!({"success": true})))
}

fn map_error(error: ToolGroupError) -> AppError {
    match error {
        ToolGroupError::NotFound => AppError::not_found("Tool Group not found"),
        ToolGroupError::DuplicateName => AppError::conflict(
            "DUPLICATE_TOOL_GROUP_NAME",
            "A Tool Group with this name already exists",
        ),
        ToolGroupError::DuplicateTool => {
            AppError::validation("A Tool can appear only once in a Tool Group")
        }
        ToolGroupError::InvalidTool(tool) => AppError::validation(format!("Unknown Tool: {tool}")),
        ToolGroupError::Storage(message) => {
            AppError::internal_public(message, "Failed to save Tool Group. Please try again.")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sidecar::db::server_repo::{ServerInsertInput, ServerRepository};
    use crate::sidecar::db::tool_discovery_repo::{ToolDiscoveryRepository, ToolInsert};
    use axum::{
        body::Body,
        http::{Method, Request, StatusCode},
        response::Response,
    };
    use serde_json::{json, Value};
    use std::time::SystemTime;
    use tower::ServiceExt;

    fn test_state(test_name: &str) -> (std::path::PathBuf, Arc<AppState>) {
        let timestamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("system time")
            .as_nanos();
        let data_dir = std::env::temp_dir().join(format!(
            "moor-tool-groups-{test_name}-{timestamp}-{}",
            uuid::Uuid::new_v4()
        ));
        let state = AppState::for_test(&data_dir);
        for (id, name) in [("server-a", "Alpha"), ("server-b", "Beta")] {
            ServerRepository::new(&state.db)
                .insert_one_with_id(
                    id,
                    0,
                    &ServerInsertInput {
                        name: name.into(),
                        connection_type: "http".into(),
                        command: None,
                        args: None,
                        url: Some("http://127.0.0.1:3000/mcp".into()),
                        env: None,
                        headers: None,
                        working_dir: None,
                        auto_start: false,
                    },
                )
                .expect("failed to insert server");
            ToolDiscoveryRepository::new(&state.db)
                .replace_tools_for_server(
                    id,
                    &[ToolInsert {
                        name: "search".into(),
                        description: Some("Search".into()),
                        input_schema: Some(json!({"type": "object"})),
                    }],
                )
                .expect("failed to insert tool");
        }
        (data_dir, state)
    }

    async fn request(
        app: Router,
        method: Method,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let mut builder = Request::builder()
            .method(method)
            .uri(uri)
            .header("x-moor-token", "test-token");
        let body = if let Some(value) = body {
            builder = builder.header("content-type", "application/json");
            Body::from(value.to_string())
        } else {
            Body::empty()
        };
        let response: Response = app
            .oneshot(builder.body(body).unwrap())
            .await
            .expect("request should succeed");
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body should be readable");
        let value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).expect("valid JSON")
        };
        (status, value)
    }

    #[tokio::test]
    async fn creates_and_lists_a_cross_server_tool_group() {
        let (data_dir, state) = test_state("create");
        let app = crate::sidecar::http::create_app(state);
        let (status, created) = request(
            app.clone(),
            Method::POST,
            "/api/tool-groups",
            Some(json!({
                "name": "Research",
                "tools": [
                    {"serverId": "server-a", "toolName": "search"},
                    {"serverId": "server-b", "toolName": "search"}
                ]
            })),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{created}");
        assert_eq!(created["name"], "Research");
        assert_eq!(created["tools"].as_array().unwrap().len(), 2);
        let (status, shared) = request(
            app.clone(),
            Method::POST,
            "/api/tool-groups",
            Some(json!({"name": "Shared", "tools": [
                {"serverId": "server-a", "toolName": "search"}
            ]})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{shared}");
        assert_eq!(shared["tools"][0]["serverId"], "server-a");

        drop(app);
        let reopened = crate::sidecar::http::create_app(AppState::for_test(&data_dir));
        let (status, listed) = request(reopened, Method::GET, "/api/tool-groups", None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(listed.as_array().unwrap().len(), 2);
        assert_eq!(listed[0]["id"], created["id"]);
        assert_eq!(listed[0]["tools"][0]["serverName"], "Alpha");
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn validates_and_updates_groups_atomically_and_deletes_only_the_group() {
        let (data_dir, state) = test_state("update");
        let app = crate::sidecar::http::create_app(state);
        let (status, empty) = request(
            app.clone(),
            Method::POST,
            "/api/tool-groups",
            Some(json!({"name": "Empty", "tools": []})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(empty["tools"].as_array().unwrap().len(), 0);
        let group_id = empty["id"].as_str().unwrap();

        let (status, duplicate_name) = request(
            app.clone(),
            Method::POST,
            "/api/tool-groups",
            Some(json!({"name": "empty", "tools": []})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{duplicate_name}");
        for body in [
            json!({"name": "Duplicate", "tools": [
                {"serverId": "server-a", "toolName": "search"},
                {"serverId": "server-a", "toolName": "search"}
            ]}),
            json!({"name": "Invalid", "tools": [
                {"serverId": "server-a", "toolName": "missing"}
            ]}),
        ] {
            let (status, error) =
                request(app.clone(), Method::POST, "/api/tool-groups", Some(body)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{error}");
        }
        let (_, listed) = request(app.clone(), Method::GET, "/api/tool-groups", None).await;
        assert_eq!(listed.as_array().unwrap().len(), 1);

        let update_uri = format!("/api/tool-groups/{group_id}");
        let (status, updated) = request(
            app.clone(),
            Method::PUT,
            &update_uri,
            Some(json!({"name": "Updated", "tools": [
                {"serverId": "server-b", "toolName": "search"}
            ]})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{updated}");
        assert_eq!(updated["name"], "Updated");
        assert_eq!(updated["tools"].as_array().unwrap().len(), 1);
        let (status, _failed) = request(
            app.clone(),
            Method::PUT,
            &update_uri,
            Some(json!({"name": "Broken", "tools": [
                {"serverId": "missing", "toolName": "search"}
            ]})),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (_, after_failure) = request(app.clone(), Method::GET, "/api/tool-groups", None).await;
        assert_eq!(after_failure[0]["name"], "Updated");
        assert_eq!(after_failure[0]["tools"][0]["serverId"], "server-b");

        let (status, _) = request(app.clone(), Method::DELETE, &update_uri, None).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _) = request(app.clone(), Method::DELETE, &update_uri, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (_, servers) = request(app, Method::GET, "/api/servers", None).await;
        assert_eq!(servers.as_array().unwrap().len(), 2);
        let _ = std::fs::remove_dir_all(data_dir);
    }

    #[tokio::test]
    async fn deleted_servers_and_tools_are_removed_from_group_membership() {
        let (data_dir, state) = test_state("cascade");
        let db = state.db.clone();
        let app = crate::sidecar::http::create_app(state);
        let (_, created) = request(
            app.clone(),
            Method::POST,
            "/api/tool-groups",
            Some(json!({"name": "Research", "tools": [
                {"serverId": "server-a", "toolName": "search"},
                {"serverId": "server-b", "toolName": "search"}
            ]})),
        )
        .await;
        assert_eq!(created["tools"].as_array().unwrap().len(), 2);

        db.run("DELETE FROM mcp_servers WHERE id = 'server-a'", &[])
            .expect("failed to delete server");
        let (_, listed) = request(app.clone(), Method::GET, "/api/tool-groups", None).await;
        assert_eq!(listed[0]["tools"].as_array().unwrap().len(), 1);
        assert_eq!(listed[0]["tools"][0]["serverId"], "server-b");
        db.run(
            "DELETE FROM tool_discoveries WHERE server_id = 'server-b'",
            &[],
        )
        .expect("failed to delete tool");
        let (_, listed) = request(app, Method::GET, "/api/tool-groups", None).await;
        assert_eq!(listed[0]["tools"].as_array().unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(data_dir);
    }
}
