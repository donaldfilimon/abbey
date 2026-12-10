//! Durable protocol-v4 automation specs and occurrence reservation (migration 12).

use super::{RuntimeStore, StoreError, ms};
use crate::app_core::{
    ConversationId, RunId, RunState, V4Automation, V4AutomationOccurrence, V4AutomationPage,
    V4AutomationRun, V4AutomationToggle, V4AutomationUpsert, V4OccurrenceSource, V4OccurrenceState,
    V4PageQuery, V4ScheduleKind, V4TaskState,
};
use crate::automation_schedule::{CompiledSchedule, ScheduleKind, ScheduleSpec};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

impl RuntimeStore {
    pub(crate) fn v4_upsert_automation(
        &self,
        upsert: &V4AutomationUpsert,
        now_ms: u64,
    ) -> Result<V4Automation, StoreError> {
        upsert
            .validate()
            .map_err(|_| StoreError::InvalidInput("automation upsert"))?;
        let request_digest = digest_json(upsert)?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = replay(
            &tx,
            upsert.operation_id.as_str(),
            "automation_upsert",
            &request_digest,
        )? {
            let auto = load_automation(&tx, &existing)?;
            tx.commit()?;
            return Ok(auto);
        }
        ensure_profile_revision(
            &tx,
            &upsert.permission_profile_id,
            upsert.profile_revision,
            now_ms,
        )?;
        let current: Option<(i64, i64, i64)> = tx
            .query_row(
                "SELECT revision, sequence, created_at_ms FROM v4_automations WHERE automation_id=?1",
                params![upsert.automation_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let (revision, sequence, created_at_ms) = match (current, upsert.expected_revision) {
            (None, None) => {
                let sequence: i64 = tx.query_row(
                    "SELECT COALESCE(MAX(sequence),0)+1 FROM v4_automations",
                    [],
                    |row| row.get(0),
                )?;
                (1i64, sequence, ms(now_ms)?)
            }
            (Some((rev, seq, created)), Some(expected)) if rev as u64 == expected => {
                (rev + 1, seq, created)
            }
            (Some(_), _) | (None, Some(_)) => return Err(StoreError::AssistantConflict),
        };
        let next_run = next_run_ms(upsert, now_ms)?;
        let spec_json =
            serde_json::to_string(upsert).map_err(|_| StoreError::InvalidInput("auto json"))?;
        if current.is_none() {
            tx.execute(
                "INSERT INTO v4_automations(
                    automation_id, sequence, revision, spec_json, enabled, cursor_ms,
                    next_run_at_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1,?2,?3,?4,?5,0,?6,?7,?7)",
                params![
                    upsert.automation_id,
                    sequence,
                    revision,
                    spec_json,
                    i64::from(upsert.enabled),
                    next_run.map(|v| v as i64),
                    created_at_ms
                ],
            )?;
        } else {
            tx.execute(
                "UPDATE v4_automations SET revision=?2, spec_json=?3, enabled=?4,
                 next_run_at_ms=?5, updated_at_ms=?6
                 WHERE automation_id=?1",
                params![
                    upsert.automation_id,
                    revision,
                    spec_json,
                    i64::from(upsert.enabled),
                    next_run.map(|v| v as i64),
                    ms(now_ms)?
                ],
            )?;
        }
        record(
            &tx,
            upsert.operation_id.as_str(),
            "automation_upsert",
            &request_digest,
            &upsert.automation_id,
            now_ms,
        )?;
        let auto = load_automation(&tx, &upsert.automation_id)?;
        tx.commit()?;
        Ok(auto)
    }

    pub(crate) fn v4_automations_page(
        &self,
        query: &V4PageQuery,
    ) -> Result<V4AutomationPage, StoreError> {
        query
            .validate()
            .map_err(|_| StoreError::InvalidInput("automation page"))?;
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let ceiling = query.through.map(|v| v as i64).unwrap_or(i64::MAX);
        let mut stmt = conn.prepare(
            "SELECT automation_id FROM v4_automations
             WHERE sequence > ?1 AND sequence <= ?2
             ORDER BY sequence ASC LIMIT ?3",
        )?;
        let ids: Vec<String> = stmt
            .query_map(
                params![query.after as i64, ceiling, query.limit as i64],
                |row| row.get(0),
            )?
            .collect::<Result<_, _>>()?;
        let mut automations = Vec::new();
        let mut through = query.after;
        for id in ids {
            let auto = load_automation(&conn, &id)?;
            through = through.max(auto.sequence);
            automations.push(auto);
        }
        let page = V4AutomationPage {
            after: query.after,
            through,
            automations,
        };
        page.validate()
            .map_err(|_| StoreError::CorruptData("automation page"))?;
        Ok(page)
    }

    pub(crate) fn v4_automations(
        &self,
        query: &crate::app_core::V4ConversationQuery,
    ) -> Result<V4AutomationPage, StoreError> {
        self.v4_automations_page(&V4PageQuery {
            after: 0,
            through: None,
            limit: query.limit.max(1),
        })
    }

    pub(crate) fn v4_set_automation_enabled(
        &self,
        toggle: &V4AutomationToggle,
        now_ms: u64,
    ) -> Result<V4Automation, StoreError> {
        toggle
            .validate()
            .map_err(|_| StoreError::InvalidInput("automation toggle"))?;
        let request_digest = digest_json(toggle)?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = replay(
            &tx,
            toggle.operation_id.as_str(),
            "automation_toggle",
            &request_digest,
        )? {
            let auto = load_automation(&tx, &existing)?;
            tx.commit()?;
            return Ok(auto);
        }
        let mut auto = load_automation(&tx, &toggle.automation_id)?;
        if auto.revision != toggle.expected_revision {
            return Err(StoreError::AssistantConflict);
        }
        auto.spec.enabled = toggle.enabled;
        auto.spec.expected_revision = Some(auto.revision);
        auto.spec.operation_id = toggle.operation_id.clone();
        let revision = auto.revision as i64 + 1;
        let spec_json = serde_json::to_string(&auto.spec)
            .map_err(|_| StoreError::InvalidInput("auto json"))?;
        tx.execute(
            "UPDATE v4_automations SET revision=?2, spec_json=?3, enabled=?4, updated_at_ms=?5
             WHERE automation_id=?1",
            params![
                toggle.automation_id,
                revision,
                spec_json,
                i64::from(toggle.enabled),
                ms(now_ms)?
            ],
        )?;
        if !toggle.enabled {
            tx.execute(
                "UPDATE v4_automation_occurrences SET state='cancelled'
                 WHERE automation_id=?1 AND state='reserved'",
                params![toggle.automation_id],
            )?;
        }
        record(
            &tx,
            toggle.operation_id.as_str(),
            "automation_toggle",
            &request_digest,
            &toggle.automation_id,
            now_ms,
        )?;
        let auto = load_automation(&tx, &toggle.automation_id)?;
        tx.commit()?;
        Ok(auto)
    }

    pub(crate) fn v4_reserve_due_occurrences(
        &self,
        now_ms: u64,
    ) -> Result<Vec<V4AutomationOccurrence>, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT automation_id FROM v4_automations WHERE enabled=1 ORDER BY sequence ASC",
            )?;
            stmt.query_map([], |row| row.get(0))?
                .collect::<Result<_, _>>()?
        };
        let mut reserved = Vec::new();
        for id in ids {
            if let Some(occurrence) = reserve_one(&tx, &id, now_ms)? {
                reserved.push(occurrence);
            }
        }
        tx.commit()?;
        Ok(reserved)
    }

    pub(crate) fn v4_run_automation_now(
        &self,
        run: &V4AutomationRun,
        now_ms: u64,
    ) -> Result<V4AutomationOccurrence, StoreError> {
        run.validate()
            .map_err(|_| StoreError::InvalidInput("automation run"))?;
        let request_digest = digest_json(run)?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = replay(
            &tx,
            run.operation_id.as_str(),
            "automation_run",
            &request_digest,
        )? {
            let occurrence = load_occurrence(&tx, &existing)?;
            tx.commit()?;
            return Ok(occurrence);
        }
        let auto = load_automation(&tx, &run.automation_id)?;
        if auto.revision != run.expected_revision {
            return Err(StoreError::AssistantConflict);
        }
        if overlapping_active(&tx, &run.automation_id)? {
            return Err(StoreError::AssistantConflict);
        }
        let occurrence = admit_occurrence(
            &tx,
            &auto,
            V4OccurrenceSource::Manual {
                operation_id: run.operation_id.clone(),
            },
            now_ms,
        )?;
        record(
            &tx,
            run.operation_id.as_str(),
            "automation_run",
            &request_digest,
            &occurrence.occurrence_id,
            now_ms,
        )?;
        tx.commit()?;
        Ok(occurrence)
    }
}

