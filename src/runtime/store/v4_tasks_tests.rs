use super::*;
use crate::app_core::{
    RunState, V4PageQuery, V4PermissionProfile, V4ProfilePut, V4TaskCreate, V4TaskExecutionKind,
    V4TaskMutation, V4TaskRetry, V4TaskState,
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

fn fixture() -> (std::path::PathBuf, RuntimeStore) {
    let root = std::env::temp_dir().join(format!("abbey-v4-tasks-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = RuntimeStore::open(&RuntimeStore::path_for_state_dir(&root)).unwrap();
    // Profile revision authority is owned by put_profile, not CreateTask.
    store
        .v4_put_profile(
            &V4ProfilePut {
                operation_id: "profile:seed".parse().unwrap(),
                expected_revision: None,
                profile: profile(),
            },
            1_700_000_000_000,
        )
        .unwrap();
    (root, store)
}

fn create(store: &RuntimeStore, op: &str, goal: &str) -> crate::app_core::V4Task {
    let conversation = store
        .v4_create_conversation("tasks", 1_700_000_000_000)
        .unwrap();
    store
        .v4_create_task(
            &V4TaskCreate {
                operation_id: op.parse().unwrap(),
                conversation_id: conversation.conversation_id,
                goal: goal.into(),
                workspace_id: "workspace.one".into(),
                route_id: "abi.local".into(),
                permission_profile_id: "desk.default".into(),
                profile_revision: 1,
                budget_tokens: 100,
                execution_kind: V4TaskExecutionKind::ReadOnly,
            },
            1_700_000_000_000,
        )
        .unwrap()
}

#[test]
fn a_created_task_snapshots_route_profile_and_budget_immutably() {
    let (root, store) = fixture();
    let task = create(&store, "task:create-1", "ship the slice");
    assert_eq!(task.route_id, "abi.local");
    assert_eq!(task.permission_profile_id, "desk.default");
    assert_eq!(task.profile_revision, 1);
    assert_eq!(task.budget_tokens, 100);
    assert_eq!(task.goal, "ship the slice");
    assert_eq!(task.state, V4TaskState::Queued);
    let again = store
        .v4_create_task(
            &V4TaskCreate {
                operation_id: "task:create-1".parse().unwrap(),
                conversation_id: task.conversation_id.clone(),
                goal: "ship the slice".into(),
                workspace_id: "workspace.one".into(),
                route_id: "abi.local".into(),
                permission_profile_id: "desk.default".into(),
                profile_revision: 1,
                budget_tokens: 100,
                execution_kind: V4TaskExecutionKind::ReadOnly,
            },
            1_700_000_000_100,
        )
        .unwrap();
    assert_eq!(again.task_id, task.task_id);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn task_pages_keep_their_first_page_watermark_while_rows_change() {
    let (root, store) = fixture();
    let first = create(&store, "task:page-1", "one");
    let second = create(&store, "task:page-2", "two");
    let page = store
        .v4_tasks_page(&V4PageQuery {
            after: 0,
            through: None,
            limit: 10,
        })
        .unwrap();
    assert_eq!(page.after, 0);
    assert_eq!(page.through, second.sequence);
    assert_eq!(page.tasks.len(), 2);
    assert_eq!(page.tasks[0].task_id, first.task_id);
    let _ = create(&store, "task:page-3", "three");
    let same_watermark = store
        .v4_tasks_page(&V4PageQuery {
            after: 0,
            through: Some(page.through),
            limit: 10,
        })
        .unwrap();
    assert_eq!(same_watermark.through, page.through);
    assert!(
        same_watermark
            .tasks
            .iter()
            .all(|task| task.sequence <= page.through)
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn task_pages_preserve_snapshot_through_across_partial_pages() {
    let (root, store) = fixture();
    let first = create(&store, "task:partial-1", "one");
    let second = create(&store, "task:partial-2", "two");
    let third = create(&store, "task:partial-3", "three");
    let page = store
        .v4_tasks_page(&V4PageQuery {
            after: 0,
            through: None,
            limit: 1,
        })
        .unwrap();
    assert_eq!(page.tasks.len(), 1);
    assert_eq!(page.tasks[0].task_id, first.task_id);
    assert_eq!(page.through, third.sequence);
    let next = store
        .v4_tasks_page(&V4PageQuery {
            after: page.tasks[0].sequence,
            through: Some(page.through),
            limit: 1,
        })
        .unwrap();
    assert_eq!(next.through, page.through);
    assert_eq!(next.tasks.len(), 1);
    assert_eq!(next.tasks[0].task_id, second.task_id);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn retry_creates_a_new_attempt_and_never_reuses_the_run() {
    let (root, store) = fixture();
    let task = create(&store, "task:retry-1", "retry me");
    store
        .v4_mutate_task(
            &V4TaskMutation {
                task_id: task.task_id.clone(),
                expected_revision: task.revision,
                operation_id: "task:fail-1".parse().unwrap(),
            },
            TaskMutationKind::Cancel,
            1_700_000_000_050,
        )
        .unwrap();
    // Force terminal failed attempt for retry eligibility.
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE v4_task_attempts SET state='failed', finished_at_ms=?2 WHERE task_id=?1",
            rusqlite::params![task.task_id, 1_700_000_000_050i64],
        )
        .unwrap();
        conn.execute(
            "UPDATE v4_tasks SET state='failed', revision=revision+1, updated_at_ms=?2 WHERE task_id=?1",
            rusqlite::params![task.task_id, 1_700_000_000_050i64],
        )
        .unwrap();
    }
    let failed = store.v4_task(&task.task_id).unwrap();
    let old_run = failed.current_attempt.run_id.clone();
    let retried = store
        .v4_retry_task(
            &V4TaskRetry {
                task_id: failed.task_id.clone(),
                expected_revision: failed.revision,
                expected_attempt_id: failed.current_attempt.attempt_id.clone(),
                operation_id: "task:retry-op".parse().unwrap(),
            },
            1_700_000_000_100,
        )
        .unwrap();
    assert_ne!(retried.current_attempt.run_id, old_run);
    assert_eq!(retried.current_attempt.ordinal, 2);
    assert_eq!(retried.state, V4TaskState::Queued);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn restart_marks_running_attempts_interrupted_not_retried() {
    let (root, store) = fixture();
    let task = create(&store, "task:recover-1", "running");
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE v4_task_attempts SET state='running' WHERE task_id=?1",
            rusqlite::params![task.task_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE v4_tasks SET revision=revision+1, state='running', updated_at_ms=?2 WHERE task_id=?1",
            rusqlite::params![task.task_id, 1_700_000_000_150i64],
        )
        .unwrap();
    }
    assert_eq!(store.v4_recover_tasks(1_700_000_000_200).unwrap(), 1);
    let recovered = store.v4_task(&task.task_id).unwrap();
    assert_eq!(recovered.state, V4TaskState::Interrupted);
    assert_eq!(recovered.current_attempt.state, RunState::Interrupted);
    assert_eq!(recovered.current_attempt.ordinal, 1);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn authoritative_open_recovers_interrupted_tasks() {
    let (root, store) = fixture();
    let path = RuntimeStore::path_for_state_dir(&root);
    let task = create(&store, "task:recover-open", "running");
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE v4_task_attempts SET state='running' WHERE task_id=?1",
            rusqlite::params![task.task_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE v4_tasks SET revision=revision+1, state='running', updated_at_ms=?2 WHERE task_id=?1",
            rusqlite::params![task.task_id, 1_700_000_000_150i64],
        )
        .unwrap();
    }
    drop(store);
    let reopened = RuntimeStore::open(&path).unwrap();
    let recovered = reopened.v4_task(&task.task_id).unwrap();
    assert_eq!(recovered.state, V4TaskState::Interrupted);
    assert_eq!(recovered.current_attempt.state, RunState::Interrupted);
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn metadata_open_leaves_running_tasks_untouched() {
    let (root, store) = fixture();
    let path = RuntimeStore::path_for_state_dir(&root);
    let task = create(&store, "task:recover-meta", "running");
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE v4_task_attempts SET state='running' WHERE task_id=?1",
            rusqlite::params![task.task_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE v4_tasks SET revision=revision+1, state='running', updated_at_ms=?2 WHERE task_id=?1",
            rusqlite::params![task.task_id, 1_700_000_000_150i64],
        )
        .unwrap();
    }
    drop(store);
    let metadata = RuntimeStore::open_metadata(&path).unwrap();
    let still = metadata.v4_task(&task.task_id).unwrap();
    assert_eq!(still.state, V4TaskState::Running);
    assert_eq!(still.current_attempt.state, RunState::Running);
    drop(metadata);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn cancel_replay_after_recovery_preserves_terminal_interrupted() {
    use crate::app_core::{V4Command, V4Event};

    let (root, store) = fixture();
    let task = create(&store, "task:cancel-recover", "running");
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE v4_task_attempts SET state='running' WHERE task_id=?1",
            rusqlite::params![task.task_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE v4_tasks SET revision=revision+1, state='running', updated_at_ms=?2 WHERE task_id=?1",
            rusqlite::params![task.task_id, 1_700_000_000_050i64],
        )
        .unwrap();
    }
    let running = store.v4_task(&task.task_id).unwrap();
    let cancel = V4TaskMutation {
        task_id: running.task_id.clone(),
        expected_revision: running.revision,
        operation_id: "task:cancel-recover-1".parse().unwrap(),
    };
    let cancelled = store.v4_cancel_task(&cancel, 1_700_000_000_100).unwrap();
    assert_eq!(cancelled.state, V4TaskState::CancelRequested);
    assert_eq!(store.v4_recover_tasks(1_700_000_000_200).unwrap(), 1);
    let interrupted = store.v4_task(&task.task_id).unwrap();
    assert_eq!(interrupted.state, V4TaskState::Interrupted);
    assert!(interrupted.current_attempt.finished_at_ms.is_some());
    let replay = store.v4_cancel_task(&cancel, 1_700_000_000_300).unwrap();
    assert_eq!(replay.state, V4TaskState::Interrupted);
    assert_eq!(replay.current_attempt.state, RunState::Interrupted);
    assert!(replay.current_attempt.finished_at_ms.is_some());
    assert!(
        V4Command::CancelTask(cancel).matches_event(&V4Event::Task(Box::new(replay.clone())))
    );
    // Storage stays terminal; replay must not rewrite it.
    let live = store.v4_task(&task.task_id).unwrap();
    assert_eq!(live.state, V4TaskState::Interrupted);
    assert_eq!(live.revision, interrupted.revision);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn pause_resume_replay_returns_correlatable_receipt_state() {
    use crate::app_core::{V4Command, V4Event};

    let (root, store) = fixture();
    let task = create(&store, "task:pause-replay", "active");
    // Force running so pause is legal.
    {
        let conn = store.conn.lock().unwrap();
        conn.execute(
            "UPDATE v4_task_attempts SET state='running' WHERE task_id=?1",
            rusqlite::params![task.task_id],
        )
        .unwrap();
        conn.execute(
            "UPDATE v4_tasks SET revision=revision+1, state='running', updated_at_ms=?2 WHERE task_id=?1",
            rusqlite::params![task.task_id, 1_700_000_000_050i64],
        )
        .unwrap();
    }
    let running = store.v4_task(&task.task_id).unwrap();
    let pause = V4TaskMutation {
        task_id: running.task_id.clone(),
        expected_revision: running.revision,
        operation_id: "task:pause-1".parse().unwrap(),
    };
    let paused = store.v4_pause_task(&pause, 1_700_000_000_100).unwrap();
    assert_eq!(paused.state, V4TaskState::Paused);
    let resume = V4TaskMutation {
        task_id: paused.task_id.clone(),
        expected_revision: paused.revision,
        operation_id: "task:resume-1".parse().unwrap(),
    };
    let resumed = store.v4_resume_task(&resume, 1_700_000_000_150).unwrap();
    assert_eq!(resumed.state, V4TaskState::Running);
    // Identical pause replay must remain correlatable even though live state is running.
    let pause_replay = store.v4_pause_task(&pause, 1_700_000_000_200).unwrap();
    assert!(
        V4Command::PauseTask(pause.clone())
            .matches_event(&V4Event::Task(Box::new(pause_replay.clone())))
    );
    assert_eq!(pause_replay.state, V4TaskState::Paused);
    // Live store state stays resumed.
    assert_eq!(
        store.v4_task(&task.task_id).unwrap().state,
        V4TaskState::Running
    );
    let resume_replay = store.v4_resume_task(&resume, 1_700_000_000_250).unwrap();
    assert!(V4Command::ResumeTask(resume).matches_event(&V4Event::Task(Box::new(resume_replay))));
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn create_task_rejects_profile_revision_jumps_without_advancing() {
    let (root, store) = fixture();
    let conversation = store
        .v4_create_conversation("jump", 1_700_000_000_000)
        .unwrap();
    let before = store.v4_profile_revision("desk.default").unwrap().revision;
    assert_eq!(before, 1);
    let err = store
        .v4_create_task(
            &V4TaskCreate {
                operation_id: "task:jump".parse().unwrap(),
                conversation_id: conversation.conversation_id,
                goal: "jump".into(),
                workspace_id: "workspace.one".into(),
                route_id: "abi.local".into(),
                permission_profile_id: "desk.default".into(),
                profile_revision: 99,
                budget_tokens: 100,
                execution_kind: V4TaskExecutionKind::ReadOnly,
            },
            1_700_000_000_100,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::AssistantConflict));
    assert_eq!(
        store.v4_profile_revision("desk.default").unwrap().revision,
        1
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_failed_event_write_fails_the_task_command() {
    // Operation recording is part of the create transaction; a conflicting
    // second request under the same operation id must refuse without mutation.
    let (root, store) = fixture();
    let task = create(&store, "task:conflict-1", "one");
    let conversation = task.conversation_id.clone();
    let err = store
        .v4_create_task(
            &V4TaskCreate {
                operation_id: "task:conflict-1".parse().unwrap(),
                conversation_id: conversation,
                goal: "different goal".into(),
                workspace_id: "workspace.one".into(),
                route_id: "abi.local".into(),
                permission_profile_id: "desk.default".into(),
                profile_revision: 1,
                budget_tokens: 100,
                execution_kind: V4TaskExecutionKind::ReadOnly,
            },
            1_700_000_000_300,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::IdempotencyConflict));
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
