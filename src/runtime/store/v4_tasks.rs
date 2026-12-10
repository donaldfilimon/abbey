//! Durable protocol-v4 task authority (migration 12 tables).

use super::{RuntimeStore, StoreError, ms};
use crate::app_core::{
    RunId, RunState, V4PageQuery, V4Task, V4TaskAttempt, V4TaskCreate, V4TaskExecutionKind,
    V4TaskMutation, V4TaskPage, V4TaskRetry, V4TaskState,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

impl RuntimeStore {
    pub(crate) fn v4_create_task(
        &self,
        create: &V4TaskCreate,
        now_ms: u64,
    ) -> Result<V4Task, StoreError> {
        create
            .validate()
            .map_err(|_| StoreError::InvalidInput("task create"))?;
        let request_digest = request_digest(create)?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = replay_operation(
            &tx,
            create.operation_id.as_str(),
            "task_create",
            &request_digest,
        )? {
            let task = load_task(&tx, &existing)?;
            tx.commit()?;
            return Ok(task);
        }
        ensure_conversation(&tx, create.conversation_id.as_str())?;
        ensure_profile_revision(
            &tx,
            &create.permission_profile_id,
            create.profile_revision,
            now_ms,
        )?;
        let task_id = format!("task.{}", uuid::Uuid::new_v4());
        let attempt_id = format!("attempt.{}", uuid::Uuid::new_v4());
        let run_id = RunId::new();
        let sequence = next_task_sequence(&tx)?;
        tx.execute(
            "INSERT INTO v4_tasks(
                task_id, sequence, revision, conversation_id, goal, workspace_id, route_id,
                permission_profile_id, profile_revision, budget_tokens, execution_kind, state,
                current_attempt_id, created_at_ms, updated_at_ms
             ) VALUES (?1,?2,1,?3,?4,?5,?6,?7,?8,?9,?10,'queued',?11,?12,?12)",
            params![
                task_id,
                sequence as i64,
                create.conversation_id.as_str(),
                create.goal,
                create.workspace_id,
                create.route_id,
                create.permission_profile_id,
                create.profile_revision as i64,
                create.budget_tokens as i64,
                execution_kind_sql(create.execution_kind),
                attempt_id,
                ms(now_ms)?,
            ],
        )?;
        tx.execute(
            "INSERT INTO v4_task_attempts(
                attempt_id, task_id, ordinal, run_id, state, admitted_at_ms, finished_at_ms
             ) VALUES (?1,?2,1,?3,'queued',?4,NULL)",
            params![attempt_id, task_id, run_id.as_str(), ms(now_ms)?],
        )?;
        record_operation(
            &tx,
            create.operation_id.as_str(),
            "task_create",
            &request_digest,
            &task_id,
            now_ms,
        )?;
        let task = load_task(&tx, &task_id)?;
        tx.commit()?;
        Ok(task)
    }

    pub(crate) fn v4_task(&self, task_id: &str) -> Result<V4Task, StoreError> {
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        load_task(&conn, task_id)
    }

    pub(crate) fn v4_tasks_page(&self, query: &V4PageQuery) -> Result<V4TaskPage, StoreError> {
        query
            .validate()
            .map_err(|_| StoreError::InvalidInput("task page"))?;
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let after = query.after;
        let limit = query.limit as usize;
        // Snapshot watermark is independent of the rows returned on this page so
        // a partial page (or an empty continuation) keeps the same `through`
        // correlation that `V4Command::accepts_response` / `matches_event` require.
        let snapshot: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM v4_tasks",
            [],
            |row| row.get(0),
        )?;
        let snapshot = snapshot as u64;
        let through = query.through.unwrap_or(snapshot);
        if through > snapshot || after > through {
            return Err(StoreError::InvalidInput("task page watermark"));
        }
        let mut stmt = conn.prepare(
            "SELECT task_id FROM v4_tasks
             WHERE sequence > ?1 AND sequence <= ?2
             ORDER BY sequence ASC LIMIT ?3",
        )?;
        let ids: Vec<String> = stmt
            .query_map(params![after as i64, through as i64, limit as i64], |row| {
                row.get(0)
            })?
            .collect::<Result<_, _>>()?;
        let mut tasks = Vec::with_capacity(ids.len());
        for id in ids {
            tasks.push(load_task(&conn, &id)?);
        }
        let page = V4TaskPage {
            after,
            through,
            tasks,
        };
        page.validate()
            .map_err(|_| StoreError::CorruptData("task page"))?;
        Ok(page)
    }

    pub(crate) fn v4_cancel_task(
        &self,
        mutation: &V4TaskMutation,
        now_ms: u64,
    ) -> Result<V4Task, StoreError> {
        self.v4_mutate_task(mutation, TaskMutationKind::Cancel, now_ms)
    }

    pub(crate) fn v4_pause_task(
        &self,
        mutation: &V4TaskMutation,
        now_ms: u64,
    ) -> Result<V4Task, StoreError> {
        self.v4_mutate_task(mutation, TaskMutationKind::Pause, now_ms)
    }

    pub(crate) fn v4_resume_task(
        &self,
        mutation: &V4TaskMutation,
        now_ms: u64,
    ) -> Result<V4Task, StoreError> {
        self.v4_mutate_task(mutation, TaskMutationKind::Resume, now_ms)
    }

    pub(crate) fn v4_mutate_task(
        &self,
        mutation: &V4TaskMutation,
        kind: TaskMutationKind,
        now_ms: u64,
    ) -> Result<V4Task, StoreError> {
        mutation
            .validate()
            .map_err(|_| StoreError::InvalidInput("task mutation"))?;
        let request_digest = mutation_digest(mutation, kind)?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = replay_operation(
            &tx,
            mutation.operation_id.as_str(),
            kind.op_name(),
            &request_digest,
        )? {
            // Later pause/resume/cancel cycles can diverge the live task from the
            // original receipt. Replay must still satisfy `matches_event` for this
            // operation without reapplying the mutation.
            let task = correlatable_mutation_receipt(&tx, &existing, mutation, kind)?;
            tx.commit()?;
            return Ok(task);
        }
        let mut task = load_task(&tx, &mutation.task_id)?;
        if task.revision != mutation.expected_revision {
            return Err(StoreError::AssistantConflict);
        }
        let (task_state, run_state) = kind.target_states(&task)?;
        apply_task_state(&tx, &mut task, task_state, run_state, now_ms)?;
        record_operation(
            &tx,
            mutation.operation_id.as_str(),
            kind.op_name(),
            &request_digest,
            &task.task_id,
            now_ms,
        )?;
        let task = load_task(&tx, &task.task_id)?;
        tx.commit()?;
        Ok(task)
    }

    pub(crate) fn v4_retry_task(
        &self,
        retry: &V4TaskRetry,
        now_ms: u64,
    ) -> Result<V4Task, StoreError> {
        retry
            .validate()
            .map_err(|_| StoreError::InvalidInput("task retry"))?;
        let request_digest = retry_digest(retry)?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = replay_operation(
            &tx,
            retry.operation_id.as_str(),
            "task_retry",
            &request_digest,
        )? {
            let task = load_task(&tx, &existing)?;
            tx.commit()?;
            return Ok(task);
        }
        let task = load_task(&tx, &retry.task_id)?;
        if task.revision != retry.expected_revision
            || task.current_attempt.attempt_id != retry.expected_attempt_id
        {
            return Err(StoreError::AssistantConflict);
        }
        if !task.current_attempt.state.is_terminal() {
            return Err(StoreError::InvalidInput("retry requires terminal attempt"));
        }
        let attempt_id = format!("attempt.{}", uuid::Uuid::new_v4());
        let run_id = RunId::new();
        let ordinal = task.current_attempt.ordinal.saturating_add(1);
        tx.execute(
            "INSERT INTO v4_task_attempts(
                attempt_id, task_id, ordinal, run_id, state, admitted_at_ms, finished_at_ms
             ) VALUES (?1,?2,?3,?4,'queued',?5,NULL)",
            params![
                attempt_id,
                task.task_id,
                ordinal as i64,
                run_id.as_str(),
                ms(now_ms)?
            ],
        )?;
        tx.execute(
            "UPDATE v4_tasks SET revision=revision+1, state='queued', current_attempt_id=?2, updated_at_ms=?3 WHERE task_id=?1",
            params![task.task_id, attempt_id, ms(now_ms)?],
        )?;
        record_operation(
            &tx,
            retry.operation_id.as_str(),
            "task_retry",
            &request_digest,
            &task.task_id,
            now_ms,
        )?;
        let task = load_task(&tx, &task.task_id)?;
        tx.commit()?;
        Ok(task)
    }

    pub(crate) fn v4_recover_tasks(&self, now_ms: u64) -> Result<u32, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<(String, String)> = {
            let mut stmt = tx.prepare(
                "SELECT t.task_id, t.current_attempt_id FROM v4_tasks t
                 JOIN v4_task_attempts a ON a.task_id=t.task_id AND a.attempt_id=t.current_attempt_id
                 WHERE a.state IN ('queued','starting','running','cancel_requested')",
            )?;
            stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?
        };
        let mut count = 0u32;
        for (task_id, attempt_id) in ids {
            tx.execute(
                "UPDATE v4_task_attempts SET state='interrupted', finished_at_ms=?3
                 WHERE task_id=?1 AND attempt_id=?2 AND finished_at_ms IS NULL",
                params![task_id, attempt_id, ms(now_ms)?],
            )?;
            tx.execute(
                "UPDATE v4_tasks SET revision=revision+1, state='interrupted', updated_at_ms=?2 WHERE task_id=?1",
                params![task_id, ms(now_ms)?],
            )?;
            count = count.saturating_add(1);
        }
        tx.commit()?;
        Ok(count)
    }
}