fn reserve_one(
    tx: &Transaction<'_>,
    automation_id: &str,
    now_ms: u64,
) -> Result<Option<V4AutomationOccurrence>, StoreError> {
    let auto = load_automation(tx, automation_id)?;
    if !auto.spec.enabled {
        return Ok(None);
    }
    if overlapping_active(tx, automation_id)? {
        return Ok(None);
    }
    let cursor: i64 = tx.query_row(
        "SELECT cursor_ms FROM v4_automations WHERE automation_id=?1",
        params![automation_id],
        |row| row.get(0),
    )?;
    let compiled = compiled(&auto.spec)?;
    let catch = compiled
        .catch_up(cursor as u64, now_ms)
        .map_err(|_| StoreError::InvalidInput("schedule catch-up"))?;
    let Some(latest) = catch.latest_due else {
        if let Some(next) = catch.next {
            tx.execute(
                "UPDATE v4_automations SET next_run_at_ms=?2 WHERE automation_id=?1",
                params![automation_id, next.scheduled_at_ms as i64],
            )?;
        }
        return Ok(None);
    };
    let scheduled_at_ms = latest.scheduled_at_ms;
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM v4_automation_occurrences
             WHERE automation_id=?1 AND revision=?2 AND scheduled_at_ms=?3",
            params![automation_id, auto.revision as i64, scheduled_at_ms as i64],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        tx.execute(
            "UPDATE v4_automations SET cursor_ms=?2, next_run_at_ms=?3 WHERE automation_id=?1",
            params![
                automation_id,
                scheduled_at_ms as i64,
                catch.next.map(|n| n.scheduled_at_ms as i64)
            ],
        )?;
        return Ok(None);
    }
    let occurrence = admit_occurrence(
        tx,
        &auto,
        V4OccurrenceSource::Scheduled { scheduled_at_ms },
        now_ms,
    )?;
    tx.execute(
        "UPDATE v4_automations SET cursor_ms=?2, next_run_at_ms=?3 WHERE automation_id=?1",
        params![
            automation_id,
            scheduled_at_ms as i64,
            catch.next.map(|n| n.scheduled_at_ms as i64)
        ],
    )?;
    Ok(Some(occurrence))
}

