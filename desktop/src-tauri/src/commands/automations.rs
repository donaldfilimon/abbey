//! Governed v4 automation surface. Next occurrence comes from the daemon only.

use abbey::app_core::{
    V4Automation, V4AutomationOccurrence, V4AutomationPage, V4AutomationRun, V4AutomationToggle,
    V4AutomationUpsert, V4PageQuery,
};

use crate::backend;
use crate::ipc::IpcError;

use super::admin_task;

#[tauri::command]
pub async fn app_v4_list_automations(query: V4PageQuery) -> Result<V4AutomationPage, IpcError> {
    admin_task(move || backend::list_automations(query)).await
}

#[tauri::command]
pub async fn app_v4_upsert_automation(upsert: V4AutomationUpsert) -> Result<V4Automation, IpcError> {
    admin_task(move || backend::upsert_automation(upsert)).await
}

#[tauri::command]
pub async fn app_v4_set_automation_enabled(
    toggle: V4AutomationToggle,
) -> Result<V4Automation, IpcError> {
    admin_task(move || backend::set_automation_enabled(toggle)).await
}

#[tauri::command]
pub async fn app_v4_run_automation_now(
    run: V4AutomationRun,
) -> Result<V4AutomationOccurrence, IpcError> {
    admin_task(move || backend::run_automation_now(run)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::IpcErrorKind;

    #[test]
    fn automation_commands_reject_without_automation_grants() {
        if backend::bearer_source().is_some() {
            return;
        }
        let error = backend::list_automations(V4PageQuery {
            after: 0,
            through: None,
            limit: 4,
        })
        .expect_err("list_automations needs ReadAutomations");
        assert_eq!(error.kind, IpcErrorKind::Rejected);
    }
}
