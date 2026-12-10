//! Cooperative cancellation board for in-flight MCP requests.
//!
//! MCP `notifications/cancelled` names a previously issued request id. The
//! board maps that id onto an [`abi_agent_runtime::CancellationToken`] so a
//! worker can stop at the next poll without being killed.
//!
//! Race tolerance:
//! - A cancel for an unknown id is ignored.
//! - A cancel that arrives after stdio has queued a request frame but before
//!   [`CancelBoard::begin`] latches until begin, so mid-flight cancel on the
//!   concurrent stdin reader cannot miss the token.
//! - A cancel for an already-finished id is ignored.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use abi_agent_runtime::CancellationToken;
use serde_json::Value;

/// Shared map of in-flight request ids to cooperative cancel tokens.
#[derive(Clone, Default)]
pub struct CancelBoard {
    inner: Arc<Mutex<Board>>,
}

#[derive(Default)]
struct Board {
    inflight: HashMap<String, CancellationToken>,
    /// Request ids observed on the stdio reader before `begin`.
    expected: HashSet<String>,
    /// Cancels that arrived after `expect` and before `begin`.
    pending: HashSet<String>,
}

impl CancelBoard {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Mark that a request frame with `id` has been read and will call
    /// [`Self::begin`] shortly (stdio concurrent reader).
    pub fn expect(&self, id: &Value) {
        let key = id_key(id);
        let mut guard = self.lock();
        guard.expected.insert(key);
    }

    /// Register `id` as in-flight and return the token the worker must poll.
    ///
    /// Replacing an existing entry cancels the previous token first so a
    /// leaked worker cannot outlive its slot. A cancel that latched via
    /// [`Self::expect`] pre-trips the new token.
    pub fn begin(&self, id: &Value) -> CancellationToken {
        let key = id_key(id);
        let token = CancellationToken::new();
        let mut guard = self.lock();
        guard.expected.remove(&key);
        if guard.pending.remove(&key) {
            token.cancel();
        }
        if let Some(previous) = guard.inflight.insert(key, token.clone()) {
            previous.cancel();
        }
        token
    }

    /// Mark `request_id` cancelled. Returns whether an in-flight or expected
    /// entry existed (including a latched pending cancel).
    pub fn cancel(&self, request_id: &Value) -> bool {
        let key = id_key(request_id);
        let mut guard = self.lock();
        if let Some(token) = guard.inflight.get(&key) {
            token.cancel();
            return true;
        }
        if guard.expected.contains(&key) {
            guard.pending.insert(key);
            return true;
        }
        false
    }

    /// Drop the in-flight entry after the worker finishes or is abandoned.
    pub fn finish(&self, id: &Value) {
        let key = id_key(id);
        let mut guard = self.lock();
        guard.inflight.remove(&key);
        guard.expected.remove(&key);
        guard.pending.remove(&key);
    }

    /// Test helper: whether `id` currently has an in-flight token.
    #[cfg(test)]
    #[must_use]
    pub fn is_inflight(&self, id: &Value) -> bool {
        self.lock().inflight.contains_key(&id_key(id))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Board> {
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

    #[test]
    fn cancel_before_begin_latches_when_expected() {
        let board = CancelBoard::new();
        let id = json!(42);
        board.expect(&id);
        assert!(board.cancel(&id), "expected ids accept a pending cancel");
        let token = board.begin(&id);
        assert!(
            token.is_cancelled(),
            "begin must observe a cancel that won the race"
        );
        board.finish(&id);
    }
}