fn admit_occurrence(
    tx: &Transaction<'_>,
    auto: &V4Automation,
    source: V4OccurrenceSource,
    now_ms: u64,
) -> Result<V4AutomationOccurrence, StoreError> {
    let conversation_id = ConversationId::new();
    let stamp = chrono::DateTime::<chrono::Utc>::from_timestamp_millis(now_ms as i64)
        .ok_or(StoreError::InvalidInput("timestamp"))?
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    tx.execute(
        "INSERT OR IGNORE INTO conversations(id, created_at, updated_at) VALUES (?1, ?2, ?2)",
        params![conversation_id.as_str(), stamp],
    )?;
    let seq: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sequence), 0)+1 FROM assistant_conversations",
        [],
        |row| row.get(0),
    )?;
    let title = format!("automation:{}", auto.spec.automation_id);
    tx.execute(
        "INSERT INTO assistant_conversations(
            id, sequence, title, archived, pinned, imported_history, deleted,
            created_at_ms, updated_at_ms
         ) VALUES (?1,?2,?3,0,0,0,0,?4,?4)",
        params![conversation_id.as_str(), seq, title, ms(now_ms)?],
    )?;
    let task_id = format!("task.{}", uuid::Uuid::new_v4());
    let attempt_id = format!("attempt.{}", uuid::Uuid::new_v4());
    let run_id = RunId::new();
    let task_sequence: i64 = tx.query_row(
        "SELECT COALESCE(MAX(sequence),0)+1 FROM v4_tasks",
        [],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO v4_tasks(
            task_id, sequence, revision, conversation_id, goal, workspace_id, route_id,
            permission_profile_id, profile_revision, budget_tokens, execution_kind, state,
            current_attempt_id, created_at_ms, updated_at_ms
         ) VALUES (?1,?2,1,?3,?4,?5,?6,?7,?8,?9,'read_only','queued',?10,?11,?11)",
        params![
            task_id,
            task_sequence,
            conversation_id.as_str(),
            auto.spec.instruction,
            auto.spec.workspace_id,
            auto.spec.route_id,
            auto.spec.permission_profile_id,
            auto.spec.profile_revision as i64,
            auto.spec.budget_tokens as i64,
            attempt_id,
            ms(now_ms)?
        ],
    )?;
    tx.execute(
        "INSERT INTO v4_task_attempts(
            attempt_id, task_id, ordinal, run_id, state, admitted_at_ms, finished_at_ms
         ) VALUES (?1,?2,1,?3,'queued',?4,NULL)",
        params![attempt_id, task_id, run_id.as_str(), ms(now_ms)?],
    )?;
    let occurrence_id = format!("occurrence.{}", uuid::Uuid::new_v4());
    let (source_kind, scheduled_at_ms, manual_operation_id) = match &source {
        V4OccurrenceSource::Scheduled { scheduled_at_ms } => {
            ("scheduled", Some(*scheduled_at_ms as i64), None)
        }
        V4OccurrenceSource::Manual { operation_id } => {
            ("manual", None, Some(operation_id.as_str().to_string()))
        }
    };
    tx.execute(
        "INSERT INTO v4_automation_occurrences(
            occurrence_id, automation_id, revision, source_kind, scheduled_at_ms,
            manual_operation_id, task_id, attempt_id, run_id, state, created_at_ms
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,'reserved',?10)",
        params![
            occurrence_id,
            auto.spec.automation_id,
            auto.revision as i64,
            source_kind,
            scheduled_at_ms,
            manual_operation_id,
            task_id,
            attempt_id,
            run_id.as_str(),
            ms(now_ms)?
        ],
    )?;
    let _ = (V4TaskState::Queued, RunState::Queued);
    Ok(V4AutomationOccurrence {
        automation_id: auto.spec.automation_id.clone(),
        revision: auto.revision,
        occurrence_id,
        source,
        task_id,
        attempt_id,
        run_id,
        state: V4OccurrenceState::Reserved,
    })
}

