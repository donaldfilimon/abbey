//! Numbered, transactional migrations for `runtime.sqlite`.

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use thiserror::Error;

pub(super) const CURRENT_SCHEMA_VERSION: i64 = 15;

const CREATE_LEDGER: &str = r#"
CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY CHECK (version > 0),
    applied_at TEXT NOT NULL
);
"#;

const MIGRATION_1: &str = include_str!("migration_1_runtime_core.sql");

const MIGRATION_2: &str = include_str!("migration_2_legacy_conversations.sql");

const MIGRATION_3: &str = include_str!("migration_3_conversation_identity.sql");

const MIGRATION_4: &str = include_str!("migration_4_identity_mutations.sql");

const MIGRATION_5: &str = include_str!("migration_5_tool_approvals.sql");
const MIGRATION_6: &str = include_str!("migration_6_tool_executions.sql");
const MIGRATION_7: &str = include_str!("migration_7_model_operations.sql");

const MIGRATION_8: &str = include_str!("migration_8_governed_tools.sql");

const MIGRATION_9: &str = include_str!("migration_9_governed_refusals.sql");

const MIGRATION_10: &str = include_str!("migration_10_assistant.sql");

const MIGRATION_11: &str = include_str!("migration_11_local_approvals.sql");

const MIGRATION_12: &str = include_str!("migration_12_v4_admin.sql");

const MIGRATION_13: &str = include_str!("migration_13_v3_poll_events.sql");

const MIGRATION_14: &str = include_str!("migration_14_training_ops.sql");
const MIGRATION_15: &str = include_str!("migration_15_federation.sql");

const MIGRATIONS: &[(i64, &str)] = &[
    (1, MIGRATION_1),
    (2, MIGRATION_2),
    (3, MIGRATION_3),
    (4, MIGRATION_4),
    (5, MIGRATION_5),
    (6, MIGRATION_6),
    (7, MIGRATION_7),
    (8, MIGRATION_8),
    (9, MIGRATION_9),
    (10, MIGRATION_10),
    (11, MIGRATION_11),
    (12, MIGRATION_12),
    (13, MIGRATION_13),
    (14, MIGRATION_14),
    (15, MIGRATION_15),
];

#[derive(Debug, Error)]
pub enum MigrationError {
    #[error("runtime database schema {found} is newer than supported schema {supported}")]
    FutureSchema { found: i64, supported: i64 },
    #[error("runtime database migration {version} failed: {source}")]
    Apply {
        version: i64,
        #[source]
        source: rusqlite::Error,
    },
    #[error("legacy conversation metadata import violates its stable schema")]
    LegacyInvariant,
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
}

pub(super) fn apply(conn: &mut Connection, now: &str) -> Result<(), MigrationError> {
    apply_set(conn, now, MIGRATIONS, CURRENT_SCHEMA_VERSION)
}

#[cfg(test)]
pub(crate) fn apply_through_v3(conn: &mut Connection, now: &str) -> Result<(), MigrationError> {
    apply_set(conn, now, &MIGRATIONS[..3], 3)
}

