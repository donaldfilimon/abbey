//! Durable protocol-v4 task event pages (migration 12).

use super::{RuntimeStore, StoreError, ms};
use crate::app_core::{
    V4TaskEvent, V4TaskEventKind, V4TaskEventPage, V4TaskEventQuery, V4TaskState,
};
use rusqlite::{Transaction, TransactionBehavior, params};

impl RuntimeStore {
    pub(crate) fn v4_append_task_event(
        &self,
        event: &V4TaskEvent,
    ) -> Result<(), StoreError> {
        event
            .validate()
            .map_err(|_| StoreError::InvalidInput("task event"))?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let kind_json = serde_json::to_string(&event.kind)
            .map_err(|_| StoreError::InvalidInput("event kind"))?;
        tx.execute(
            "INSERT INTO v4_task_events(
                task_id, sequence, revision, attempt_id, run_id, timestamp_ms, kind_json
             ) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                event.task_id,
                event.sequence as i64,
                event.revision as i64,
                event.attempt_id,
                event.run_id.as_str(),
                ms(event.timestamp_ms)?,
                kind_json
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn v4_task_events(
        &self,
        query: &V4TaskEventQuery,
    ) -> Result<V4TaskEventPage, StoreError> {
        query
            .validate()
            .map_err(|_| StoreError::InvalidInput("task event query"))?;
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let page = query.page.clone();
        let ceiling = page.through.map(|v| v as i64).unwrap_or(i64::MAX);
        let mut stmt = conn.prepare(
            "SELECT sequence, revision, attempt_id, run_id, timestamp_ms, kind_json
             FROM v4_task_events
             WHERE task_id=?1 AND sequence > ?2 AND sequence <= ?3
             ORDER BY sequence ASC LIMIT ?4",
        )?;
        let rows: Vec<(i64, i64, String, String, i64, String)> = stmt
            .query_map(
                params![
                    query.task_id,
                    page.after as i64,
                    ceiling,
                    page.limit as i64
                ],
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
            )?
            .collect::<Result<_, _>>()?;
        let mut events = Vec::new();
        let mut through = page.after;
        for (sequence, revision, attempt_id, run_id, timestamp_ms, kind_json) in rows {
            let kind: V4TaskEventKind = serde_json::from_str(&kind_json)
                .map_err(|_| StoreError::CorruptData("event kind"))?;
            let event = V4TaskEvent {
                task_id: query.task_id.clone(),
                revision: revision as u64,
                sequence: sequence as u64,
                attempt_id,
                run_id: run_id
                    .parse()
                    .map_err(|_| StoreError::CorruptData("run id"))?,
                timestamp_ms: timestamp_ms as u64,
                kind,
            };
            event
                .validate()
                .map_err(|_| StoreError::CorruptData("task event"))?;
            through = through.max(event.sequence);
            events.push(event);
        }
        let page = V4TaskEventPage {
            task_id: query.task_id.clone(),
            after: page.after,
            through,
            events,
        };
        page.validate()
            .map_err(|_| StoreError::CorruptData("task event page"))?;
        Ok(page)
    }
}

/// Helper used by tests to seed a watermarked event stream for a task attempt.
pub(crate) fn append_state_changed(
    tx: &Transaction<'_>,
    task_id: &str,
    attempt_id: &str,
    run_id: &str,
    sequence: u64,
    revision: u64,
    state: V4TaskState,
    timestamp_ms: u64,
) -> Result<(), StoreError> {
    let kind = V4TaskEventKind::StateChanged { state };
    let kind_json =
        serde_json::to_string(&kind).map_err(|_| StoreError::InvalidInput("event kind"))?;
    tx.execute(
        "INSERT INTO v4_task_events(
            task_id, sequence, revision, attempt_id, run_id, timestamp_ms, kind_json
         ) VALUES (?1,?2,?3,?4,?5,?6,?7)",
        params![
            task_id,
            sequence as i64,
            revision as i64,
            attempt_id,
            run_id,
            ms(timestamp_ms)?,
            kind_json
        ],
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "v4_events_tests.rs"]
mod tests;
