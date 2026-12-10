//! Durable training-operation ledger.
//!
//! `ManageTraining` mutates this ledger and consent-gated dispatch state only.
//! It never mutates model weights. Record identifiers are opaque and
//! domain-separated so raw memory record ids never cross this surface.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use super::{RuntimeStore, StoreError};
use crate::app_core::V3TrainingStart;

const MAX_ID_BYTES: usize = 128;
const MAX_TRAINING_OPERATIONS: i64 = 4_096;
const MAX_REFUSE_REASON_BYTES: usize = 256;
const DATASET_REF_DOMAIN: &[u8] = b"abbey:v3-training-dataset:v1\0";

/// Durable training-operation states. Transitions are monotonic and single-use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrainingState {
    Prepared,
    Running,
    Evaluated,
    Promoted,
    Refused,
    Cancelled,
    Interrupted,
}

impl TrainingState {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Prepared => "prepared",
            Self::Running => "running",
            Self::Evaluated => "evaluated",
            Self::Promoted => "promoted",
            Self::Refused => "refused",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
        }
    }

    fn parse(value: &str) -> Result<Self, StoreError> {
        match value {
            "prepared" => Ok(Self::Prepared),
            "running" => Ok(Self::Running),
            "evaluated" => Ok(Self::Evaluated),
            "promoted" => Ok(Self::Promoted),
            "refused" => Ok(Self::Refused),
            "cancelled" => Ok(Self::Cancelled),
            "interrupted" => Ok(Self::Interrupted),
            _ => Err(StoreError::CorruptData("invalid training operation state")),
        }
    }

    const fn terminal(self) -> bool {
        matches!(
            self,
            Self::Promoted | Self::Refused | Self::Cancelled | Self::Interrupted
        )
    }
}

/// One sanitized durable training operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrainingOperation {
    pub operation_id: String,
    pub dataset_ref: String,
    pub base_model_id: String,
    pub base_revision: String,
    pub seed: u64,
    pub state: TrainingState,
    pub refuse_reason: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

impl RuntimeStore {
    /// Create one prepared training operation; operation IDs are never reusable.
    pub fn create_training_operation(
        &self,
        start: &V3TrainingStart,
        now_ms: u64,
    ) -> Result<TrainingOperation, StoreError> {
        start
            .validate()
            .map_err(|_| StoreError::InvalidInput("invalid training start"))?;
        let created = i64::try_from(now_ms)
            .map_err(|_| StoreError::InvalidInput("training operation time exceeds i64"))?;
        let dataset_ref = opaque_dataset_ref(&start.dataset_id);
        // Full u64 range as decimal text — SQLite INTEGER cannot hold all u64 seeds.
        let seed = start.seed.to_string();
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let count = conn.query_row("SELECT COUNT(*) FROM training_operations", [], |row| {
            row.get::<_, i64>(0)
        })?;
        if count >= MAX_TRAINING_OPERATIONS {
            return Err(StoreError::TrainingOperationCapacity);
        }
        let changed = conn.execute(
            "INSERT INTO training_operations(
                operation_id, dataset_ref, base_model_id, base_revision, seed,
                state, refuse_reason, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, 'prepared', '', ?6, ?6)",
            params![
                start.operation_id,
                dataset_ref,
                start.base_model_id,
                start.base_revision,
                seed,
                created
            ],
        );
        match changed {
            Ok(1) => row_by_id(&conn, &start.operation_id)?
                .ok_or(StoreError::CorruptData("new training operation disappeared")),
            Err(error) if is_unique(&error) => Err(StoreError::TrainingOperationConflict),
            Err(error) => Err(error.into()),
            Ok(_) => Err(StoreError::CorruptData("training operation insert count")),
        }
    }

    /// Read one training operation by its exact opaque ID.
    pub fn training_operation(
        &self,
        operation_id: &str,
    ) -> Result<TrainingOperation, StoreError> {
        validate_id(operation_id)?;
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        row_by_id(&conn, operation_id)?
            .ok_or_else(|| StoreError::TrainingOperationNotFound(operation_id.to_owned()))
    }

    /// Advance a training operation through its strict state machine.
    pub fn transition_training_operation(
        &self,
        operation_id: &str,
        to: TrainingState,
        now_ms: u64,
    ) -> Result<TrainingOperation, StoreError> {
        self.transition_training_operation_with_reason(operation_id, to, "", now_ms)
    }

    /// Advance a training operation and optionally record a refuse reason.
    pub fn transition_training_operation_with_reason(
        &self,
        operation_id: &str,
        to: TrainingState,
        refuse_reason: &str,
        now_ms: u64,
    ) -> Result<TrainingOperation, StoreError> {
        validate_id(operation_id)?;
        if refuse_reason.len() > MAX_REFUSE_REASON_BYTES
            || refuse_reason.chars().any(|ch| ch.is_control())
        {
            return Err(StoreError::InvalidInput("invalid training refuse reason"));
        }
        if to == TrainingState::Refused && refuse_reason.is_empty() {
            return Err(StoreError::InvalidInput(
                "refused training requires a typed reason",
            ));
        }
        if to != TrainingState::Refused && !refuse_reason.is_empty() {
            return Err(StoreError::InvalidInput(
                "refuse reason only applies to refused training",
            ));
        }
        let updated = i64::try_from(now_ms)
            .map_err(|_| StoreError::InvalidInput("training operation time exceeds i64"))?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction()?;
        let current = row_by_id(&tx, operation_id)?
            .ok_or_else(|| StoreError::TrainingOperationNotFound(operation_id.to_owned()))?;
        if current.state.terminal() || !permitted(current.state, to) || now_ms < current.updated_at_ms
        {
            return Err(StoreError::TrainingOperationConflict);
        }
        tx.execute(
            "UPDATE training_operations
             SET state=?2, refuse_reason=?3, updated_at_ms=?4
             WHERE operation_id=?1",
            params![operation_id, to.as_str(), refuse_reason, updated],
        )?;
        let record = row_by_id(&tx, operation_id)?.ok_or(StoreError::CorruptData(
            "transitioned training operation disappeared",
        ))?;
        tx.commit()?;
        Ok(record)
    }

    /// Mark every running training operation interrupted; never retries them.
    pub fn recover_training_operations(&self, now_ms: u64) -> Result<u32, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let recovered = recover_running_on(&mut conn, now_ms)?;
        u32::try_from(recovered)
            .map_err(|_| StoreError::CorruptData("training recovery count exceeds u32"))
    }
}