fn overlapping_active(tx: &Transaction<'_>, automation_id: &str) -> Result<bool, StoreError> {
    let hit: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM v4_automation_occurrences
             WHERE automation_id=?1 AND state IN ('reserved','running') LIMIT 1",
            params![automation_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(hit.is_some())
}

fn load_automation(
    conn: &rusqlite::Connection,
    automation_id: &str,
) -> Result<V4Automation, StoreError> {
    let (revision, sequence, spec_json, created_at_ms, updated_at_ms, next_run_at_ms): (
        i64,
        i64,
        String,
        i64,
        i64,
        Option<i64>,
    ) = conn
        .query_row(
            "SELECT revision, sequence, spec_json, created_at_ms, updated_at_ms, next_run_at_ms
             FROM v4_automations WHERE automation_id=?1",
            params![automation_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::AssistantNotFound,
            other => other.into(),
        })?;
    let spec: V4AutomationUpsert = serde_json::from_str(&spec_json)
        .map_err(|_| StoreError::CorruptData("automation spec"))?;
    let auto = V4Automation {
        revision: revision as u64,
        sequence: sequence as u64,
        spec,
        created_at_ms: created_at_ms as u64,
        updated_at_ms: updated_at_ms as u64,
        next_run_at_ms: next_run_at_ms.map(|v| v as u64),
    };
    auto.validate()
        .map_err(|_| StoreError::CorruptData("automation invalid"))?;
    Ok(auto)
}

fn load_occurrence(
    conn: &rusqlite::Connection,
    occurrence_id: &str,
) -> Result<V4AutomationOccurrence, StoreError> {
    let (
        automation_id,
        revision,
        source_kind,
        scheduled_at_ms,
        manual_operation_id,
        task_id,
        attempt_id,
        run_id,
        state,
    ): (
        String,
        i64,
        String,
        Option<i64>,
        Option<String>,
        String,
        String,
        String,
        String,
    ) = conn
        .query_row(
            "SELECT automation_id, revision, source_kind, scheduled_at_ms, manual_operation_id,
                    task_id, attempt_id, run_id, state
             FROM v4_automation_occurrences WHERE occurrence_id=?1",
            params![occurrence_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            },
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => StoreError::AssistantNotFound,
            other => other.into(),
        })?;
    let source = match (source_kind.as_str(), scheduled_at_ms, manual_operation_id) {
        ("scheduled", Some(ms), None) => V4OccurrenceSource::Scheduled {
            scheduled_at_ms: ms as u64,
        },
        ("manual", None, Some(op)) => V4OccurrenceSource::Manual {
            operation_id: op.parse().map_err(|_| StoreError::CorruptData("manual op"))?,
        },
        _ => return Err(StoreError::CorruptData("occurrence source")),
    };
    let state = match state.as_str() {
        "reserved" => V4OccurrenceState::Reserved,
        "running" => V4OccurrenceState::Running,
        "succeeded" => V4OccurrenceState::Succeeded,
        "failed" => V4OccurrenceState::Failed,
        "cancelled" => V4OccurrenceState::Cancelled,
        "interrupted" => V4OccurrenceState::Interrupted,
        "reconciliation_required" => V4OccurrenceState::ReconciliationRequired,
        _ => return Err(StoreError::CorruptData("occurrence state")),
    };
    let occurrence = V4AutomationOccurrence {
        automation_id,
        revision: revision as u64,
        occurrence_id: occurrence_id.into(),
        source,
        task_id,
        attempt_id,
        run_id: run_id
            .parse()
            .map_err(|_| StoreError::CorruptData("run id"))?,
        state,
    };
    occurrence
        .validate()
        .map_err(|_| StoreError::CorruptData("occurrence invalid"))?;
    Ok(occurrence)
}

