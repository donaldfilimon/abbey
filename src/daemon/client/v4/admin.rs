//! Typed protocol-v4 admin methods for tasks, automations, and actions.
//!
//! These methods send once and never retry, downgrade, or replay an effect.
//! Grant checks happen locally before any frame leaves the process.

use super::{V4ClientError, V4DaemonSession};
use crate::app_core::{
    V4Action, V4ActionDecision, V4ActionDecisionReceipt, V4ActionQuery, V4Automation,
    V4AutomationOccurrence, V4AutomationPage, V4AutomationRun, V4AutomationToggle,
    V4AutomationUpsert, V4Command, V4Event, V4PageQuery, V4ResourceQuery, V4Task, V4TaskCreate,
    V4TaskEventPage, V4TaskEventQuery, V4TaskMutation, V4TaskPage, V4TaskRetry,
};

impl V4DaemonSession {
    /// Create one task. Deliberately unused by the desktop until creation is reviewed.
    pub fn create_task(&self, create: V4TaskCreate) -> Result<V4Task, V4ClientError> {
        match self.request(V4Command::CreateTask(create))? {
            V4Event::Task(task) => Ok(*task),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// List tasks through the exact page query the caller supplies.
    pub fn list_tasks(&self, query: V4PageQuery) -> Result<V4TaskPage, V4ClientError> {
        match self.request(V4Command::ListTasks(query))? {
            V4Event::Tasks(page) => Ok(page),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Read one task by exact resource id.
    pub fn read_task(&self, query: V4ResourceQuery) -> Result<V4Task, V4ClientError> {
        match self.request(V4Command::ReadTask(query))? {
            V4Event::Task(task) => Ok(*task),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Cancel one task once. Ambiguous outcomes must be reconciled by reads.
    pub fn cancel_task(&self, mutation: V4TaskMutation) -> Result<V4Task, V4ClientError> {
        match self.request(V4Command::CancelTask(mutation))? {
            V4Event::Task(task) => Ok(*task),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Retry one task once against the expected attempt.
    pub fn retry_task(&self, retry: V4TaskRetry) -> Result<V4Task, V4ClientError> {
        match self.request(V4Command::RetryTask(retry))? {
            V4Event::Task(task) => Ok(*task),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Pause one task once.
    pub fn pause_task(&self, mutation: V4TaskMutation) -> Result<V4Task, V4ClientError> {
        match self.request(V4Command::PauseTask(mutation))? {
            V4Event::Task(task) => Ok(*task),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Resume one paused task once.
    pub fn resume_task(&self, mutation: V4TaskMutation) -> Result<V4Task, V4ClientError> {
        match self.request(V4Command::ResumeTask(mutation))? {
            V4Event::Task(task) => Ok(*task),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Read a bounded task-event page.
    pub fn task_events(&self, query: V4TaskEventQuery) -> Result<V4TaskEventPage, V4ClientError> {
        match self.request(V4Command::ReadTaskEvents(query))? {
            V4Event::TaskEvents(page) => Ok(page),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// List automations through the exact page query the caller supplies.
    pub fn list_automations(&self, query: V4PageQuery) -> Result<V4AutomationPage, V4ClientError> {
        match self.request(V4Command::ListAutomations(query))? {
            V4Event::Automations(page) => Ok(page),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Upsert one automation. The daemon owns next-occurrence computation.
    pub fn upsert_automation(
        &self,
        upsert: V4AutomationUpsert,
    ) -> Result<V4Automation, V4ClientError> {
        match self.request(V4Command::UpsertAutomation(upsert))? {
            V4Event::Automation(automation) => Ok(*automation),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Enable or disable one automation once.
    pub fn set_automation_enabled(
        &self,
        toggle: V4AutomationToggle,
    ) -> Result<V4Automation, V4ClientError> {
        match self.request(V4Command::SetAutomationEnabled(toggle))? {
            V4Event::Automation(automation) => Ok(*automation),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Run one automation now. Returns the reserved occurrence, not a local guess.
    pub fn run_automation_now(
        &self,
        run: V4AutomationRun,
    ) -> Result<V4AutomationOccurrence, V4ClientError> {
        match self.request(V4Command::RunAutomationNow(run))? {
            V4Event::AutomationRun(occurrence) => Ok(occurrence),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Read one pending or decided action.
    pub fn read_action(&self, query: V4ActionQuery) -> Result<V4Action, V4ClientError> {
        match self.request(V4Command::ReadAction(query))? {
            V4Event::Action(action) => Ok(*action),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }

    /// Decide one action once. A conflicting decision is the daemon's refusal.
    pub fn decide_action(
        &self,
        decision: V4ActionDecision,
    ) -> Result<V4ActionDecisionReceipt, V4ClientError> {
        match self.request(V4Command::DecideAction(decision))? {
            V4Event::ActionDecision(receipt) => Ok(receipt),
            _ => Err(V4ClientError::InvalidResponse),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_core::{V4Capability, V4CapabilitySet};

    #[test]
    fn admin_calls_stop_locally_when_the_grant_is_absent() {
        // A session constructed with deny-all never leaves the process for admin work.
        let session = V4DaemonSession {
            client: crate::daemon::DaemonClient::new(crate::daemon::DaemonConfig::local(
                std::path::PathBuf::from("/tmp/abbey-admin-absent.sock"),
                crate::daemon::BearerSecret::parse("admin-absent-fixture-bearer-00000001").unwrap(),
            )),
            granted: V4CapabilitySet::deny_all(),
            schema_version: crate::app_core::APP_SCHEMA_V4,
        };
        let query = V4PageQuery {
            after: 0,
            through: None,
            limit: 8,
        };
        assert_eq!(
            session.list_tasks(query.clone()),
            Err(V4ClientError::CapabilityDenied)
        );
        assert_eq!(
            session.list_automations(query),
            Err(V4ClientError::CapabilityDenied)
        );
        assert_eq!(
            session.read_action(V4ActionQuery {
                task_id: "task.one".into(),
                attempt_id: "attempt.one".into(),
                action_id: "action.one".into(),
            }),
            Err(V4ClientError::CapabilityDenied)
        );
        let _ = V4Capability::ReadTasks;
    }
}
