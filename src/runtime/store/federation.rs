//! Durable abbey.v1 federation authority ledgers in `runtime.sqlite`.

use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{RuntimeStore, StoreError};

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn hex_digest(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).expect("json");
    format!("{:x}", Sha256::digest(bytes))
}

fn digest_column(prefixed: &str) -> String {
    prefixed
        .strip_prefix("sha256:")
        .unwrap_or(prefixed)
        .to_owned()
}

impl RuntimeStore {
    /// Idempotent Authorize: identical request_id+digest replays; digest mismatch refuses.
    pub(crate) fn federation_authorize(
        &self,
        request_id: &str,
        parameters_digest: &str,
        parameters: &Value,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((stored_digest, outcome, result_json)) = tx
            .query_row(
                "SELECT parameters_digest, outcome, result_json
                 FROM federation_authorizations WHERE request_id=?1",
                params![request_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
        {
            if stored_digest != parameters_digest {
                return Err(StoreError::IdempotencyConflict);
            }
            let result: Value = serde_json::from_str(&result_json)?;
            let _ = outcome;
            tx.commit()?;
            return Ok(result);
        }
        let intent = json!({
            "request_id": request_id,
            "parameters": parameters,
        });
        let result = json!({
            "authorized": true,
            "request_id": request_id,
            "parameters_digest": parameters_digest,
        });
        tx.execute(
            "INSERT INTO federation_authorizations
             (request_id, parameters_digest, intent_json, outcome, result_json, created_at_ms)
             VALUES (?1, ?2, ?3, 'authorized', ?4, ?5)",
            params![
                request_id,
                parameters_digest,
                intent.to_string(),
                result.to_string(),
                now_ms(),
            ],
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_open_consent(
        &self,
        request_id: &str,
        parameters_digest: &str,
        epoch_id: &str,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = consent_event_replay(&tx, request_id, parameters_digest)? {
            tx.commit()?;
            return Ok(existing);
        }
        let epoch_digest = hex_digest(&json!({"epoch_id": epoch_id, "kind": "open"}));
        let now = now_ms();
        tx.execute(
            "INSERT INTO federation_consent_epochs
             (epoch_id, epoch_digest, state, prior_epoch_digest, opened_at_ms, closed_at_ms)
             VALUES (?1, ?2, 'open', NULL, ?3, NULL)",
            params![epoch_id, epoch_digest, now],
        )?;
        let result = json!({
            "epoch_id": epoch_id,
            "epoch_digest": format!("sha256:{epoch_digest}"),
            "state": "open",
        });
        insert_consent_event(
            &tx,
            epoch_id,
            "open",
            request_id,
            parameters_digest,
            &result,
            now,
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_attest_consent(
        &self,
        request_id: &str,
        parameters_digest: &str,
        epoch_id: &str,
        attestation: &str,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = consent_event_replay(&tx, request_id, parameters_digest)? {
            tx.commit()?;
            return Ok(existing);
        }
        let state: String = tx.query_row(
            "SELECT state FROM federation_consent_epochs WHERE epoch_id=?1",
            params![epoch_id],
            |row| row.get(0),
        )?;
        if state != "open" {
            return Err(StoreError::IdempotencyConflict);
        }
        let now = now_ms();
        let result = json!({
            "epoch_id": epoch_id,
            "attested": true,
            "attestation_digest": format!("sha256:{}", hex_digest(&json!(attestation))),
        });
        insert_consent_event(
            &tx,
            epoch_id,
            "attest",
            request_id,
            parameters_digest,
            &result,
            now,
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_close_consent(
        &self,
        request_id: &str,
        parameters_digest: &str,
        epoch_id: &str,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = consent_event_replay(&tx, request_id, parameters_digest)? {
            tx.commit()?;
            return Ok(existing);
        }
        let now = now_ms();
        let changed = tx.execute(
            "UPDATE federation_consent_epochs
             SET state='closed', closed_at_ms=?2
             WHERE epoch_id=?1 AND state='open'",
            params![epoch_id, now],
        )?;
        if changed != 1 {
            return Err(StoreError::IdempotencyConflict);
        }
        let digest: String = tx.query_row(
            "SELECT epoch_digest FROM federation_consent_epochs WHERE epoch_id=?1",
            params![epoch_id],
            |row| row.get(0),
        )?;
        let result = json!({
            "epoch_id": epoch_id,
            "epoch_digest": format!("sha256:{digest}"),
            "state": "closed",
        });
        insert_consent_event(
            &tx,
            epoch_id,
            "close",
            request_id,
            parameters_digest,
            &result,
            now,
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_resume_consent(
        &self,
        request_id: &str,
        parameters_digest: &str,
        epoch_id: &str,
        prior_epoch_digest: &str,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = consent_event_replay(&tx, request_id, parameters_digest)? {
            tx.commit()?;
            return Ok(existing);
        }
        let (state, digest): (String, String) = tx.query_row(
            "SELECT state, epoch_digest FROM federation_consent_epochs WHERE epoch_id=?1",
            params![epoch_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let expected = digest_column(prior_epoch_digest);
        if digest != expected {
            return Err(StoreError::IdempotencyConflict);
        }
        if state != "closed" {
            return Err(StoreError::IdempotencyConflict);
        }
        let now = now_ms();
        let new_digest = hex_digest(&json!({
            "epoch_id": epoch_id,
            "kind": "resume",
            "prior": expected,
        }));
        tx.execute(
            "UPDATE federation_consent_epochs
             SET state='open', epoch_digest=?2, prior_epoch_digest=?3, closed_at_ms=NULL
             WHERE epoch_id=?1",
            params![epoch_id, new_digest, expected],
        )?;
        let result = json!({
            "epoch_id": epoch_id,
            "epoch_digest": format!("sha256:{new_digest}"),
            "state": "open",
            "resumed_from": format!("sha256:{expected}"),
        });
        insert_consent_event(
            &tx,
            epoch_id,
            "resume",
            request_id,
            parameters_digest,
            &result,
            now,
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_cognize(
        &self,
        request_id: &str,
        parameters_digest: &str,
        epoch_id: &str,
        input: &str,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((stored_digest, output_json)) = tx
            .query_row(
                "SELECT parameters_digest, output_json FROM federation_cognitions
                 WHERE request_id=?1",
                params![request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        {
            if stored_digest != parameters_digest {
                return Err(StoreError::IdempotencyConflict);
            }
            let result: Value = serde_json::from_str(&output_json)?;
            tx.commit()?;
            return Ok(result);
        }
        let state: String = tx
            .query_row(
                "SELECT state FROM federation_consent_epochs WHERE epoch_id=?1",
                params![epoch_id],
                |row| row.get(0),
            )
            .map_err(|_| StoreError::AssistantNotFound)?;
        if state != "open" {
            return Err(StoreError::IdempotencyConflict);
        }
        // Bounded local cognition stub: echo a digest-bound summary, no provider call.
        let bounded: String = input.chars().take(4_096).collect();
        let output = json!({
            "epoch_id": epoch_id,
            "summary": bounded,
            "provider": "local-stub",
        });
        let output_digest = hex_digest(&output);
        let result = json!({
            "output": output,
            "output_digest": format!("sha256:{output_digest}"),
        });
        tx.execute(
            "INSERT INTO federation_cognitions
             (request_id, epoch_id, parameters_digest, output_digest, output_json, outcome, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, 'ok', ?6)",
            params![
                request_id,
                epoch_id,
                parameters_digest,
                output_digest,
                result.to_string(),
                now_ms(),
            ],
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_propose_episode(
        &self,
        request_id: &str,
        parameters_digest: &str,
        payload: &Value,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((stored_digest, proposal_id, state)) = tx
            .query_row(
                "SELECT parameters_digest, proposal_id, state FROM federation_episode_proposals
                 WHERE request_id=?1",
                params![request_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
        {
            if stored_digest != parameters_digest {
                return Err(StoreError::IdempotencyConflict);
            }
            let result = json!({
                "proposal_id": proposal_id,
                "state": state,
                "committed": state == "committed",
            });
            tx.commit()?;
            return Ok(result);
        }
        let proposal_id = format!("ep-{}", hex_digest(payload));
        let result = json!({
            "proposal_id": proposal_id,
            "state": "proposed",
            "committed": false,
        });
        tx.execute(
            "INSERT INTO federation_episode_proposals
             (proposal_id, request_id, parameters_digest, payload_json, state, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'proposed', ?5)",
            params![
                proposal_id,
                request_id,
                parameters_digest,
                payload.to_string(),
                now_ms(),
            ],
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_retrieve_episodes(&self, limit: usize) -> Result<Value, StoreError> {
        let conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let limit = limit.clamp(1, 128) as i64;
        let mut stmt = conn.prepare(
            "SELECT proposal_id, state, payload_json FROM federation_episode_proposals
             ORDER BY created_at_ms DESC LIMIT ?1",
        )?;
        let rows = stmt
            .query_map(params![limit], |row| {
                Ok(json!({
                    "proposal_id": row.get::<_, String>(0)?,
                    "state": row.get::<_, String>(1)?,
                    "payload": serde_json::from_str::<Value>(&row.get::<_, String>(2)?)
                        .unwrap_or(Value::Null),
                }))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(json!({ "episodes": rows, "committed_only": false }))
    }

    pub(crate) fn federation_apply_manifest(
        &self,
        request_id: &str,
        parameters_digest: &str,
        parameters: &Value,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((stored_digest, effect_json)) = tx
            .query_row(
                "SELECT parameters_digest, effect_json FROM federation_manifest_applies
                 WHERE request_id=?1",
                params![request_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
        {
            if stored_digest != parameters_digest {
                return Err(StoreError::IdempotencyConflict);
            }
            let result: Value = serde_json::from_str(&effect_json)?;
            tx.commit()?;
            return Ok(result);
        }
        let intent = json!({
            "phase": "intent",
            "parameters": parameters,
        });
        // Local effect is recording the apply against the live capability digest.
        let effect = json!({
            "phase": "effect",
            "applied": true,
            "parameters_digest": parameters_digest,
            "intent_recorded": true,
        });
        tx.execute(
            "INSERT INTO federation_manifest_applies
             (request_id, parameters_digest, intent_json, effect_json, outcome, created_at_ms)
             VALUES (?1, ?2, ?3, ?4, 'applied', ?5)",
            params![
                request_id,
                parameters_digest,
                intent.to_string(),
                effect.to_string(),
                now_ms(),
            ],
        )?;
        tx.commit()?;
        Ok(effect)
    }

    pub(crate) fn federation_propose_change(
        &self,
        request_id: &str,
        parameters_digest: &str,
        change_id: &str,
        parameters: &Value,
    ) -> Result<Value, StoreError> {
        self.federation_change_transition(
            request_id,
            parameters_digest,
            change_id,
            "proposed",
            None,
            parameters,
        )
    }

    pub(crate) fn federation_approve_change(
        &self,
        request_id: &str,
        parameters_digest: &str,
        change_id: &str,
    ) -> Result<Value, StoreError> {
        self.federation_change_transition(
            request_id,
            parameters_digest,
            change_id,
            "approved",
            Some("proposed"),
            &json!({}),
        )
    }

    pub(crate) fn federation_execute_change(
        &self,
        request_id: &str,
        parameters_digest: &str,
        change_id: &str,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some((stored_digest, state, effect_json, executed_digest)) = tx
            .query_row(
                "SELECT parameters_digest, state, effect_json, executed_digest
                 FROM federation_changes WHERE change_id=?1",
                params![change_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, Option<String>>(3)?,
                    ))
                },
            )
            .optional()?
        {
            if state == "ambiguous" {
                // Never replay an ambiguous effect.
                return Err(StoreError::IdempotencyConflict);
            }
            if state == "executed" {
                if let Some(effect) = effect_json {
                    let result: Value = serde_json::from_str(&effect)?;
                    let _ = (stored_digest, executed_digest, request_id, parameters_digest);
                    tx.commit()?;
                    return Ok(result);
                }
            }
        }
        let state: String = tx.query_row(
            "SELECT state FROM federation_changes WHERE change_id=?1",
            params![change_id],
            |row| row.get(0),
        )?;
        if state != "approved" {
            return Err(StoreError::IdempotencyConflict);
        }
        let effect = json!({
            "change_id": change_id,
            "executed": true,
            "best_effort_executors_registered": false,
        });
        let executed_digest = hex_digest(&effect);
        let result = json!({
            "change_id": change_id,
            "state": "executed",
            "executed_digest": format!("sha256:{executed_digest}"),
            "effect": effect,
        });
        let now = now_ms();
        tx.execute(
            "UPDATE federation_changes
             SET state='executed', effect_json=?2, executed_digest=?3, updated_at_ms=?4,
                 request_id=?5, parameters_digest=?6
             WHERE change_id=?1 AND state='approved'",
            params![
                change_id,
                result.to_string(),
                executed_digest,
                now,
                request_id,
                parameters_digest,
            ],
        )?;
        tx.commit()?;
        Ok(result)
    }

    pub(crate) fn federation_compensate_change(
        &self,
        request_id: &str,
        parameters_digest: &str,
        change_id: &str,
        executed_digest: &str,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, stored_digest): (String, Option<String>) = tx.query_row(
            "SELECT state, executed_digest FROM federation_changes WHERE change_id=?1",
            params![change_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if state != "executed" {
            return Err(StoreError::IdempotencyConflict);
        }
        let expected = digest_column(executed_digest);
        if stored_digest.as_deref() != Some(expected.as_str()) {
            return Err(StoreError::IdempotencyConflict);
        }
        let now = now_ms();
        tx.execute(
            "UPDATE federation_changes
             SET state='compensated', updated_at_ms=?2, request_id=?3, parameters_digest=?4
             WHERE change_id=?1 AND state='executed'",
            params![change_id, now, request_id, parameters_digest],
        )?;
        tx.commit()?;
        Ok(json!({
            "change_id": change_id,
            "state": "compensated",
            "executed_digest": format!("sha256:{expected}"),
        }))
    }

    fn federation_change_transition(
        &self,
        request_id: &str,
        parameters_digest: &str,
        change_id: &str,
        new_state: &str,
        required_prior: Option<&str>,
        parameters: &Value,
    ) -> Result<Value, StoreError> {
        let mut conn = self.conn.lock().expect("runtime sqlite lock poisoned");
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing = tx
            .query_row(
                "SELECT state, parameters_digest FROM federation_changes WHERE change_id=?1",
                params![change_id],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        let now = now_ms();
        match (existing, required_prior) {
            (None, None) if new_state == "proposed" => {
                tx.execute(
                    "INSERT INTO federation_changes
                     (change_id, request_id, parameters_digest, state, intent_json,
                      effect_json, executed_digest, created_at_ms, updated_at_ms)
                     VALUES (?1, ?2, ?3, 'proposed', ?4, NULL, NULL, ?5, ?5)",
                    params![
                        change_id,
                        request_id,
                        parameters_digest,
                        parameters.to_string(),
                        now,
                    ],
                )?;
            }
            (Some((state, _)), Some(prior)) if state == prior && new_state == "approved" => {
                tx.execute(
                    "UPDATE federation_changes
                     SET state='approved', updated_at_ms=?2, request_id=?3, parameters_digest=?4
                     WHERE change_id=?1 AND state=?5",
                    params![change_id, now, request_id, parameters_digest, prior],
                )?;
            }
            (Some((state, stored_digest)), None)
                if new_state == "proposed" && state == "proposed" =>
            {
                if stored_digest != parameters_digest {
                    return Err(StoreError::IdempotencyConflict);
                }
            }
            _ => return Err(StoreError::IdempotencyConflict),
        }
        tx.commit()?;
        Ok(json!({
            "change_id": change_id,
            "state": new_state,
        }))
    }
}

fn consent_event_replay(
    tx: &rusqlite::Transaction<'_>,
    request_id: &str,
    parameters_digest: &str,
) -> Result<Option<Value>, StoreError> {
    let row = tx
        .query_row(
            "SELECT parameters_digest, payload_json FROM federation_consent_events
             WHERE request_id=?1",
            params![request_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    match row {
        None => Ok(None),
        Some((stored, payload)) if stored == parameters_digest => {
            Ok(Some(serde_json::from_str(&payload)?))
        }
        Some(_) => Err(StoreError::IdempotencyConflict),
    }
}

fn insert_consent_event(
    tx: &rusqlite::Transaction<'_>,
    epoch_id: &str,
    kind: &str,
    request_id: &str,
    parameters_digest: &str,
    payload: &Value,
    now: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO federation_consent_events
         (epoch_id, kind, request_id, parameters_digest, payload_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            epoch_id,
            kind,
            request_id,
            parameters_digest,
            payload.to_string(),
            now,
        ],
    )?;
    Ok(())
}
