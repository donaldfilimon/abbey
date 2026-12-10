use super::*;
use crate::app_core::{
    V4PageQuery, V4PermissionProfile, V4ProfilePut, V4TaskCreate, V4TaskEvent, V4TaskEventKind,
    V4TaskEventQuery, V4TaskExecutionKind, V4TaskState,
};

fn profile() -> V4PermissionProfile {
    V4PermissionProfile {
        profile_id: "desk.default".into(),
        tool_ids: vec!["memory.read".into()],
        application_ids: vec!["editor".into()],
        filesystem_roots: vec!["/private/example".into()],
        browser_domains: vec!["example.com".into()],
        max_runtime_ms: 12345,
        max_output_bytes: 54321,
    }
}

#[test]
fn task_event_pages_are_watermarked_and_cursor_bound() {
    let root = std::env::temp_dir().join(format!("abbey-v4-events-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = RuntimeStore::open(&RuntimeStore::path_for_state_dir(&root)).unwrap();
    store
        .v4_put_profile(
            &V4ProfilePut {
                operation_id: "profile:events-seed".parse().unwrap(),
                expected_revision: None,
                profile: profile(),
            },
            1_700_000_000_000,
        )
        .unwrap();
    let conversation = store
        .v4_create_conversation("events", 1_700_000_000_000)
        .unwrap();
    let task = store
        .v4_create_task(
            &V4TaskCreate {
                operation_id: "task:events".parse().unwrap(),
                conversation_id: conversation.conversation_id,
                goal: "emit events".into(),
                workspace_id: "workspace.one".into(),
                route_id: "abi.local".into(),
                permission_profile_id: "desk.default".into(),
                profile_revision: 1,
                budget_tokens: 100,
                execution_kind: V4TaskExecutionKind::ReadOnly,
            },
            1_700_000_000_000,
        )
        .unwrap();
    for (seq, state) in [
        (1u64, V4TaskState::Queued),
        (2, V4TaskState::Running),
        (3, V4TaskState::Succeeded),
    ] {
        store
            .v4_append_task_event(&V4TaskEvent {
                task_id: task.task_id.clone(),
                revision: 1,
                sequence: seq,
                attempt_id: task.current_attempt.attempt_id.clone(),
                run_id: task.current_attempt.run_id.clone(),
                timestamp_ms: 1_700_000_000_000 + seq,
                kind: V4TaskEventKind::StateChanged { state },
            })
            .unwrap();
    }
    let page = store
        .v4_task_events(&V4TaskEventQuery {
            task_id: task.task_id.clone(),
            page: V4PageQuery {
                after: 0,
                through: None,
                limit: 10,
            },
        })
        .unwrap();
    assert_eq!(page.through, 3);
    assert_eq!(page.events.len(), 3);
    store
        .v4_append_task_event(&V4TaskEvent {
            task_id: task.task_id.clone(),
            revision: 1,
            sequence: 4,
            attempt_id: task.current_attempt.attempt_id.clone(),
            run_id: task.current_attempt.run_id.clone(),
            timestamp_ms: 1_700_000_000_004,
            kind: V4TaskEventKind::StateChanged {
                state: V4TaskState::Interrupted,
            },
        })
        .unwrap();
    let same = store
        .v4_task_events(&V4TaskEventQuery {
            task_id: task.task_id.clone(),
            page: V4PageQuery {
                after: 0,
                through: Some(page.through),
                limit: 10,
            },
        })
        .unwrap();
    assert_eq!(same.events.len(), 3);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