#[derive(Clone, Copy)]
pub(crate) enum TaskMutationKind {
    Cancel,
    Pause,
    Resume,
}

impl TaskMutationKind {
    fn op_name(self) -> &'static str {
        match self {
            Self::Cancel => "task_cancel",
            Self::Pause => "task_pause",
            Self::Resume => "task_resume",
        }
    }

    fn target_states(self, task: &V4Task) -> Result<(V4TaskState, RunState), StoreError> {
        match self {
            Self::Cancel => Ok((V4TaskState::CancelRequested, RunState::CancelRequested)),
            Self::Pause => {
                if !matches!(
                    task.state,
                    V4TaskState::Queued | V4TaskState::Starting | V4TaskState::Running
                ) {
                    return Err(StoreError::InvalidInput("pause requires active task"));
                }
                Ok((V4TaskState::Paused, RunState::Running))
            }
            Self::Resume => {
                if task.state != V4TaskState::Paused {
                    return Err(StoreError::InvalidInput("resume requires paused task"));
                }
                Ok((V4TaskState::Running, RunState::Running))
            }
        }
    }

    /// States that satisfy `V4Command::matches_event` for an identical replay.
    fn receipt_states(self) -> (V4TaskState, RunState) {
        match self {
            Self::Cancel => (V4TaskState::CancelRequested, RunState::CancelRequested),
            Self::Pause => (V4TaskState::Paused, RunState::Running),
            Self::Resume => (V4TaskState::Running, RunState::Running),
        }
    }
}

