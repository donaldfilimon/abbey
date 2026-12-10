//! Durable protocol-v4 action decisions (migration 12).

use super::{RuntimeStore, StoreError, ms};
use crate::app_core::{
    V4Action, V4ActionDecision, V4ActionDecisionKind, V4ActionDecisionReceipt, V4ActionQuery,
    V4ActionState,
};
use rusqlite::{OptionalExtension, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

impl RuntimeStore {
    pub(crate) fn v4_put_action(&self, action: &V4Action, now_ms: u64) -> Result<(), StoreError> {
        action
            .validate()
            .map_err(|_| StoreError::InvalidInput("action"))?;
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO v4_actions(
                action_id, task_id, attempt_id, run_id, revision, operation_id, resource_label,
                preview_digest, input_digest, target_digest, binding_digest, expires_at_ms, state
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                action.action_id,
                action.task_id,
                action.attempt_id,
                action.run_id.as_str(),
                action.revision as i64,
                action.operation_id,
                action.resource_label,
                action.preview_digest,
                action.input_digest,
                action.target_digest,
                action.binding_digest,
                ms(action.expires_at_ms)?,
                action_state_sql(action.state),
            ],
        )?;
        let _ = now_ms;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn v4_action(&self, query: &V4ActionQuery) -> Result<V4Action, StoreError> {
        query
            .validate()
            .map_err(|_| StoreError::InvalidInput("action query"))?;
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        load_action(&conn, &query.task_id, &query.attempt_id, &query.action_id)
    }

    pub(crate) fn v4_decide_action(
        &self,
        decision: &V4ActionDecision,
        now_ms: u64,
    ) -> Result<V4ActionDecisionReceipt, StoreError> {
        decision
            .validate()
            .map_err(|_| StoreError::InvalidInput("action decision"))?;
        let request_digest = {
            let body = serde_json::to_vec(decision)
                .map_err(|_| StoreError::InvalidInput("decision digest"))?;
            sha_hex(&body)
        };
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = replay_decision(&tx, decision.decision_id.as_str(), &request_digest)?
        {
            let receipt = existing;
            tx.commit()?;
            return Ok(receipt);
        }
        let action = load_action(
            &tx,
            &decision.task_id,
            &decision.attempt_id,
            &decision.action_id,
        )?;
        if action.revision != decision.expected_revision {
            return Err(StoreError::AssistantConflict);
        }
        if action.preview_digest != decision.preview_digest {
            return Err(StoreError::AssistantConflict);
        }
        let prior: Option<(String, Option<i64>)> = tx
            .query_row(
                "SELECT kind, revoked_at_ms FROM v4_action_decisions WHERE action_id=?1",
                params![decision.action_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        if let Some((_, Some(_))) = prior {
            return Err(StoreError::InvalidInput("decision revoked"));
        }
        if let Some((kind, None)) = prior {
            let same = match (kind.as_str(), decision.kind) {
                ("approve", V4ActionDecisionKind::Approve)
                | ("deny", V4ActionDecisionKind::Deny) => true,
                _ => false,
            };
            if !same {
                return Err(StoreError::IdempotencyConflict);
            }
        }
        let applied_revision = decision.expected_revision + 1;
        let kind = match decision.kind {
            V4ActionDecisionKind::Approve => "approve",
            V4ActionDecisionKind::Deny => "deny",
        };
        let state = match decision.kind {
            V4ActionDecisionKind::Approve => "approved",
            V4ActionDecisionKind::Deny => "denied",
        };
        tx.execute(
            "UPDATE v4_actions SET revision=?2, state=?3 WHERE action_id=?1",
            params![decision.action_id, applied_revision as i64, state],
        )?;
        tx.execute(
            "INSERT INTO v4_action_decisions(
                decision_id, action_id, task_id, attempt_id, expected_revision, preview_digest,
                kind, applied_revision, created_at_ms, revoked_at_ms
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,NULL)
             ON CONFLICT(action_id) DO NOTHING",
            params![
                decision.decision_id.as_str(),
                decision.action_id,
                decision.task_id,
                decision.attempt_id,
                decision.expected_revision as i64,
                decision.preview_digest,
                kind,
                applied_revision as i64,
                ms(now_ms)?
            ],
        )?;
        // Record decision operation for identical replay.
        tx.execute(
            "INSERT INTO v4_admin_operations(operation_id, kind, request_digest, resource_id, created_at_ms)
             VALUES (?1,'action_decide',?2,?3,?4)
             ON CONFLICT(operation_id) DO NOTHING",
            params![
                decision.decision_id.as_str(),
                request_digest,
                decision.action_id,
                ms(now_ms)?
            ],
        )?;
        let receipt = V4ActionDecisionReceipt {
            decision: decision.clone(),
            applied_revision,
        };
        receipt
            .validate()
            .map_err(|_| StoreError::CorruptData("decision receipt"))?;
        tx.commit()?;
        Ok(receipt)
    }

    pub(crate) fn v4_revoke_action_decision(
        &self,
        action_id: &str,
        now_ms: u64,
    ) -> Result<(), StoreError> {
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let changed = conn.execute(
            "UPDATE v4_action_decisions SET revoked_at_ms=?2
             WHERE action_id=?1 AND revoked_at_ms IS NULL",
            params![action_id, ms(now_ms)?],
        )?;
        if changed == 0 {
            return Err(StoreError::AssistantNotFound);
        }
        Ok(())
    }
}

fn load_action(
    conn: &rusqlite::Connection,
    task_id: &str,
    attempt_id: &str,
    action_id: &str,
) -> Result<V4Action, StoreError> {
    let row: Result<
        (
            String,
            String,
            String,
            String,
            i64,
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
            String,
        ),
        _,
    > = conn.query_row(
        "SELECT action_id, task_id, attempt_id, run_id, revision, operation_id, resource_label,
                preview_digest, input_digest, target_digest, binding_digest, expires_at_ms, state
         FROM v4_actions WHERE action_id=?1 AND task_id=?2 AND attempt_id=?3",
        params![action_id, task_id, attempt_id],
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
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
                row.get(12)?,
            ))
        },
    );
    let (
        action_id,
        task_id,
        attempt_id,
        run_id,
        revision,
        operation_id,
        resource_label,
        preview_digest,
        input_digest,
        target_digest,
        binding_digest,
        expires_at_ms,
        state,
    ) = row.map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => StoreError::AssistantNotFound,
        other => other.into(),
    })?;
    let action = V4Action {
        action_id,
        task_id,
        attempt_id,
        run_id: run_id
            .parse()
            .map_err(|_| StoreError::CorruptData("run id"))?,
        revision: revision as u64,
        operation_id,
        resource_label,
        preview_digest,
        input_digest,
        target_digest,
        binding_digest,
        expires_at_ms: expires_at_ms as u64,
        state: parse_action_state(&state)?,
    };
    action
        .validate()
        .map_err(|_| StoreError::CorruptData("action invalid"))?;
    Ok(action)
}

