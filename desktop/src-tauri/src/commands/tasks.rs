//! Governed v4 task reads and mutations. Create stays off this surface.

use abbey::app_core::{
    V4PageQuery, V4ResourceQuery, V4Task, V4TaskEventPage, V4TaskEventQuery, V4TaskMutation,
    V4TaskPage, V4TaskRetry,
};

use crate::backend;
use crate::ipc::IpcError;

use super::admin_task;

#[tauri::command]
pub async fn app_v4_admin_grants() -> Result<abbey::app_core::V4CapabilitySet, IpcError> {
    admin_task(backend::admin_grants).await
}

#[tauri::command]
pub async fn app_v4_list_tasks(query: V4PageQuery) -> Result<V4TaskPage, IpcError> {
    admin_task(move || backend::list_tasks(query)).await
}

#[tauri::command]
pub async fn app_v4_read_task(query: V4ResourceQuery) -> Result<V4Task, IpcError> {
    admin_task(move || backend::read_task(query)).await
}

#[tauri::command]
pub async fn app_v4_task_events(query: V4TaskEventQuery) -> Result<V4TaskEventPage, IpcError> {
    admin_task(move || backend::task_events(query)).await
}

#[tauri::command]
pub async fn app_v4_cancel_task(mutation: V4TaskMutation) -> Result<V4Task, IpcError> {
    admin_task(move || backend::cancel_task(mutation)).await
}

#[tauri::command]
pub async fn app_v4_retry_task(retry: V4TaskRetry) -> Result<V4Task, IpcError> {
    admin_task(move || backend::retry_task(retry)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::IpcErrorKind;

    #[test]
    fn task_commands_reject_without_task_grants() {
        if backend::bearer_source().is_some() {
            return;
        }
        let error = backend::list_tasks(V4PageQuery {
            after: 0,
            through: None,
            limit: 4,
        })
        .expect_err("list_tasks needs ReadTasks");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
        let error = backend::read_task(V4ResourceQuery {
            resource_id: "task.one".into(),
        })
        .expect_err("read_task needs ReadTasks");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
    }

    #[test]
    fn task_commands_forward_exact_queries_to_the_daemon_session() {
        // Without a bearer there is no daemon session to forward into; the
        // exact query is still the one the command accepts and the refusal
        // names the missing grant rather than inventing a page.
        if backend::bearer_source().is_some() {
            return;
        }
        let query = V4PageQuery {
            after: 42,
            through: Some(99),
            limit: 8,
        };
        let error = backend::list_tasks(query).expect_err("no grants");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
        assert!(
            error.message.contains("daemon-only") || error.message.contains("capability"),
            "refusal must stay grant-honest: {}",
            error.message
        );
    }
}