/// Rebuild a correlatable mutation receipt from the operation id without mutating.
fn correlatable_mutation_receipt(
    tx: &Transaction<'_>,
    task_id: &str,
    mutation: &V4TaskMutation,
    kind: TaskMutationKind,
) -> Result<V4Task, StoreError> {
    let mut task = load_task(tx, task_id)?;
    if task.task_id != mutation.task_id {
        return Err(StoreError::CorruptData("mutation receipt"));
    }
    // CancelTask accepts CancelRequested and several terminal outcomes. After a
    // restart, recovery may already have terminalized the attempt as Interrupted;
    // preserve that correlatable terminal receipt instead of synthesizing a
    // nonterminal CancelRequested that clears finished_at_ms.
    if matches!(kind, TaskMutationKind::Cancel)
        && matches!(
            task.state,
            V4TaskState::CancelRequested
                | V4TaskState::Cancelled
                | V4TaskState::Succeeded
                | V4TaskState::Failed
                | V4TaskState::Interrupted
        )
    {
        if task.revision < mutation.expected_revision {
            task.revision = mutation.expected_revision.saturating_add(1);
        }
        task.validate()
            .map_err(|_| StoreError::CorruptData("mutation receipt"))?;
        return Ok(task);
    }
    let (task_state, run_state) = kind.receipt_states();
    task.state = task_state;
    task.current_attempt.state = run_state;
    if run_state.is_terminal() {
        if task.current_attempt.finished_at_ms.is_none() {
            task.current_attempt.finished_at_ms = Some(task.updated_at_ms);
        }
    } else {
        task.current_attempt.finished_at_ms = None;
    }
    if task.revision < mutation.expected_revision {
        task.revision = mutation.expected_revision.saturating_add(1);
    }
    task.validate()
        .map_err(|_| StoreError::CorruptData("mutation receipt"))?;
    Ok(task)
}

