use super::Database;

pub fn run_migrations(db: &Database) -> Result<(), String> {
    db.exec(
        "CREATE TABLE IF NOT EXISTS profiles (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            is_active INTEGER NOT NULL DEFAULT 0,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS mcp_servers (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL,
            connection_type TEXT NOT NULL CHECK(connection_type IN ('stdio', 'http')),
            command TEXT,
            args TEXT,
            url TEXT,
            env TEXT,
            headers TEXT,
            working_dir TEXT,
            auto_start INTEGER NOT NULL DEFAULT 0,
            sort_order INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'stopped' CHECK(status IN ('stopped', 'starting', 'running', 'error')),
            error_message TEXT,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS profile_servers (
            profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            server_id TEXT NOT NULL REFERENCES mcp_servers(id) ON DELETE CASCADE,
            enabled INTEGER NOT NULL DEFAULT 1,
            disabled_tools TEXT NOT NULL DEFAULT '[]',
            pinned_tools TEXT NOT NULL DEFAULT '[]',
            PRIMARY KEY (profile_id, server_id)
        );

        CREATE TABLE IF NOT EXISTS tool_discoveries (
            server_id TEXT NOT NULL REFERENCES mcp_servers(id) ON DELETE CASCADE,
            tool_name TEXT NOT NULL,
            exposed_name TEXT NOT NULL,
            description TEXT,
            input_schema TEXT,
            risk_level TEXT NOT NULL DEFAULT 'unknown',
            risk_source TEXT NOT NULL DEFAULT 'heuristic',
            discovered_at TEXT NOT NULL,
            PRIMARY KEY (server_id, tool_name)
        );

        CREATE TABLE IF NOT EXISTS audit_logs (
            id TEXT PRIMARY KEY,
            timestamp TEXT NOT NULL,
            profile_id TEXT REFERENCES profiles(id) ON DELETE SET NULL,
            server_id TEXT REFERENCES mcp_servers(id),
            tool_name TEXT NOT NULL,
            arguments TEXT,
            result TEXT,
            error TEXT,
            duration_ms INTEGER,
            agent_info TEXT,
            via TEXT NOT NULL DEFAULT 'direct',
            refusal TEXT
        );

        CREATE INDEX IF NOT EXISTS idx_audit_logs_timestamp ON audit_logs(timestamp);
        CREATE INDEX IF NOT EXISTS idx_audit_logs_tool_name ON audit_logs(tool_name);
        CREATE INDEX IF NOT EXISTS idx_audit_logs_server_id ON audit_logs(server_id);
        CREATE INDEX IF NOT EXISTS idx_tool_discoveries_server_id ON tool_discoveries(server_id);
        CREATE INDEX IF NOT EXISTS idx_tool_discoveries_exposed_name ON tool_discoveries(exposed_name);

        CREATE TABLE IF NOT EXISTS tool_groups (
            id TEXT PRIMARY KEY,
            name TEXT NOT NULL COLLATE NOCASE UNIQUE,
            created_at TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );

        CREATE TABLE IF NOT EXISTS tool_group_items (
            group_id TEXT NOT NULL REFERENCES tool_groups(id) ON DELETE CASCADE,
            server_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            PRIMARY KEY (group_id, server_id, tool_name),
            FOREIGN KEY (server_id, tool_name) REFERENCES tool_discoveries(server_id, tool_name) ON DELETE CASCADE
        );

        CREATE INDEX IF NOT EXISTS idx_tool_group_items_tool ON tool_group_items(server_id, tool_name);

        CREATE TABLE IF NOT EXISTS profile_tools (
            profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            server_id TEXT NOT NULL,
            tool_name TEXT NOT NULL,
            PRIMARY KEY (profile_id, server_id, tool_name),
            FOREIGN KEY (server_id, tool_name) REFERENCES tool_discoveries(server_id, tool_name) ON DELETE CASCADE
        );

        CREATE TABLE IF NOT EXISTS profile_groups (
            profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
            group_id TEXT NOT NULL REFERENCES tool_groups(id) ON DELETE CASCADE,
            PRIMARY KEY (profile_id, group_id)
        );

        CREATE INDEX IF NOT EXISTS idx_profile_groups_group ON profile_groups(group_id);

        CREATE TABLE IF NOT EXISTS settings (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL,
            updated_at TEXT NOT NULL
        );",
    )?;

    ensure_column(db, "tool_discoveries", "exposed_name", "TEXT")?;
    ensure_column(db, "mcp_servers", "headers", "TEXT")?;
    ensure_column(
        db,
        "mcp_servers",
        "auto_start",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        db,
        "mcp_servers",
        "sort_order",
        "INTEGER NOT NULL DEFAULT 0",
    )?;
    ensure_column(
        db,
        "profiles",
        "exposure_mode",
        "TEXT NOT NULL DEFAULT 'direct'",
    )?;
    ensure_column(
        db,
        "profile_servers",
        "pinned_tools",
        "TEXT NOT NULL DEFAULT '[]'",
    )?;
    ensure_column(
        db,
        "profiles",
        "membership_mode",
        "TEXT NOT NULL DEFAULT 'legacy'",
    )?;
    ensure_column(
        db,
        "profiles",
        "risk_policy",
        "TEXT NOT NULL DEFAULT 'advisory'",
    )?;
    ensure_column(
        db,
        "tool_discoveries",
        "risk_level",
        "TEXT NOT NULL DEFAULT 'unknown'",
    )?;
    ensure_column(
        db,
        "tool_discoveries",
        "risk_source",
        "TEXT NOT NULL DEFAULT 'heuristic'",
    )?;
    ensure_column(db, "audit_logs", "via", "TEXT NOT NULL DEFAULT 'direct'")?;
    ensure_column(db, "audit_logs", "refusal", "TEXT")?;
    db.exec(
        "CREATE TABLE IF NOT EXISTS server_authorizations (
            server_id TEXT PRIMARY KEY REFERENCES mcp_servers(id) ON DELETE CASCADE,
            status TEXT NOT NULL CHECK(status IN ('required', 'authorized', 'error')),
            issuer TEXT,
            client_id TEXT,
            client_secret_ref TEXT,
            resource TEXT,
            token_endpoint TEXT,
            revocation_endpoint TEXT,
            scopes TEXT NOT NULL DEFAULT '[]',
            access_token_ref TEXT,
            refresh_token_ref TEXT,
            expires_at TEXT,
            error_code TEXT,
            error_message TEXT,
            updated_at TEXT NOT NULL
        )",
    )?;
    ensure_column(db, "server_authorizations", "token_endpoint", "TEXT")?;
    ensure_column(db, "server_authorizations", "revocation_endpoint", "TEXT")?;
    ensure_column(db, "server_authorizations", "error_code", "TEXT")?;
    backfill_server_sort_order(db)?;
    normalize_audit_timestamps(db)?;
    ensure_audit_profile_on_delete(db)?;
    // 版本号在列补齐之后才推进：迁移中途失败时下一次启动仍会重跑 ensure_column（幂等）。
    db.exec("PRAGMA user_version = 6")?;

    Ok(())
}