fn replay_decision(
    tx: &Transaction<'_>,
    decision_id: &str,
    request_digest: &str,
) -> Result<Option<V4ActionDecisionReceipt>, StoreError> {
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT kind, request_digest FROM v4_admin_operations WHERE operation_id=?1",
            params![decision_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((kind, digest)) if kind == "action_decide" && digest == request_digest => {
            let (action_id, task_id, attempt_id, expected, preview, kind, applied): (
                String,
                String,
                String,
                i64,
                String,
                String,
                i64,
            ) = tx.query_row(
                "SELECT action_id, task_id, attempt_id, expected_revision, preview_digest, kind, applied_revision
                 FROM v4_action_decisions WHERE decision_id=?1",
                params![decision_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )?;
            let kind = match kind.as_str() {
                "approve" => V4ActionDecisionKind::Approve,
                "deny" => V4ActionDecisionKind::Deny,
                _ => return Err(StoreError::CorruptData("decision kind")),
            };
            Ok(Some(V4ActionDecisionReceipt {
                decision: V4ActionDecision {
                    action_id,
                    task_id,
                    attempt_id,
                    expected_revision: expected as u64,
                    preview_digest: preview,
                    decision_id: decision_id
                        .parse()
                        .map_err(|_| StoreError::CorruptData("decision id"))?,
                    kind,
                },
                applied_revision: applied as u64,
            }))
        }
        Some(_) => Err(StoreError::IdempotencyConflict),
    }
}

fn action_state_sql(state: V4ActionState) -> &'static str {
    match state {
        V4ActionState::AwaitingApproval => "awaiting_approval",
        V4ActionState::Approved => "approved",
        V4ActionState::Denied => "denied",
        V4ActionState::Running => "running",
        V4ActionState::Succeeded => "succeeded",
        V4ActionState::Failed => "failed",
        V4ActionState::Interrupted => "interrupted",
        V4ActionState::Uncertain => "uncertain",
    }
}

fn parse_action_state(v: &str) -> Result<V4ActionState, StoreError> {
    match v {
        "awaiting_approval" => Ok(V4ActionState::AwaitingApproval),
        "approved" => Ok(V4ActionState::Approved),
        "denied" => Ok(V4ActionState::Denied),
        "running" => Ok(V4ActionState::Running),
        "succeeded" => Ok(V4ActionState::Succeeded),
        "failed" => Ok(V4ActionState::Failed),
        "interrupted" => Ok(V4ActionState::Interrupted),
        "uncertain" => Ok(V4ActionState::Uncertain),
        _ => Err(StoreError::CorruptData("action state")),
    }
}

fn sha_hex(body: &[u8]) -> String {
    Sha256::digest(body)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            use std::fmt::Write;
            let _ = write!(out, "{b:02x}");
            out
        })
}

#[cfg(test)]
#[path = "v4_actions_tests.rs"]
mod tests;