pub(super) fn import_legacy(
    conn: &mut Connection,
    import: &super::legacy::PreparedLegacyImport,
    now: &str,
) -> Result<bool, MigrationError> {
    let source_count =
        i64::try_from(import.source_count).map_err(|_| MigrationError::LegacyInvariant)?;
    let entry_count =
        i64::try_from(import.entries.len()).map_err(|_| MigrationError::LegacyInvariant)?;
    let skipped_count =
        i64::try_from(import.skipped_count).map_err(|_| MigrationError::LegacyInvariant)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let inserted = tx.execute(
        "INSERT OR IGNORE INTO legacy_conversation_imports(
            snapshot_sha256, backup_sha256, source_count, entry_count, skipped_count,
            captured_at, imported_at
         ) VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            import.snapshot_sha256.as_str(),
            source_count,
            entry_count,
            skipped_count,
            import.captured_at.as_str(),
            now
        ],
    )?;
    if inserted == 0 {
        let existing = tx.query_row(
            "SELECT backup_sha256, source_count, entry_count, skipped_count, captured_at
             FROM legacy_conversation_imports WHERE snapshot_sha256=?1",
            [&import.snapshot_sha256],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )?;
        if existing
            != (
                import.snapshot_sha256.clone(),
                source_count,
                entry_count,
                skipped_count,
                import.captured_at.clone(),
            )
        {
            return Err(MigrationError::LegacyInvariant);
        }
        tx.commit()?;
        return Ok(false);
    }

    for (ordinal, entry) in import.entries.iter().enumerate() {
        let ordinal = i64::try_from(ordinal).map_err(|_| MigrationError::LegacyInvariant)?;
        let initial_timestamp = entry.observed_at.as_deref().unwrap_or(&import.captured_at);
        let alias_mapping = tx
            .query_row(
                "SELECT conversation_id FROM legacy_conversation_aliases
                 WHERE alias_sha256=?1",
                [&entry.alias_sha256],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if alias_mapping
            .as_deref()
            .is_some_and(|mapped| mapped != entry.conversation_id.as_str())
        {
            return Err(MigrationError::LegacyInvariant);
        }
        let conversation_alias = tx
            .query_row(
                "SELECT alias_sha256 FROM legacy_conversation_aliases
                 WHERE conversation_id=?1",
                [entry.conversation_id.as_str()],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        if conversation_alias
            .as_deref()
            .is_some_and(|mapped| mapped != entry.alias_sha256)
        {
            return Err(MigrationError::LegacyInvariant);
        }
        let conversation_exists = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM conversations WHERE id=?1)",
            [entry.conversation_id.as_str()],
            |row| row.get::<_, bool>(0),
        )?;
        if conversation_exists && alias_mapping.is_none() {
            return Err(MigrationError::LegacyInvariant);
        }
        tx.execute(
            "INSERT OR IGNORE INTO conversations(id, created_at, updated_at)
             VALUES (?1, ?2, ?2)",
            params![entry.conversation_id.as_str(), initial_timestamp],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO legacy_conversation_aliases(
                alias_sha256, conversation_id, first_import_sha256, imported_at
             ) VALUES (?1, ?2, ?3, ?4)",
            params![
                entry.alias_sha256.as_str(),
                entry.conversation_id.as_str(),
                import.snapshot_sha256.as_str(),
                now
            ],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO conversation_identity_aliases(
                alias_sha256, conversation_id, origin, created_at
             ) VALUES (?1, ?2, 'legacy_v2', ?3)",
            params![
                entry.alias_sha256.as_str(),
                entry.conversation_id.as_str(),
                now
            ],
        )?;
        let mapped = tx.query_row(
            "SELECT conversation_id FROM legacy_conversation_aliases WHERE alias_sha256=?1",
            [&entry.alias_sha256],
            |row| row.get::<_, String>(0),
        )?;
        if mapped != entry.conversation_id.as_str() {
            return Err(MigrationError::LegacyInvariant);
        }
        let generic_mapping = tx.query_row(
            "SELECT conversation_id FROM conversation_identity_aliases
             WHERE alias_sha256=?1",
            [&entry.alias_sha256],
            |row| row.get::<_, String>(0),
        )?;
        if generic_mapping != entry.conversation_id.as_str() {
            return Err(MigrationError::LegacyInvariant);
        }
        tx.execute(
            "INSERT INTO legacy_conversation_entries(
                snapshot_sha256, ordinal, alias_sha256, conversation_id, source_kind,
                observed_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                import.snapshot_sha256.as_str(),
                ordinal,
                entry.alias_sha256.as_str(),
                entry.conversation_id.as_str(),
                entry.source_kind.as_str(),
                entry.observed_at.as_deref()
            ],
        )?;
    }

    let mut aliases = import
        .entries
        .iter()
        .map(|entry| (entry.alias_sha256.as_str(), entry.conversation_id.as_str()))
        .collect::<Vec<_>>();
    aliases.sort_unstable();
    aliases.dedup();
    for (alias_sha256, conversation_id) in aliases {
        let envelope = tx.query_row(
            "SELECT MIN(e.observed_at), MAX(e.observed_at),
                    MIN(i.captured_at), MAX(i.captured_at)
             FROM legacy_conversation_entries e
             JOIN legacy_conversation_imports i
               ON i.snapshot_sha256=e.snapshot_sha256
             WHERE e.alias_sha256=?1",
            [alias_sha256],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            },
        )?;
        let created_at = envelope
            .0
            .or(envelope.2)
            .ok_or(MigrationError::LegacyInvariant)?;
        let updated_at = envelope
            .1
            .or(envelope.3)
            .ok_or(MigrationError::LegacyInvariant)?;
        tx.execute(
            "UPDATE conversations SET created_at=?2, updated_at=?3 WHERE id=?1",
            params![conversation_id, created_at, updated_at],
        )?;
    }
    tx.commit()?;
    Ok(true)
}