fn apply_task_state(
    tx: &Transaction<'_>,
    task: &mut V4Task,
    task_state: V4TaskState,
    run_state: RunState,
    now_ms: u64,
) -> Result<(), StoreError> {
    let finished = run_state.is_terminal().then_some(now_ms);
    tx.execute(
        "UPDATE v4_task_attempts SET state=?3, finished_at_ms=COALESCE(finished_at_ms, ?4)
         WHERE task_id=?1 AND attempt_id=?2",
        params![
            task.task_id,
            task.current_attempt.attempt_id,
            run_state_sql(run_state),
            finished.map(ms).transpose()?,
        ],
    )?;
    tx.execute(
        "UPDATE v4_tasks SET revision=revision+1, state=?2, updated_at_ms=?3 WHERE task_id=?1",
        params![task.task_id, task_state_sql(task_state), ms(now_ms)?],
    )?;
    Ok(())
}

fn load_task(conn: &rusqlite::Connection, task_id: &str) -> Result<V4Task, StoreError> {
    let row = conn.query_row(
        "SELECT t.task_id, t.revision, t.sequence, t.conversation_id, t.goal, t.workspace_id,
                t.route_id, t.permission_profile_id, t.profile_revision, t.budget_tokens,
                t.execution_kind, t.state, t.created_at_ms, t.updated_at_ms,
                a.attempt_id, a.run_id, a.ordinal, a.state, a.admitted_at_ms, a.finished_at_ms
         FROM v4_tasks t
         JOIN v4_task_attempts a ON a.task_id=t.task_id AND a.attempt_id=t.current_attempt_id
         WHERE t.task_id=?1",
        params![task_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, i64>(8)?,
                row.get::<_, i64>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, String>(11)?,
                row.get::<_, i64>(12)?,
                row.get::<_, i64>(13)?,
                row.get::<_, String>(14)?,
                row.get::<_, String>(15)?,
                row.get::<_, i64>(16)?,
                row.get::<_, String>(17)?,
                row.get::<_, i64>(18)?,
                row.get::<_, Option<i64>>(19)?,
            ))
        },
    );
    let row = match row {
        Ok(v) => v,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Err(StoreError::AssistantNotFound),
        Err(e) => return Err(e.into()),
    };
    let (
        task_id,
        revision,
        sequence,
        conversation_id,
        goal,
        workspace_id,
        route_id,
        permission_profile_id,
        profile_revision,
        budget_tokens,
        execution_kind,
        state,
        created_at_ms,
        updated_at_ms,
        attempt_id,
        run_id,
        ordinal,
        attempt_state,
        admitted_at_ms,
        finished_at_ms,
    ) = row;
    let task = V4Task {
        task_id,
        revision: revision as u64,
        sequence: sequence as u64,
        conversation_id: conversation_id
            .parse()
            .map_err(|_| StoreError::CorruptData("task conversation"))?,
        goal,
        workspace_id,
        route_id,
        permission_profile_id,
        profile_revision: profile_revision as u64,
        budget_tokens: budget_tokens as u32,
        execution_kind: parse_execution_kind(&execution_kind)?,
        state: parse_task_state(&state)?,
        current_attempt: V4TaskAttempt {
            attempt_id,
            run_id: run_id
                .parse()
                .map_err(|_| StoreError::CorruptData("task run"))?,
            ordinal: ordinal as u32,
            state: parse_run_state(&attempt_state)?,
            admitted_at_ms: admitted_at_ms as u64,
            finished_at_ms: finished_at_ms.map(|v| v as u64),
        },
        created_at_ms: created_at_ms as u64,
        updated_at_ms: updated_at_ms as u64,
    };
    task.validate()
        .map_err(|_| StoreError::CorruptData("task invalid"))?;
    Ok(task)
}

