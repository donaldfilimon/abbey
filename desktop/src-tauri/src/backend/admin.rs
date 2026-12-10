//! Separately negotiated protocol-v4 admin session (Branch S).
//!
//! Conversation authority stays on schema 2. Task, automation, and action
//! commands require schema 3 and a distinct grant set. This module never
//! reuses the conversation session object and never falls back in-process.

use super::{Route, route};
use crate::ipc::{IpcError, IpcErrorKind};
use abbey::app_core::*;
use abbey::daemon::{V4ClientError, V4DaemonSession};

/// Exact admin grants this desktop may request. Create-task is omitted until
/// the Task 9 product decision allows originating work from the window.
fn requested() -> V4CapabilitySet {
    V4CapabilitySet::from_sorted(vec![
        V4Capability::ReadTasks,
        V4Capability::WriteTasks,
        V4Capability::ReadAutomations,
        V4Capability::WriteAutomations,
        V4Capability::DecideActions,
    ])
    .expect("canonical admin grants")
}

fn session() -> Result<V4DaemonSession, IpcError> {
    session_for(route()?)
}

fn session_for(route: Route) -> Result<V4DaemonSession, IpcError> {
    match route {
        Route::Daemon(client) => client.negotiate_v4(requested()).map_err(error),
        Route::InProcess(_) => Err(IpcError::new(
            IpcErrorKind::Rejected,
            "v4 admin authority is daemon-only",
        )),
    }
}

fn error(value: V4ClientError) -> IpcError {
    let kind = match value {
        V4ClientError::UnsupportedPlatform => IpcErrorKind::UnsupportedPlatform,
        V4ClientError::Transport => IpcErrorKind::Transport,
        V4ClientError::InvalidResponse => IpcErrorKind::Protocol,
        V4ClientError::CapabilityDenied => IpcErrorKind::Rejected,
        V4ClientError::Rejected(V4ErrorCode::NotFound) => IpcErrorKind::NotFound,
        V4ClientError::Rejected(
            V4ErrorCode::Internal
            | V4ErrorCode::DeadlineExceeded
            | V4ErrorCode::Cancelled
            | V4ErrorCode::BudgetExceeded
            | V4ErrorCode::RateLimited
            | V4ErrorCode::ResponseTooLarge,
        ) => IpcErrorKind::Transport,
        _ => IpcErrorKind::Rejected,
    };
    IpcError::new(kind, value.to_string())
}

fn require(session: &V4DaemonSession, capability: V4Capability) -> Result<(), IpcError> {
    if session.grants().contains(capability) {
        Ok(())
    } else {
        Err(IpcError::new(
            IpcErrorKind::Rejected,
            format!("protocol-v4 capability {capability:?} was not granted"),
        ))
    }
}

/// Negotiated admin grants. No bearer → empty set. Never falls back in-process.
pub fn admin_grants() -> Result<V4CapabilitySet, IpcError> {
    let route = route()?;
    if matches!(route, Route::InProcess(_)) {
        return Ok(V4CapabilitySet::deny_all());
    }
    Ok(session_for(route)?.grants().clone())
}

pub fn list_tasks(query: V4PageQuery) -> Result<V4TaskPage, IpcError> {
    let session = session()?;
    require(&session, V4Capability::ReadTasks)?;
    session.list_tasks(query).map_err(error)
}

pub fn read_task(query: V4ResourceQuery) -> Result<V4Task, IpcError> {
    let session = session()?;
    require(&session, V4Capability::ReadTasks)?;
    session.read_task(query).map_err(error)
}

pub fn task_events(query: V4TaskEventQuery) -> Result<V4TaskEventPage, IpcError> {
    let session = session()?;
    require(&session, V4Capability::ReadTasks)?;
    session.task_events(query).map_err(error)
}

pub fn cancel_task(mutation: V4TaskMutation) -> Result<V4Task, IpcError> {
    let session = session()?;
    require(&session, V4Capability::WriteTasks)?;
    session.cancel_task(mutation).map_err(error)
}

pub fn retry_task(retry: V4TaskRetry) -> Result<V4Task, IpcError> {
    let session = session()?;
    require(&session, V4Capability::WriteTasks)?;
    session.retry_task(retry).map_err(error)
}

pub fn list_automations(query: V4PageQuery) -> Result<V4AutomationPage, IpcError> {
    let session = session()?;
    require(&session, V4Capability::ReadAutomations)?;
    session.list_automations(query).map_err(error)
}

pub fn upsert_automation(upsert: V4AutomationUpsert) -> Result<V4Automation, IpcError> {
    let session = session()?;
    require(&session, V4Capability::WriteAutomations)?;
    session.upsert_automation(upsert).map_err(error)
}

pub fn set_automation_enabled(toggle: V4AutomationToggle) -> Result<V4Automation, IpcError> {
    let session = session()?;
    require(&session, V4Capability::WriteAutomations)?;
    session.set_automation_enabled(toggle).map_err(error)
}

pub fn run_automation_now(run: V4AutomationRun) -> Result<V4AutomationOccurrence, IpcError> {
    let session = session()?;
    require(&session, V4Capability::WriteAutomations)?;
    session.run_automation_now(run).map_err(error)
}

pub fn read_action(query: V4ActionQuery) -> Result<V4Action, IpcError> {
    let session = session()?;
    require(&session, V4Capability::ReadTasks)?;
    session.read_action(query).map_err(error)
}

pub fn decide_action(decision: V4ActionDecision) -> Result<V4ActionDecisionReceipt, IpcError> {
    let session = session()?;
    require(&session, V4Capability::DecideActions)?;
    session.decide_action(decision).map_err(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_commands_reject_without_task_grants() {
        // No bearer configured in this process → in-process route → rejected.
        if crate::backend::bearer_source().is_some() {
            return;
        }
        let query = V4PageQuery {
            after: 0,
            through: None,
            limit: 8,
        };
        let error = list_tasks(query).expect_err("tasks need a daemon grant");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
        let error = cancel_task(V4TaskMutation {
            task_id: "task.one".into(),
            expected_revision: 1,
            operation_id: "cancel:1".parse().unwrap(),
        })
        .expect_err("cancel needs write_tasks");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
    }

    #[test]
    fn automation_commands_reject_without_automation_grants() {
        if crate::backend::bearer_source().is_some() {
            return;
        }
        let error = list_automations(V4PageQuery {
            after: 0,
            through: None,
            limit: 8,
        })
        .expect_err("automations need a daemon grant");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
    }

    #[test]
    fn decide_action_rejects_without_decide_grant() {
        if crate::backend::bearer_source().is_some() {
            return;
        }
        let error = decide_action(V4ActionDecision {
            action_id: "action.one".into(),
            task_id: "task.one".into(),
            attempt_id: "attempt.one".into(),
            expected_revision: 1,
            preview_digest:
                "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".into(),
            decision_id: "decision:1".parse().unwrap(),
            kind: V4ActionDecisionKind::Deny,
        })
        .expect_err("decide needs decide_actions");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
    }

    #[test]
    fn admin_session_requests_schema3_not_conversation_schema2() {
        // Branch S: admin caps are not conversation caps, so schema 2 must refuse them.
        let requested = requested();
        assert!(
            requested
                .as_slice()
                .iter()
                .any(|capability| !capability.is_conversation()),
            "admin session must request non-conversation caps"
        );
    }
}