pub(super) fn recover_running_on(
    conn: &mut Connection,
    updated_at_ms: u64,
) -> Result<usize, StoreError> {
    let updated = i64::try_from(updated_at_ms)
        .map_err(|_| StoreError::InvalidInput("training operation time exceeds i64"))?;
    let changed = conn.execute(
        "UPDATE training_operations
         SET state='interrupted', updated_at_ms=MAX(updated_at_ms, ?1)
         WHERE state='running'",
        [updated],
    )?;
    Ok(changed)
}

/// Domain-separated opaque dataset reference. Never a raw memory record id.
#[must_use]
pub fn opaque_dataset_ref(dataset_id: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(DATASET_REF_DOMAIN);
    hasher.update(dataset_id.as_bytes());
    let digest = hasher.finalize();
    let mut encoded = String::with_capacity(4 + digest.len() * 2);
    encoded.push_str("trn-");
    for byte in digest {
        use std::fmt::Write as _;
        write!(encoded, "{byte:02x}").expect("writing to a String cannot fail");
    }
    encoded
}

fn permitted(from: TrainingState, to: TrainingState) -> bool {
    matches!(
        (from, to),
        (TrainingState::Prepared, TrainingState::Running)
            | (TrainingState::Prepared, TrainingState::Refused)
            | (TrainingState::Prepared, TrainingState::Cancelled)
            | (TrainingState::Running, TrainingState::Evaluated)
            | (TrainingState::Running, TrainingState::Refused)
            | (TrainingState::Running, TrainingState::Cancelled)
            | (TrainingState::Running, TrainingState::Interrupted)
            | (TrainingState::Evaluated, TrainingState::Promoted)
            | (TrainingState::Evaluated, TrainingState::Refused)
            | (TrainingState::Evaluated, TrainingState::Cancelled)
    )
}

fn validate_id(value: &str) -> Result<(), StoreError> {
    if value.is_empty()
        || value.len() > MAX_ID_BYTES
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
    {
        return Err(StoreError::InvalidInput(
            "invalid training operation identifier",
        ));
    }
    Ok(())
}

fn row_by_id(
    conn: &Connection,
    operation_id: &str,
) -> Result<Option<TrainingOperation>, StoreError> {
    conn.query_row(
        "SELECT operation_id, dataset_ref, base_model_id, base_revision, seed,
                state, refuse_reason, created_at_ms, updated_at_ms
         FROM training_operations WHERE operation_id=?1",
        [operation_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, i64>(7)?,
                row.get::<_, i64>(8)?,
            ))
        },
    )
    .optional()?
    .map(|row| {
        Ok(TrainingOperation {
            operation_id: row.0,
            dataset_ref: row.1,
            base_model_id: row.2,
            base_revision: row.3,
            seed: parse_seed_text(&row.4)?,
            state: TrainingState::parse(&row.5)?,
            refuse_reason: row.6,
            created_at_ms: u64::try_from(row.7)
                .map_err(|_| StoreError::CorruptData("invalid training creation time"))?,
            updated_at_ms: u64::try_from(row.8)
                .map_err(|_| StoreError::CorruptData("invalid training update time"))?,
        })
    })
    .transpose()
}

fn parse_seed_text(value: &str) -> Result<u64, StoreError> {
    if value.is_empty()
        || value.len() > 20
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err(StoreError::CorruptData("invalid training seed"));
    }
    value
        .parse::<u64>()
        .map_err(|_| StoreError::CorruptData("invalid training seed"))
}

fn is_unique(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_PRIMARYKEY
                || code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
    )
}

#[cfg(test)]
#[path = "training_ops_tests.rs"]
mod tests;