fn normalize_audit_timestamps(db: &Database) -> Result<(), String> {
    db.transaction(|conn| {
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| error.to_string())?;
        if version >= 1 {
            return Ok(());
        }
        let mut statement = conn
            .prepare("SELECT id, timestamp FROM audit_logs")
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| error.to_string())?;
        let mut updates = Vec::new();
        for row in rows {
            let (id, timestamp) = row.map_err(|error| error.to_string())?;
            let normalized = super::audit_log_repo::normalize_timestamp(&timestamp)
                .map_err(|error| format!("Cannot migrate audit log {id}: {error}"))?;
            if timestamp != normalized {
                updates.push((id, normalized));
            }
        }
        for (id, timestamp) in updates {
            conn.execute(
                "UPDATE audit_logs SET timestamp = ?1 WHERE id = ?2",
                rusqlite::params![timestamp, id],
            )
            .map_err(|error| error.to_string())?;
        }
        conn.execute_batch("PRAGMA user_version = 1")
            .map_err(|error| error.to_string())
    })
}

fn ensure_audit_profile_on_delete(db: &Database) -> Result<(), String> {
    let foreign_keys = db.query_all("PRAGMA foreign_key_list(audit_logs)", &[], |row| {
        Ok((
            row.get::<_, String>("from")?,
            row.get::<_, String>("on_delete")?,
        ))
    })?;
    if foreign_keys
        .iter()
        .any(|(column, action)| column == "profile_id" && action == "SET NULL")
    {
        return Ok(());
    }
    db.transaction(|conn| {
        conn.execute_batch(
            "DROP INDEX IF EXISTS idx_audit_logs_timestamp;
             DROP INDEX IF EXISTS idx_audit_logs_tool_name;
             DROP INDEX IF EXISTS idx_audit_logs_server_id;
             ALTER TABLE audit_logs RENAME TO audit_logs_legacy;
             CREATE TABLE audit_logs (
                 id TEXT PRIMARY KEY,
                 timestamp TEXT NOT NULL,
                 profile_id TEXT REFERENCES profiles(id) ON DELETE SET NULL,
                 server_id TEXT REFERENCES mcp_servers(id),
                 tool_name TEXT NOT NULL,
                 arguments TEXT,
                 result TEXT,
                 error TEXT,
                 duration_ms INTEGER,
                 agent_info TEXT,
                 via TEXT NOT NULL DEFAULT 'direct',
                 refusal TEXT
             );
             INSERT INTO audit_logs (
                 id, timestamp, profile_id, server_id, tool_name, arguments, result,
                 error, duration_ms, agent_info, via, refusal
             )
             SELECT id, timestamp, profile_id, server_id, tool_name, arguments, result,
                    error, duration_ms, agent_info, via, refusal
             FROM audit_logs_legacy;
             DROP TABLE audit_logs_legacy;
             CREATE INDEX idx_audit_logs_timestamp ON audit_logs(timestamp);
             CREATE INDEX idx_audit_logs_tool_name ON audit_logs(tool_name);
             CREATE INDEX idx_audit_logs_server_id ON audit_logs(server_id);",
        )
        .map_err(|error| error.to_string())
    })
}

