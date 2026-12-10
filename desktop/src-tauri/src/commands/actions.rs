//! Action approval decisions over durable v4 authority.

use abbey::app_core::{V4Action, V4ActionDecision, V4ActionDecisionReceipt, V4ActionQuery};

use crate::backend;
use crate::ipc::IpcError;

use super::admin_task;

#[tauri::command]
pub async fn app_v4_read_action(query: V4ActionQuery) -> Result<V4Action, IpcError> {
    admin_task(move || backend::read_action(query)).await
}

#[tauri::command]
pub async fn app_v4_decide_action(
    decision: V4ActionDecision,
) -> Result<V4ActionDecisionReceipt, IpcError> {
    admin_task(move || backend::decide_action(decision)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use abbey::app_core::V4ActionDecisionKind;
    use crate::ipc::IpcErrorKind;

    #[test]
    fn decide_action_rejects_without_decide_grant() {
        if backend::bearer_source().is_some() {
            return;
        }
        let error = backend::decide_action(V4ActionDecision {
            action_id: "action.one".into(),
            task_id: "task.one".into(),
            attempt_id: "attempt.one".into(),
            expected_revision: 1,
            preview_digest: "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                .into(),
            decision_id: "decision:1".parse().unwrap(),
            kind: V4ActionDecisionKind::Deny,
        })
        .expect_err("decide needs DecideActions");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
    }
}
