//! Durable protocol-v3 poll-event cursor (migration 13).

use super::{RuntimeStore, StoreError};
use crate::app_core::{V3EventPage, V3EventRecord, V3OperationStatus, V3PageQuery};
use rusqlite::{OptionalExtension, params};

fn ms(value: u64) -> Result<i64, StoreError> {
    i64::try_from(value).map_err(|_| StoreError::InvalidInput("timestamp"))
}

impl RuntimeStore {
    pub(crate) fn v3_append_poll_event(
        &self,
        operation: &V3OperationStatus,
        now_ms: u64,
    ) -> Result<u64, StoreError> {
        operation
            .validate()
            .map_err(|_| StoreError::InvalidInput("v3 poll operation"))?;
        let body = serde_json::to_string(operation)
            .map_err(|_| StoreError::InvalidInput("v3 poll json"))?;
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let sequence: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sequence), 0)+1 FROM v3_poll_events",
            [],
            |row| row.get(0),
        )?;
        conn.execute(
            "INSERT INTO v3_poll_events(sequence, operation_json, created_at_ms)
             VALUES (?1,?2,?3)",
            params![sequence, body, ms(now_ms)?],
        )?;
        Ok(sequence as u64)
    }

    pub(crate) fn v3_poll_events(&self, query: &V3PageQuery) -> Result<V3EventPage, StoreError> {
        query
            .validate()
            .map_err(|_| StoreError::InvalidInput("v3 poll page"))?;
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let snapshot: i64 = conn.query_row(
            "SELECT COALESCE(MAX(sequence), 0) FROM v3_poll_events",
            [],
            |row| row.get(0),
        )?;
        let snapshot = snapshot as u64;
        let through = query.through.unwrap_or(snapshot);
        if through > snapshot || query.after > through {
            return Err(StoreError::InvalidInput("v3 poll watermark"));
        }
        // A non-zero after cursor must name an exact retained sequence so a
        // foreign page cannot continue into this stream.
        if query.after > 0 {
            let known: Option<i64> = conn
                .query_row(
                    "SELECT 1 FROM v3_poll_events WHERE sequence=?1",
                    params![query.after as i64],
                    |row| row.get(0),
                )
                .optional()?;
            if known.is_none() {
                return Err(StoreError::InvalidInput("v3 poll cursor"));
            }
        }
        let available = through.saturating_sub(query.after);
        let take = available.min(u64::from(query.limit));
        let mut stmt = conn.prepare(
            "SELECT sequence, operation_json FROM v3_poll_events
             WHERE sequence > ?1 AND sequence <= ?2
             ORDER BY sequence ASC LIMIT ?3",
        )?;
        let rows: Vec<(i64, String)> = stmt
            .query_map(
                params![query.after as i64, through as i64, take as i64],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<Result<_, _>>()?;
        let mut events = Vec::new();
        for (sequence, operation_json) in rows {
            let operation: V3OperationStatus = serde_json::from_str(&operation_json)
                .map_err(|_| StoreError::CorruptData("v3 poll operation"))?;
            operation
                .validate()
                .map_err(|_| StoreError::CorruptData("v3 poll operation invalid"))?;
            events.push(V3EventRecord {
                sequence: sequence as u64,
                operation,
            });
        }
        let page = V3EventPage {
            after: query.after,
            through,
            events,
        };
        page.validate()
            .map_err(|_| StoreError::CorruptData("v3 poll page"))?;
        Ok(page)
    }
}