fn ensure_conversation(tx: &Transaction<'_>, id: &str) -> Result<(), StoreError> {
    let ok: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM assistant_conversations WHERE id=?1 AND deleted=0",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    if ok.is_none() {
        return Err(StoreError::ConversationNotFound(id.into()));
    }
    Ok(())
}

fn ensure_profile_revision(
    tx: &Transaction<'_>,
    profile_id: &str,
    revision: u64,
    _now_ms: u64,
) -> Result<(), StoreError> {
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM assistant_permission_profiles WHERE profile_id=?1",
            params![profile_id],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(StoreError::AssistantNotFound);
    }
    let current: Option<i64> = tx
        .query_row(
            "SELECT revision FROM v4_profile_revisions WHERE profile_id=?1",
            params![profile_id],
            |row| row.get(0),
        )
        .optional()?;
    // CreateTask may only bind an existing authoritative snapshot. Revision
    // advancement belongs to the profile-update transaction, never task admission.
    match current {
        Some(rev) if rev as u64 == revision => Ok(()),
        Some(_) | None => Err(StoreError::AssistantConflict),
    }
}

fn next_task_sequence(tx: &Transaction<'_>) -> Result<u64, StoreError> {
    let max: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sequence), 0) FROM v4_tasks",
        [],
        |row| row.get(0),
    )?;
    Ok((max as u64).saturating_add(1))
}

fn replay_operation(
    tx: &Transaction<'_>,
    operation_id: &str,
    kind: &str,
    request_digest: &str,
) -> Result<Option<String>, StoreError> {
    let row: Option<(String, String, String)> = tx
        .query_row(
            "SELECT kind, request_digest, resource_id FROM v4_admin_operations WHERE operation_id=?1",
            params![operation_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((stored_kind, stored_digest, resource_id))
            if stored_kind == kind && stored_digest == request_digest =>
        {
            Ok(Some(resource_id))
        }
        Some(_) => Err(StoreError::IdempotencyConflict),
    }
}

fn record_operation(
    tx: &Transaction<'_>,
    operation_id: &str,
    kind: &str,
    request_digest: &str,
    resource_id: &str,
    now_ms: u64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO v4_admin_operations(operation_id, kind, request_digest, resource_id, created_at_ms)
         VALUES (?1,?2,?3,?4,?5)",
        params![
            operation_id,
            kind,
            request_digest,
            resource_id,
            ms(now_ms)?
        ],
    )?;
    Ok(())
}

fn request_digest(create: &V4TaskCreate) -> Result<String, StoreError> {
    let body = serde_json::to_vec(create).map_err(|_| StoreError::InvalidInput("task digest"))?;
    Ok(sha_hex(&[&body[..]]))
}