fn apply_set(
    conn: &mut Connection,
    now: &str,
    migrations: &[(i64, &str)],
    supported_version: i64,
) -> Result<(), MigrationError> {
    let tx = conn.transaction()?;
    tx.execute_batch(CREATE_LEDGER)?;
    tx.commit()?;

    let found = current_version(conn)?;
    if found > supported_version {
        return Err(MigrationError::FutureSchema {
            found,
            supported: supported_version,
        });
    }

    let count: i64 = conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| {
        row.get(0)
    })?;
    if count != found {
        return Err(MigrationError::LegacyInvariant);
    }

    for &(version, sql) in migrations {
        if version <= found {
            continue;
        }
        let tx = conn.transaction()?;
        apply_one(&tx, version, sql, now)
            .map_err(|source| MigrationError::Apply { version, source })?;
        tx.commit()
            .map_err(|source| MigrationError::Apply { version, source })?;
    }
    Ok(())
}

fn apply_one(tx: &Transaction<'_>, version: i64, sql: &str, now: &str) -> rusqlite::Result<()> {
    tx.execute_batch(sql)?;
    tx.execute(
        "INSERT INTO schema_migrations (version, applied_at) VALUES (?1, ?2)",
        (version, now),
    )?;
    Ok(())
}

fn current_version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
        row.get::<_, Option<i64>>(0)
    })
    .optional()
    .map(|value| value.flatten().unwrap_or(0))
}
#[cfg(test)]
mod tests {
    use super::*;

    include!("migrations/v6_tests.rs");
    include!("migrations/v12_tests.rs");
    include!("migrations/v13_tests.rs");

