#![allow(
    dead_code,
    reason = "internal profile storage; remaining admin authority is deliberately unserved"
)]
//! Validated internal profile storage and explicit refusal for unserved admin authority.

use super::super::{RuntimeStore, StoreError};
#[allow(unused_imports)]
use crate::app_core::V4ResourceQuery; // prepared for future admin queries
use crate::app_core::{
    V4ConversationQuery, V4PageQuery, V4PermissionProfile, V4ProfilePut, V4ProfileRevision,
    V4TaskPage,
};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};
const MAX_PROFILE_DOCUMENT_BYTES: usize = 65_536;

impl RuntimeStore {
    pub(crate) fn v4_put_permission_profile(
        &self,
        p: &V4PermissionProfile,
        now: u64,
    ) -> Result<(), StoreError> {
        p.validate()
            .map_err(|_| StoreError::InvalidInput("profile"))?;
        let document = serde_json::to_string(p)?;
        if document.len() > MAX_PROFILE_DOCUMENT_BYTES {
            return Err(StoreError::InvalidInput("profile document bound"));
        }
        let conn = self.conn.lock().expect("lock");
        conn.execute("INSERT INTO assistant_permission_profiles(profile_id, document_json, updated_at_ms) VALUES (?1,?2,?3) ON CONFLICT(profile_id) DO UPDATE SET document_json=excluded.document_json, updated_at_ms=excluded.updated_at_ms", params![&p.profile_id, document, super::ms(now)? ])?;
        Ok(())
    }
    pub(crate) fn v4_permission_profile(
        &self,
        id: &str,
    ) -> Result<V4PermissionProfile, StoreError> {
        let conn = self.conn.lock().expect("lock");
        // CASE bounds materialization in the same SQLite snapshot as lookup.
        let document: Option<Option<String>> = conn.query_row("SELECT CASE WHEN length(CAST(document_json AS BLOB)) BETWEEN 2 AND ?2 THEN document_json ELSE NULL END FROM assistant_permission_profiles WHERE profile_id=?1",params![id,MAX_PROFILE_DOCUMENT_BYTES as i64],|row|row.get(0)).optional()?;
        let document = document
            .ok_or(StoreError::AssistantNotFound)?
            .ok_or(StoreError::CorruptData("profile document bound"))?;
        let profile: V4PermissionProfile = serde_json::from_str(&document)
            .map_err(|_| StoreError::CorruptData("profile document invalid"))?;
        profile
            .validate()
            .map_err(|_| StoreError::CorruptData("profile invalid"))?;
        if profile.profile_id != id {
            return Err(StoreError::CorruptData("profile identity mismatch"));
        }
        Ok(profile)
    }
    pub(crate) fn v4_tasks(&self, query: &V4ConversationQuery) -> Result<V4TaskPage, StoreError> {
        // Conversation-shaped queries are accepted at the legacy stub boundary
        // and projected onto the watermarked page query used by durable tasks.
        let _ = query;
        self.v4_tasks_page(&V4PageQuery {
            after: 0,
            through: None,
            limit: query.limit.max(1),
        })
    }
    // create/list/get/mutate/retry live in `v4_tasks.rs`.
    // upsert/list/toggle/reserve live in `v4_automations.rs`.
    // decide/read action + task events live in `v4_actions.rs` / `v4_events.rs`.

    pub(crate) fn v4_profile_revision(
        &self,
        profile_id: &str,
    ) -> Result<V4ProfileRevision, StoreError> {
        let profile = self.v4_permission_profile(profile_id)?;
        let conn = self.conn.lock().expect("lock");
        let (revision, digest, revocation_epoch): (i64, String, i64) = conn
            .query_row(
                "SELECT revision, digest, revocation_epoch FROM v4_profile_revisions WHERE profile_id=?1",
                params![profile_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
            .ok_or(StoreError::AssistantNotFound)?;
        let revision = V4ProfileRevision {
            profile,
            revision: revision as u64,
            digest,
            revocation_epoch: revocation_epoch as u64,
        };
        revision
            .validate()
            .map_err(|_| StoreError::CorruptData("profile revision"))?;
        Ok(revision)
    }

    pub(crate) fn v4_put_profile(
        &self,
        put: &V4ProfilePut,
        now: u64,
    ) -> Result<V4ProfileRevision, StoreError> {
        put.validate()
            .map_err(|_| StoreError::InvalidInput("profile put"))?;
        self.v4_put_permission_profile(&put.profile, now)?;
        let document = serde_json::to_string(&put.profile)?;
        let digest = Sha256::digest(document.as_bytes())
            .iter()
            .fold(String::with_capacity(64), |mut out, b| {
                use std::fmt::Write;
                let _ = write!(out, "{b:02x}");
                out
            });
        {
            let conn = self.conn.lock().expect("lock");
            let current: Option<i64> = conn
                .query_row(
                    "SELECT revision FROM v4_profile_revisions WHERE profile_id=?1",
                    params![put.profile.profile_id],
                    |row| row.get(0),
                )
                .optional()?;
            let revision = match (current, put.expected_revision) {
                (None, None) => 1i64,
                (Some(rev), Some(expected)) if rev as u64 == expected => rev + 1,
                (Some(_), _) | (None, Some(_)) => return Err(StoreError::AssistantConflict),
            };
            if current.is_none() {
                conn.execute(
                    "INSERT INTO v4_profile_revisions(profile_id, revision, digest, revocation_epoch, updated_at_ms)
                     VALUES (?1,?2,?3,0,?4)",
                    params![put.profile.profile_id, revision, digest, super::ms(now)?],
                )?;
            } else {
                conn.execute(
                    "UPDATE v4_profile_revisions SET revision=?2, digest=?3, updated_at_ms=?4 WHERE profile_id=?1",
                    params![put.profile.profile_id, revision, digest, super::ms(now)?],
                )?;
            }
        }
        self.v4_profile_revision(&put.profile.profile_id)
    }
}

#[cfg(test)]
#[path = "v4_profile_tests.rs"]
mod profile_tests;

#[cfg(test)]
#[path = "v4_unavailable_tests.rs"]
mod unavailable_tests;
