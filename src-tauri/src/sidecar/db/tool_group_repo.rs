use super::Database;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const NOT_FOUND: &str = "TOOL_GROUP_NOT_FOUND";
const DUPLICATE_NAME: &str = "TOOL_GROUP_DUPLICATE_NAME";
const DUPLICATE_TOOL: &str = "TOOL_GROUP_DUPLICATE_TOOL";
const INVALID_TOOL: &str = "TOOL_GROUP_INVALID_TOOL";
const SQLITE_CONSTRAINT_UNIQUE: i32 = 2067;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolGroupToolInput {
    pub server_id: String,
    pub tool_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolGroupTool {
    pub server_id: String,
    pub tool_name: String,
    pub server_name: String,
    pub exposed_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolGroup {
    pub id: String,
    pub name: String,
    pub tools: Vec<ToolGroupTool>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug)]
pub enum ToolGroupError {
    NotFound,
    DuplicateName,
    DuplicateTool,
    InvalidTool(String),
    Storage(String),
}

pub struct ToolGroupRepository<'a> {
    db: &'a Database,
}

impl<'a> ToolGroupRepository<'a> {
    pub fn new(db: &'a Database) -> Self {
        Self { db }
    }

    pub fn find_all(&self) -> Result<Vec<ToolGroup>, ToolGroupError> {
        let groups = self
            .db
            .query_all(
                "SELECT id, name, created_at, updated_at FROM tool_groups ORDER BY name COLLATE NOCASE",
                &[],
                map_group,
            )
            .map_err(ToolGroupError::Storage)?;
        groups
            .into_iter()
            .map(|group| self.with_tools(group))
            .collect()
    }

    pub fn find_by_id(&self, id: &str) -> Result<Option<ToolGroup>, ToolGroupError> {
        let group = self
            .db
            .query_one(
                "SELECT id, name, created_at, updated_at FROM tool_groups WHERE id = ?1",
                &[&id],
                map_group,
            )
            .map_err(ToolGroupError::Storage)?;
        group.map(|group| self.with_tools(group)).transpose()
    }

    pub fn create(
        &self,
        name: &str,
        tools: &[ToolGroupToolInput],
    ) -> Result<ToolGroup, ToolGroupError> {
        let id = uuid::Uuid::new_v4().to_string();
        let now = chrono::Utc::now().to_rfc3339();
        self.db
            .transaction(|conn| {
                conn.execute(
                    "INSERT INTO tool_groups (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
                    rusqlite::params![&id, name, &now],
                )
                .map_err(|error| match error {
                    rusqlite::Error::SqliteFailure(failure, _)
                        if failure.extended_code == SQLITE_CONSTRAINT_UNIQUE =>
                    {
                        DUPLICATE_NAME.into()
                    }
                    other => other.to_string(),
                })?;
                write_tools(conn, &id, tools)
            })
            .map_err(classify_error)?;
        self.find_by_id(&id)?.ok_or(ToolGroupError::NotFound)
    }

    pub fn update(
        &self,
        id: &str,
        name: &str,
        tools: &[ToolGroupToolInput],
    ) -> Result<ToolGroup, ToolGroupError> {
        let now = chrono::Utc::now().to_rfc3339();
        self.db
            .transaction(|conn| {
                let updated = conn
                    .execute(
                        "UPDATE tool_groups SET name = ?2, updated_at = ?3 WHERE id = ?1",
                        rusqlite::params![id, name, &now],
                    )
                    .map_err(|error| match error {
                        rusqlite::Error::SqliteFailure(failure, _)
                            if failure.extended_code == SQLITE_CONSTRAINT_UNIQUE =>
                        {
                            DUPLICATE_NAME.into()
                        }
                        other => other.to_string(),
                    })?;
                if updated == 0 {
                    return Err(NOT_FOUND.into());
                }
                conn.execute("DELETE FROM tool_group_items WHERE group_id = ?1", [id])
                    .map_err(|error| error.to_string())?;
                write_tools(conn, id, tools)
            })
            .map_err(classify_error)?;
        self.find_by_id(id)?.ok_or(ToolGroupError::NotFound)
    }

    pub fn remove(&self, id: &str) -> Result<(), ToolGroupError> {
        self.db
            .transaction(|conn| {
                let removed = conn
                    .execute("DELETE FROM tool_groups WHERE id = ?1", [id])
                    .map_err(|error| error.to_string())?;
                if removed == 0 {
                    return Err(NOT_FOUND.into());
                }
                Ok(())
            })
            .map_err(classify_error)
    }

    fn with_tools(&self, group: ToolGroup) -> Result<ToolGroup, ToolGroupError> {
        let tools = self
            .db
            .query_all(
                "SELECT tgi.server_id, tgi.tool_name, ms.name AS server_name, td.exposed_name
                 FROM tool_group_items tgi
                 JOIN mcp_servers ms ON ms.id = tgi.server_id
                 JOIN tool_discoveries td ON td.server_id = tgi.server_id AND td.tool_name = tgi.tool_name
                 WHERE tgi.group_id = ?1
                 ORDER BY ms.name COLLATE NOCASE, tgi.tool_name",
                &[&group.id],
                |row| {
                    Ok(ToolGroupTool {
                        server_id: row.get("server_id")?,
                        tool_name: row.get("tool_name")?,
                        server_name: row.get("server_name")?,
                        exposed_name: row.get("exposed_name")?,
                    })
                },
            )
            .map_err(ToolGroupError::Storage)?;
        Ok(ToolGroup { tools, ..group })
    }
}

fn map_group(row: &rusqlite::Row<'_>) -> rusqlite::Result<ToolGroup> {
    Ok(ToolGroup {
        id: row.get("id")?,
        name: row.get("name")?,
        tools: vec![],
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn write_tools(
    conn: &Connection,
    group_id: &str,
    tools: &[ToolGroupToolInput],
) -> Result<(), String> {
    let mut seen = HashSet::new();
    for tool in tools {
        if !seen.insert((&tool.server_id, &tool.tool_name)) {
            return Err(DUPLICATE_TOOL.into());
        }
        let exists = conn
            .query_row(
                "SELECT 1 FROM tool_discoveries WHERE server_id = ?1 AND tool_name = ?2",
                rusqlite::params![&tool.server_id, &tool.tool_name],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| error.to_string())?;
        if exists.is_none() {
            return Err(format!(
                "{INVALID_TOOL}:{}:{}",
                tool.server_id, tool.tool_name
            ));
        }
        conn.execute(
            "INSERT INTO tool_group_items (group_id, server_id, tool_name) VALUES (?1, ?2, ?3)",
            rusqlite::params![group_id, &tool.server_id, &tool.tool_name],
        )
        .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn classify_error(error: String) -> ToolGroupError {
    if error.starts_with(NOT_FOUND) {
        ToolGroupError::NotFound
    } else if error.starts_with(DUPLICATE_NAME) {
        ToolGroupError::DuplicateName
    } else if error.starts_with(DUPLICATE_TOOL) {
        ToolGroupError::DuplicateTool
    } else if let Some(tool) = error.strip_prefix(INVALID_TOOL) {
        ToolGroupError::InvalidTool(tool.trim_start_matches(':').to_string())
    } else {
        ToolGroupError::Storage(error)
    }
}