fn mutation_digest(
    mutation: &V4TaskMutation,
    kind: TaskMutationKind,
) -> Result<String, StoreError> {
    let body =
        serde_json::to_vec(mutation).map_err(|_| StoreError::InvalidInput("mutation digest"))?;
    Ok(sha_hex(&[kind.op_name().as_bytes(), b":", &body]))
}

fn retry_digest(retry: &V4TaskRetry) -> Result<String, StoreError> {
    let body = serde_json::to_vec(retry).map_err(|_| StoreError::InvalidInput("retry digest"))?;
    Ok(sha_hex(&[&body[..]]))
}

fn sha_hex(parts: &[&[u8]]) -> String {
    let mut h = Sha256::new();
    for part in parts {
        h.update(part);
    }
    h.finalize()
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            use std::fmt::Write;
            let _ = write!(out, "{b:02x}");
            out
        })
}

fn execution_kind_sql(kind: V4TaskExecutionKind) -> &'static str {
    match kind {
        V4TaskExecutionKind::ReadOnly => "read_only",
        V4TaskExecutionKind::Governed => "governed",
    }
}

fn parse_execution_kind(v: &str) -> Result<V4TaskExecutionKind, StoreError> {
    match v {
        "read_only" => Ok(V4TaskExecutionKind::ReadOnly),
        "governed" => Ok(V4TaskExecutionKind::Governed),
        _ => Err(StoreError::CorruptData("execution kind")),
    }
}

fn task_state_sql(state: V4TaskState) -> &'static str {
    match state {
        V4TaskState::Queued => "queued",
        V4TaskState::Starting => "starting",
        V4TaskState::Running => "running",
        V4TaskState::AwaitingApproval => "awaiting_approval",
        V4TaskState::Paused => "paused",
        V4TaskState::Succeeded => "succeeded",
        V4TaskState::Failed => "failed",
        V4TaskState::Cancelled => "cancelled",
        V4TaskState::CancelRequested => "cancel_requested",
        V4TaskState::Interrupted => "interrupted",
    }
}

fn parse_task_state(v: &str) -> Result<V4TaskState, StoreError> {
    match v {
        "queued" => Ok(V4TaskState::Queued),
        "starting" => Ok(V4TaskState::Starting),
        "running" => Ok(V4TaskState::Running),
        "awaiting_approval" => Ok(V4TaskState::AwaitingApproval),
        "paused" => Ok(V4TaskState::Paused),
        "succeeded" => Ok(V4TaskState::Succeeded),
        "failed" => Ok(V4TaskState::Failed),
        "cancelled" => Ok(V4TaskState::Cancelled),
        "cancel_requested" => Ok(V4TaskState::CancelRequested),
        "interrupted" => Ok(V4TaskState::Interrupted),
        _ => Err(StoreError::CorruptData("task state")),
    }
}

fn run_state_sql(state: RunState) -> &'static str {
    match state {
        RunState::Queued => "queued",
        RunState::Starting => "starting",
        RunState::Running => "running",
        RunState::CancelRequested => "cancel_requested",
        RunState::Succeeded => "succeeded",
        RunState::Failed => "failed",
        RunState::Cancelled => "cancelled",
        RunState::Interrupted => "interrupted",
    }
}

fn parse_run_state(v: &str) -> Result<RunState, StoreError> {
    match v {
        "queued" => Ok(RunState::Queued),
        "starting" => Ok(RunState::Starting),
        "running" => Ok(RunState::Running),
        "cancel_requested" => Ok(RunState::CancelRequested),
        "succeeded" => Ok(RunState::Succeeded),
        "failed" => Ok(RunState::Failed),
        "cancelled" => Ok(RunState::Cancelled),
        "interrupted" => Ok(RunState::Interrupted),
        _ => Err(StoreError::CorruptData("attempt state")),
    }
}

#[cfg(test)]
#[path = "v4_tasks_tests.rs"]
mod tests;
