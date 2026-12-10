#[test]
fn migration_adds_training_ops_without_touching_applied_rows() {
    let mut conn = Connection::open_in_memory().unwrap();
    apply_set(&mut conn, "2026-10-27T00:00:00Z", &MIGRATIONS[..12], 12).unwrap();
    conn.execute_batch(
        "INSERT INTO conversations (id, created_at, updated_at) VALUES ('chat-13', 't', 't');
         INSERT INTO model_operations(
            operation_id, model_id, revision, kind, state,
            progress_basis_points, created_at_ms, updated_at_ms
         ) VALUES (
            'model-before-13', 'fixture',
            '0123456789abcdef0123456789abcdef01234567',
            'download', 'succeeded', 10000, 1, 1
         );",
    )
    .unwrap();
    let before_models: i64 = conn
        .query_row("SELECT COUNT(*) FROM model_operations", [], |row| row.get(0))
        .unwrap();
    let before_conversations: i64 = conn
        .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
        .unwrap();

    apply(&mut conn, "2026-10-27T00:00:01Z").unwrap();
    assert_eq!(current_version(&conn).unwrap(), CURRENT_SCHEMA_VERSION);
    assert_eq!(CURRENT_SCHEMA_VERSION, 15);
    let after_models: i64 = conn
        .query_row("SELECT COUNT(*) FROM model_operations", [], |row| row.get(0))
        .unwrap();
    let after_conversations: i64 = conn
        .query_row("SELECT COUNT(*) FROM conversations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(before_models, after_models);
    assert_eq!(before_conversations, after_conversations);
    let training: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='training_operations'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(training, 1);
    let federation: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='federation_authorizations'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(federation, 1);
}