    #[test]
    fn repeat_migration_is_idempotent() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply(&mut conn, "2026-08-08T00:00:00Z").unwrap();
        apply(&mut conn, "2026-08-08T00:00:01Z").unwrap();
        assert_eq!(current_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
        assert_eq!(
            conn.query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| row
                .get::<_, i64>(0))
                .unwrap(),
            CURRENT_SCHEMA_VERSION
        );
    }

    #[test]
    fn assistant_content_is_separate_from_legacy_identity() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply(&mut conn, "2026-10-20T00:00:00Z").unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        conn.execute(
            "INSERT INTO conversations (id, created_at, updated_at) VALUES ('legacy-1', 't', 't')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversations (id, created_at, updated_at) VALUES ('chat-1', 't', 't')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO runs (
                id, conversation_id, idempotency_key, request_digest, status,
                next_event_sequence, created_at, updated_at
             ) VALUES (
                '11111111-1111-4111-8111-111111111111', 'chat-1', 'req-1',
                'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
                'queued', 2, 't', 't'
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO run_events (run_id, sequence, kind, payload_json, created_at)
             VALUES ('11111111-1111-4111-8111-111111111111', 1, 'run_queued', '{}', 't')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assistant_conversations (
                id, sequence, title, created_at_ms, updated_at_ms
             ) VALUES ('chat-1', 1, 'Hello', 1, 1)",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assistant_messages (
                id, conversation_id, run_id, role, sequence, body, text_bytes,
                text_complete, state, created_at_ms
             ) VALUES (
                'msg-1', 'chat-1', '11111111-1111-4111-8111-111111111111',
                'user', 1, 'secret prompt', 13, 1, 'queued', 1
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assistant_content_events (
                conversation_id, sequence, request_id, run_id, kind, byte_count, timestamp_ms
             ) VALUES (
                'chat-1', 1, 'req-1', '11111111-1111-4111-8111-111111111111',
                'output_bounded', 13, 1
             )",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO assistant_content_payloads (
                conversation_id, sequence, payload_json
             ) VALUES (
                'chat-1', 1,
                '{\"kind\":\"text_delta\",\"data\":{\"text\":\"secret prompt\"}}'
             )",
            [],
        )
        .unwrap();
        let columns: Vec<String> = conn
            .prepare("PRAGMA table_info(assistant_content_events)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert!(!columns.iter().any(|name| {
            matches!(
                name.as_str(),
                "body" | "prompt" | "payload" | "payload_json" | "text"
            )
        }));
        let lifecycle = conn
            .query_row(
                "SELECT payload_json FROM run_events WHERE run_id = '11111111-1111-4111-8111-111111111111'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap();
        assert!(!lifecycle.contains("secret prompt"));
        conn.execute(
            "DELETE FROM assistant_content_events WHERE conversation_id = 'chat-1'",
            [],
        )
        .unwrap();
        conn.execute(
            "DELETE FROM assistant_messages WHERE conversation_id = 'chat-1'",
            [],
        )
        .unwrap();
        conn.execute(
            "UPDATE assistant_conversations SET deleted = 1 WHERE id = 'chat-1'",
            [],
        )
        .unwrap();
        let identities: i64 = conn
            .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
            .unwrap();
        let runs: i64 = conn
            .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
            .unwrap();
        assert_eq!(identities, 2);
        assert_eq!(runs, 1);
        let cron = conn.execute(
            "INSERT INTO assistant_permission_profiles (profile_id, document_json, updated_at_ms)
             VALUES ('default', '{}', 1)",
            [],
        );
        assert!(cron.is_ok());
        let cron = conn.execute(
            "INSERT INTO assistant_automations (
                automation_id, instruction, schedule, cron, timezone, route_id,
                permission_profile_id, budget_tokens, enabled
             ) VALUES ('auto-1', 'check', 'daily', '0 * * * *', 'UTC', 'ollama', 'default', 100, 1)",
            [],
        );
        assert!(
            cron.is_err(),
            "daily schedule must not store a cron expression"
        );
    }

    #[test]
    fn schema_v3_copies_v2_aliases_without_plaintext_material() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_set(&mut conn, "2026-08-08T00:00:00Z", &MIGRATIONS[..2], 2).unwrap();
        let identity = crate::runtime::identity::external_identity("private-v2-id").unwrap();
        conn.execute(
            "INSERT INTO conversations(id, created_at, updated_at) VALUES (?1, 't', 't')",
            [identity.conversation_id.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO legacy_conversation_imports(
                snapshot_sha256, backup_sha256, source_count, entry_count,
                skipped_count, captured_at, imported_at
             ) VALUES (?1, ?1, 1, 1, 0, 't', 't')",
            ["a".repeat(64)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO legacy_conversation_aliases(
                alias_sha256, conversation_id, first_import_sha256, imported_at
             ) VALUES (?1, ?2, ?3, 't')",
            params![
                identity.alias_sha256,
                identity.conversation_id.as_str(),
                "a".repeat(64)
            ],
        )
        .unwrap();

        apply(&mut conn, "2026-08-08T00:00:01Z").unwrap();
        let copied = conn
            .query_row(
                "SELECT conversation_id, origin FROM conversation_identity_aliases",
                [],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .unwrap();
        assert_eq!(copied.0, identity.conversation_id.as_str());
        assert_eq!(copied.1, "legacy_v2");
    }

    #[test]
    fn schema_v4_preserves_v3_save_marker_and_adds_clear_tables() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_set(&mut conn, "2026-08-08T00:00:00Z", &MIGRATIONS[..3], 3).unwrap();
        let identity = crate::runtime::identity::external_identity("private-v3-id").unwrap();
        let digest = "a".repeat(64);
        conn.execute(
            "INSERT INTO conversations(id, created_at, updated_at) VALUES (?1, 't', 't')",
            [identity.conversation_id.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_identity_aliases(
                alias_sha256, conversation_id, origin, created_at
             ) VALUES (?1, ?2, 'runtime_v3', 't')",
            params![identity.alias_sha256, identity.conversation_id.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO conversation_identity_commit(
                singleton, revision, operation, edition_sha256, scope_sha256,
                scope_set_sha256, alias_sha256, conversation_id, mutation_sha256, committed_at
             ) VALUES (1, 7, 'save', ?1, ?1, ?1, ?2, ?3, ?1, 't')",
            params![
                digest,
                identity.alias_sha256,
                identity.conversation_id.as_str()
            ],
        )
        .unwrap();
        apply(&mut conn, "2026-08-08T00:00:01Z").unwrap();
        assert_eq!(
            conn.query_row(
                "SELECT revision, operation, alias_sha256 FROM conversation_identity_commit",
                [],
                |row| Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?
                ))
            )
            .unwrap(),
            (7, "save".to_owned(), identity.alias_sha256)
        );
        for table in [
            "conversation_identity_tombstones",
            "conversation_identity_clear_all",
        ] {
            assert_eq!(
                conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
        }
    }

    #[test]
    fn schema_v5_adds_digest_bound_tool_approval_and_event_ledgers() {
        let mut conn = Connection::open_in_memory().unwrap();
        apply_set(&mut conn, "2026-08-08T00:00:00Z", &MIGRATIONS[..4], 4).unwrap();
        apply(&mut conn, "2026-08-08T00:00:01Z").unwrap();
        for table in ["tool_approvals", "tool_approval_events"] {
            assert_eq!(
                conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    [table],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
                1
            );
        }
        assert!(
            conn.execute(
                "INSERT INTO tool_approvals(
                    call_id, tool_id, call_digest, state, created_at_ms,
                    expires_at_ms, updated_at_ms
                 ) VALUES ('call', 'tool', ?1, 'approved', 1, 2, 1)",
                ["a".repeat(64)]
            )
            .is_err(),
            "approved state requires a durable decision id"
        );
    }

    #[test]
    fn failed_migration_rolls_back_schema_and_ledger() {
        let mut conn = Connection::open_in_memory().unwrap();
        let bad = "CREATE TABLE should_rollback (id INTEGER); this is not sql;";
        assert!(apply_set(&mut conn, "now", &[(1, bad)], 1).is_err());
        assert_eq!(current_version(&conn).unwrap(), 0);
        let exists = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='should_rollback')",
                [],
                |row| row.get::<_, bool>(0),
            )
            .unwrap();
        assert!(!exists);
    }

    #[test]
    fn future_schema_is_rejected_without_mutation() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(CREATE_LEDGER).unwrap();
        conn.execute(
            "INSERT INTO schema_migrations(version, applied_at) VALUES (?1, 'future')",
            [CURRENT_SCHEMA_VERSION + 1],
        )
        .unwrap();
        assert!(matches!(
            apply(&mut conn, "now"),
            Err(MigrationError::FutureSchema { .. })
        ));
        assert_eq!(current_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION + 1);
    }
}