fn ensure_column(db: &Database, table: &str, column: &str, definition: &str) -> Result<(), String> {
    let all_cols = db.query_all(&format!("PRAGMA table_info({table})"), &[], |row| {
        row.get::<_, String>(1)
    })?;
    if all_cols.iter().any(|c| c == column) {
        return Ok(());
    }
    db.run(
        &format!("ALTER TABLE {table} ADD COLUMN {column} {definition}"),
        &[],
    )
}

fn backfill_server_sort_order(db: &Database) -> Result<(), String> {
    let rows = db.query_all(
        "SELECT id, sort_order FROM mcp_servers ORDER BY created_at DESC, id ASC",
        &[],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
    )?;
    if rows.len() <= 1 {
        return Ok(());
    }
    let needs_backfill = rows
        .iter()
        .map(|(_, o)| *o)
        .collect::<std::collections::HashSet<_>>()
        .len()
        == 1;
    if !needs_backfill {
        return Ok(());
    }
    db.transaction(|conn| {
        for (index, (id, _)) in rows.iter().enumerate() {
            conn.execute(
                "UPDATE mcp_servers SET sort_order = ?1 WHERE id = ?2",
                rusqlite::params![&(index as i64), id],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn temp_db() -> Database {
        let ts = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("moor-migrations-{ts}-{}.db", uuid::Uuid::new_v4()));
        Database::open(&path).expect("open db")
    }

    #[test]
    fn exposure_columns_are_added_to_a_legacy_database() {
        let db = temp_db();
        db.exec(
            "CREATE TABLE profiles (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                is_active INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            CREATE TABLE profile_servers (
                profile_id TEXT NOT NULL,
                server_id TEXT NOT NULL,
                enabled INTEGER NOT NULL DEFAULT 1,
                disabled_tools TEXT NOT NULL DEFAULT '[]',
                PRIMARY KEY (profile_id, server_id)
            );
            CREATE TABLE audit_logs (
                id TEXT PRIMARY KEY,
                timestamp TEXT NOT NULL,
                profile_id TEXT,
                server_id TEXT,
                tool_name TEXT NOT NULL,
                arguments TEXT,
                result TEXT,
                error TEXT,
                duration_ms INTEGER,
                agent_info TEXT
            );
            CREATE TABLE settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );
            INSERT INTO profiles (id, name, is_active, created_at, updated_at)
            VALUES ('legacy', 'Default', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
            INSERT INTO audit_logs (id, timestamp, tool_name, duration_ms)
            VALUES ('old-call', '2026-01-01T00:00:00.000000000Z', 'search', 12);
            INSERT INTO settings (key, value, updated_at)
            VALUES ('appearance.theme', 'dark', '2026-01-01T00:00:00Z');",
        )
        .unwrap();

        run_migrations(&db).unwrap();
        run_migrations(&db).unwrap();

        let mode = db
            .query_one(
                "SELECT exposure_mode FROM profiles WHERE id = 'legacy'",
                &[],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(
            mode.as_deref(),
            Some("direct"),
            "a legacy profile must keep the full direct listing"
        );

        db.run(
            "INSERT INTO mcp_servers (id, name, connection_type, status, created_at, updated_at)
             VALUES ('server-1', 'Alpha', 'stdio', 'stopped', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            &[],
        )
        .unwrap();
        db.run(
            "INSERT INTO profile_servers (profile_id, server_id) VALUES ('legacy', 'server-1')",
            &[],
        )
        .unwrap();
        let pinned = db
            .query_one(
                "SELECT pinned_tools FROM profile_servers WHERE server_id = 'server-1'",
                &[],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(pinned.as_deref(), Some("[]"));

        let legacy_audit = db
            .query_one(
                "SELECT tool_name, via FROM audit_logs WHERE id = 'old-call'",
                &[],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .unwrap()
            .expect("the legacy audit row must survive the upgrade");
        assert_eq!(legacy_audit.0, "search");
        assert_eq!(
            legacy_audit.1, "direct",
            "existing calls predate the provenance column"
        );

        let theme = db
            .query_one(
                "SELECT value FROM settings WHERE key = 'appearance.theme'",
                &[],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(theme.as_deref(), Some("dark"));
    }

    #[test]
    fn authorization_error_code_is_added_to_an_existing_grant() {
        let db = temp_db();
        db.exec(
            "CREATE TABLE server_authorizations (
                server_id TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                scopes TEXT NOT NULL DEFAULT '[]',
                error_message TEXT,
                updated_at TEXT NOT NULL
            );
            INSERT INTO server_authorizations (server_id, status, error_message, updated_at)
            VALUES ('server-1', 'error', 'Authorization was denied', '2026-01-01T00:00:00Z');",
        )
        .unwrap();

        run_migrations(&db).unwrap();

        let column_count = db
            .query_one(
                "SELECT COUNT(*) FROM pragma_table_info('server_authorizations') WHERE name = 'error_code'",
                &[],
                |row| row.get::<_, i64>(0),
            )
            .unwrap();
        assert_eq!(column_count, Some(1));
        assert_eq!(
            db.query_one(
                "SELECT error_message FROM server_authorizations WHERE server_id = 'server-1'",
                &[],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
            .as_deref(),
            Some("Authorization was denied")
        );
        run_migrations(&db).unwrap();
    }

    #[test]
    fn audit_timestamp_migration_preserves_precision_and_time_index() {
        let db = temp_db();
        run_migrations(&db).unwrap();
        db.exec("PRAGMA user_version = 0").unwrap();
        for (id, timestamp) in [
            ("offset", "2026-01-01T08:00:00.123456789+08:00"),
            ("utc", "2026-01-01T00:00:00Z"),
        ] {
            db.run(
                "INSERT INTO audit_logs (id, timestamp, tool_name) VALUES (?1, ?2, 'search')",
                &[&id, &timestamp],
            )
            .unwrap();
        }
        run_migrations(&db).unwrap();
        let timestamps = db
            .query_all(
                "SELECT timestamp FROM audit_logs ORDER BY timestamp",
                &[],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert_eq!(
            timestamps,
            [
                "2026-01-01T00:00:00.000000000Z",
                "2026-01-01T00:00:00.123456789Z"
            ]
        );
        assert_eq!(
            db.query_one("PRAGMA user_version", &[], |row| row.get::<_, i64>(0))
                .unwrap(),
            Some(6)
        );
        let plan = db.query_all("EXPLAIN QUERY PLAN SELECT * FROM audit_logs WHERE timestamp >= ?1 AND timestamp < ?2 ORDER BY timestamp DESC", &[&timestamps[0], &timestamps[1]], |row| row.get::<_, String>(3)).unwrap();
        assert!(plan
            .iter()
            .any(|step| step.contains("idx_audit_logs_timestamp")));
        run_migrations(&db).unwrap();
        assert_eq!(
            db.query_all(
                "SELECT timestamp FROM audit_logs ORDER BY timestamp",
                &[],
                |row| row.get::<_, String>(0)
            )
            .unwrap(),
            timestamps
        );
    }

    #[test]
    fn audit_timestamp_migration_keeps_invalid_history_and_rolls_back_updates() {
        let db = temp_db();
        run_migrations(&db).unwrap();
        db.exec("PRAGMA user_version = 0;
            INSERT INTO audit_logs (id, timestamp, tool_name) VALUES ('first', '2026-01-01T00:00:00Z', 'search'), ('invalid', 'garbage', 'search');").unwrap();
        assert!(run_migrations(&db).unwrap_err().contains("invalid"));
        assert_eq!(
            db.query_one("PRAGMA user_version", &[], |row| row.get::<_, i64>(0))
                .unwrap(),
            Some(0)
        );
        assert_eq!(
            db.query_one(
                "SELECT timestamp FROM audit_logs WHERE id = 'first'",
                &[],
                |row| row.get::<_, String>(0)
            )
            .unwrap()
            .as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        db.exec("UPDATE audit_logs SET timestamp = '2026-01-02T00:00:00Z' WHERE id = 'invalid';
            CREATE TRIGGER reject_timestamp_update BEFORE UPDATE OF timestamp ON audit_logs WHEN NEW.id = 'invalid' BEGIN SELECT RAISE(ABORT, 'Test migration failure'); END;").unwrap();
        assert!(run_migrations(&db).is_err());
        assert_eq!(
            db.query_one(
                "SELECT timestamp FROM audit_logs WHERE id = 'first'",
                &[],
                |row| row.get::<_, String>(0)
            )
            .unwrap()
            .as_deref(),
            Some("2026-01-01T00:00:00Z")
        );
        assert_eq!(
            db.query_one("PRAGMA user_version", &[], |row| row.get::<_, i64>(0))
                .unwrap(),
            Some(0)
        );
    }

    #[test]
    fn legacy_audit_profile_foreign_key_is_rebuilt_without_losing_logs() {
        let db = temp_db();
        run_migrations(&db).unwrap();
        db.exec(
            "INSERT INTO profiles (id, name, is_active, created_at, updated_at)
             VALUES ('profile', 'Profile', 0, 'now', 'now');
             INSERT INTO audit_logs (id, timestamp, profile_id, tool_name)
             VALUES ('log', '2026-01-01T00:00:00Z', 'profile', 'search');
             DROP INDEX idx_audit_logs_timestamp;
             DROP INDEX idx_audit_logs_tool_name;
             DROP INDEX idx_audit_logs_server_id;
             ALTER TABLE audit_logs RENAME TO audit_logs_new;
             CREATE TABLE audit_logs (
                 id TEXT PRIMARY KEY,
                 timestamp TEXT NOT NULL,
                 profile_id TEXT REFERENCES profiles(id),
                 server_id TEXT REFERENCES mcp_servers(id),
                 tool_name TEXT NOT NULL,
                 arguments TEXT,
                 result TEXT,
                 error TEXT,
                 duration_ms INTEGER,
                 agent_info TEXT,
                 via TEXT NOT NULL DEFAULT 'direct',
                 refusal TEXT
             );
             INSERT INTO audit_logs SELECT * FROM audit_logs_new;
             DROP TABLE audit_logs_new;
             CREATE INDEX idx_audit_logs_timestamp ON audit_logs(timestamp);
             CREATE INDEX idx_audit_logs_tool_name ON audit_logs(tool_name);
             CREATE INDEX idx_audit_logs_server_id ON audit_logs(server_id);",
        )
        .unwrap();

        ensure_audit_profile_on_delete(&db).unwrap();
        db.run("DELETE FROM profiles WHERE id = 'profile'", &[])
            .unwrap();
        let log = db
            .query_one(
                "SELECT timestamp, profile_id FROM audit_logs WHERE id = 'log'",
                &[],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .unwrap()
            .unwrap();
        assert_eq!(log.0, "2026-01-01T00:00:00Z");
        assert_eq!(log.1, None);
    }

    #[test]
    fn backfills_sort_order_newest_created_first() {
        let db = temp_db();
        db.exec(
            "CREATE TABLE mcp_servers (
                id TEXT PRIMARY KEY, name TEXT NOT NULL,
                connection_type TEXT NOT NULL CHECK(connection_type IN ('stdio','http')),
                command TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );",
        )
        .expect("create table");
        for (id, created) in [
            ("old", "2026-01-01T00:00:00.000Z"),
            ("new", "2026-01-03T00:00:00.000Z"),
            ("middle", "2026-01-02T00:00:00.000Z"),
        ] {
            db.run(
                "INSERT INTO mcp_servers (id, name, connection_type, command, created_at, updated_at) VALUES (?1, ?1, 'stdio', 'node', ?2, ?2)",
                &[&id, &created],
            )
            .expect("insert row");
        }

        run_migrations(&db).expect("migrate");

        let rows = db
            .query_all(
                "SELECT id, sort_order FROM mcp_servers ORDER BY sort_order ASC",
                &[],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )
            .expect("query");
        assert_eq!(
            rows,
            vec![
                ("new".to_string(), 0),
                ("middle".to_string(), 1),
                ("old".to_string(), 2),
            ]
        );
    }
}
