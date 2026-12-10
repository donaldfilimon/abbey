use super::*;
use crate::app_core::{
    V4Action, V4ActionDecision, V4ActionDecisionKind, V4ActionQuery, V4ActionState,
    V4PermissionProfile, V4ProfilePut, V4TaskCreate, V4TaskExecutionKind,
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

fn digest() -> String {
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into()
}

fn fixture_with_task() -> (std::path::PathBuf, RuntimeStore, crate::app_core::V4Task) {
    let root = std::env::temp_dir().join(format!("abbey-v4-action-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = RuntimeStore::open(&RuntimeStore::path_for_state_dir(&root)).unwrap();
    store
        .v4_put_profile(
            &V4ProfilePut {
                operation_id: "profile:action-seed".parse().unwrap(),
                expected_revision: None,
                profile: profile(),
            },
            1_700_000_000_000,
        )
        .unwrap();
    let conversation = store
        .v4_create_conversation("actions", 1_700_000_000_000)
        .unwrap();
    let task = store
        .v4_create_task(
            &V4TaskCreate {
                operation_id: "task:action".parse().unwrap(),
                conversation_id: conversation.conversation_id,
                goal: "need approval".into(),
                workspace_id: "workspace.one".into(),
                route_id: "abi.local".into(),
                permission_profile_id: "desk.default".into(),
                profile_revision: 1,
                budget_tokens: 100,
                execution_kind: V4TaskExecutionKind::Governed,
            },
            1_700_000_000_000,
        )
        .unwrap();
    (root, store, task)
}

fn action_for(task: &crate::app_core::V4Task) -> V4Action {
    V4Action {
        action_id: "action.one".into(),
        task_id: task.task_id.clone(),
        attempt_id: task.current_attempt.attempt_id.clone(),
        run_id: task.current_attempt.run_id.clone(),
        revision: 1,
        operation_id: "op.action".into(),
        resource_label: "write file".into(),
        preview_digest: digest(),
        input_digest: digest(),
        target_digest: digest(),
        binding_digest: digest(),
        expires_at_ms: 1_700_000_100_000,
        state: V4ActionState::AwaitingApproval,
    }
}

#[test]
fn a_decision_binds_action_decision_id_and_kind() {
    let (root, store, task) = fixture_with_task();
    let action = action_for(&task);
    store.v4_put_action(&action, 1_700_000_000_000).unwrap();
    let receipt = store
        .v4_decide_action(
            &V4ActionDecision {
                action_id: action.action_id.clone(),
                task_id: action.task_id.clone(),
                attempt_id: action.attempt_id.clone(),
                expected_revision: 1,
                preview_digest: digest(),
                decision_id: "decision:approve".parse().unwrap(),
                kind: V4ActionDecisionKind::Approve,
            },
            1_700_000_000_100,
        )
        .unwrap();
    assert_eq!(receipt.applied_revision, 2);
    assert_eq!(receipt.decision.kind, V4ActionDecisionKind::Approve);
    let loaded = store
        .v4_action(&V4ActionQuery {
            task_id: action.task_id,
            attempt_id: action.attempt_id,
            action_id: action.action_id,
        })
        .unwrap();
    assert_eq!(loaded.state, V4ActionState::Approved);
    assert_eq!(loaded.revision, 2);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_conflicting_second_decision_is_refused() {
    let (root, store, task) = fixture_with_task();
    let action = action_for(&task);
    store.v4_put_action(&action, 1_700_000_000_000).unwrap();
    store
        .v4_decide_action(
            &V4ActionDecision {
                action_id: action.action_id.clone(),
                task_id: action.task_id.clone(),
                attempt_id: action.attempt_id.clone(),
                expected_revision: 1,
                preview_digest: digest(),
                decision_id: "decision:approve".parse().unwrap(),
                kind: V4ActionDecisionKind::Approve,
            },
            1_700_000_000_100,
        )
        .unwrap();
    // After approve, revision advanced; a deny under a new decision id must conflict.
    let err = store
        .v4_decide_action(
            &V4ActionDecision {
                action_id: action.action_id.clone(),
                task_id: action.task_id.clone(),
                attempt_id: action.attempt_id.clone(),
                expected_revision: 1,
                preview_digest: digest(),
                decision_id: "decision:deny".parse().unwrap(),
                kind: V4ActionDecisionKind::Deny,
            },
            1_700_000_000_200,
        )
        .unwrap_err();
    assert!(matches!(
        err,
        StoreError::AssistantConflict | StoreError::IdempotencyConflict
    ));
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_revoked_decision_cannot_reach_an_effect() {
    let (root, store, task) = fixture_with_task();
    let action = action_for(&task);
    store.v4_put_action(&action, 1_700_000_000_000).unwrap();
    store
        .v4_decide_action(
            &V4ActionDecision {
                action_id: action.action_id.clone(),
                task_id: action.task_id.clone(),
                attempt_id: action.attempt_id.clone(),
                expected_revision: 1,
                preview_digest: digest(),
                decision_id: "decision:approve".parse().unwrap(),
                kind: V4ActionDecisionKind::Approve,
            },
            1_700_000_000_100,
        )
        .unwrap();
    store
        .v4_revoke_action_decision(&action.action_id, 1_700_000_000_150)
        .unwrap();
    let err = store
        .v4_decide_action(
            &V4ActionDecision {
                action_id: action.action_id.clone(),
                task_id: action.task_id.clone(),
                attempt_id: action.attempt_id.clone(),
                expected_revision: 2,
                preview_digest: digest(),
                decision_id: "decision:again".parse().unwrap(),
                kind: V4ActionDecisionKind::Approve,
            },
            1_700_000_000_200,
        )
        .unwrap_err();
    assert!(matches!(err, StoreError::InvalidInput(_)));
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