fn ensure_profile_revision(
    tx: &Transaction<'_>,
    profile_id: &str,
    revision: u64,
    now_ms: u64,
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
    let current: Option<(i64, String, i64)> = tx
        .query_row(
            "SELECT revision, digest, revocation_epoch FROM v4_profile_revisions WHERE profile_id=?1",
            params![profile_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    match current {
        Some((rev, _, _)) if rev as u64 == revision => Ok(()),
        Some((rev, _, _)) if (rev as u64) > revision => Err(StoreError::AssistantConflict),
        Some((rev, digest, epoch)) => {
            if revision != (rev as u64).saturating_add(1) && revision <= rev as u64 {
                return Err(StoreError::AssistantConflict);
            }
            tx.execute(
                "UPDATE v4_profile_revisions SET revision=?2, digest=?3, revocation_epoch=?4, updated_at_ms=?5 WHERE profile_id=?1",
                params![profile_id, revision as i64, digest, epoch, ms(now_ms)?],
            )?;
            Ok(())
        }
        None => {
            let digest = sha_hex(&[profile_id.as_bytes(), b":", revision.to_string().as_bytes()]);
            tx.execute(
                "INSERT INTO v4_profile_revisions(profile_id, revision, digest, revocation_epoch, updated_at_ms)
                 VALUES (?1,?2,?3,0,?4)",
                params![profile_id, revision as i64, digest, ms(now_ms)?],
            )?;
            Ok(())
        }
    }
}

fn next_run_ms(upsert: &V4AutomationUpsert, now_ms: u64) -> Result<Option<u64>, StoreError> {
    if !upsert.enabled {
        return Ok(None);
    }
    Ok(compiled(upsert)?
        .next_after(now_ms)
        .map_err(|_| StoreError::InvalidInput("schedule next"))?
        .map(|o| o.scheduled_at_ms))
}

fn compiled(upsert: &V4AutomationUpsert) -> Result<CompiledSchedule, StoreError> {
    let kind = match &upsert.schedule {
        V4ScheduleKind::Once { at_ms } => ScheduleKind::Once { at_ms: *at_ms },
        V4ScheduleKind::Hourly { minute } => ScheduleKind::Hourly { minute: *minute },
        V4ScheduleKind::Daily { hour, minute } => ScheduleKind::Daily {
            hour: *hour,
            minute: *minute,
        },
        V4ScheduleKind::Weekly {
            weekday,
            hour,
            minute,
        } => ScheduleKind::Weekly {
            weekday: *weekday,
            hour: *hour,
            minute: *minute,
        },
        V4ScheduleKind::Cron { expression } => ScheduleKind::Cron {
            expression: expression.clone(),
        },
    };
    CompiledSchedule::new(&ScheduleSpec {
        kind,
        timezone: upsert.timezone.clone(),
    })
    .map_err(|_| StoreError::InvalidInput("schedule"))
}

fn replay(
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

fn record(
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

fn digest_json<T: serde::Serialize>(value: &T) -> Result<String, StoreError> {
    let body = serde_json::to_vec(value).map_err(|_| StoreError::InvalidInput("auto digest"))?;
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

#[cfg(test)]
#[path = "v4_automations_tests.rs"]
mod tests;
