//! Cooperative cancellation board for in-flight MCP requests.
//!
//! MCP `notifications/cancelled` names a previously issued request id. The
//! board maps that id onto an [`abi_agent_runtime::CancellationToken`] so a
//! worker can stop at the next poll without being killed. A cancel that names
//! an unknown or already-finished id is ignored — race-tolerant by design.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use abi_agent_runtime::CancellationToken;
use serde_json::Value;

/// Shared map of in-flight request ids to cooperative cancel tokens.
#[derive(Clone, Default)]
pub struct CancelBoard {
    inner: Arc<Mutex<HashMap<String, CancellationToken>>>,
}

impl CancelBoard {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Register `id` as in-flight and return the token the worker must poll.
    ///
    /// Replacing an existing entry cancels the previous token first so a
    /// leaked worker cannot outlive its slot.
    pub fn begin(&self, id: &Value) -> CancellationToken {
        let key = id_key(id);
        let token = CancellationToken::new();
        let mut guard = self.lock();
        if let Some(previous) = guard.insert(key, token.clone()) {
            previous.cancel();
        }
        token
    }

    /// Mark `request_id` cancelled. Returns whether an in-flight entry existed.
    pub fn cancel(&self, request_id: &Value) -> bool {
        let key = id_key(request_id);
        let guard = self.lock();
        match guard.get(&key) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }

    /// Drop the in-flight entry after the worker finishes or is abandoned.
    pub fn finish(&self, id: &Value) {
        self.lock().remove(&id_key(id));
    }

    /// Test helper: whether `id` currently has an in-flight token.
    #[cfg(test)]
    #[must_use]
    pub fn is_inflight(&self, id: &Value) -> bool {
        self.lock().contains_key(&id_key(id))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Stable map key for a JSON-RPC id (string / number / null).
fn id_key(id: &Value) -> String {
    match id {
        Value::String(text) => format!("s:{text}"),
        Value::Number(number) => format!("n:{number}"),
        Value::Null => "null".to_owned(),
        other => format!("x:{other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn cancel_latches_an_inflight_token() {
        let board = CancelBoard::new();
        let id = json!(7);
        let token = board.begin(&id);
        assert!(board.is_inflight(&id));
        assert!(board.cancel(&id));
        assert!(token.is_cancelled());
        board.finish(&id);
        assert!(!board.is_inflight(&id));
        assert!(!board.cancel(&id), "unknown ids are ignored");
    }
}
