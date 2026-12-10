//! Emergency stop for in-flight personal `shell.exec` calls.
//!
//! Each running exec registers a [`CancellationToken`]. [`emergency_stop`]
//! cancels every registered token so the supervisor tears down the whole
//! process group. Tokens are removed when the exec finishes.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

use crate::runtime::CancellationToken;

/// Global registry of in-flight personal shell executions.
fn registry() -> &'static Mutex<HashMap<String, CancellationToken>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, CancellationToken>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Register `token` for `exec_id`. Returns false if the id is already live
/// (callers must mint unique ids).
pub(crate) fn register(exec_id: impl Into<String>, token: CancellationToken) -> bool {
    let mut guard = registry().lock().expect("personal shell stop registry");
    use std::collections::hash_map::Entry;
    match guard.entry(exec_id.into()) {
        Entry::Vacant(slot) => {
            slot.insert(token);
            true
        }
        Entry::Occupied(_) => false,
    }
}

/// Drop the registration for a finished exec. Idempotent.
pub(crate) fn unregister(exec_id: &str) {
    let mut guard = registry().lock().expect("personal shell stop registry");
    guard.remove(exec_id);
}

/// Cancel every in-flight personal shell exec. Returns how many were signalled.
#[must_use]
pub(crate) fn emergency_stop() -> usize {
    let guard = registry().lock().expect("personal shell stop registry");
    let mut n = 0usize;
    for token in guard.values() {
        token.cancel();
        n = n.saturating_add(1);
    }
    n
}

/// How many execs are currently registered (test/observability helper).
#[must_use]
pub(crate) fn active_count() -> usize {
    registry()
        .lock()
        .expect("personal shell stop registry")
        .len()
}

/// Test-only: clear the registry between hermetic cases.
#[cfg(test)]
pub(crate) fn reset_for_tests() {
    registry()
        .lock()
        .expect("personal shell stop registry")
        .clear();
}

/// Test-only: exclusive lock so parallel lib tests cannot cancel each other's
/// in-flight execs through the process-wide registry.
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emergency_stop_cancels_every_registered_token() {
        let _lock = test_lock();
        reset_for_tests();
        let a = CancellationToken::new();
        let b = CancellationToken::new();
        assert!(register("a", a.clone()));
        assert!(register("b", b.clone()));
        assert_eq!(active_count(), 2);
        assert_eq!(emergency_stop(), 2);
        assert!(a.is_cancelled());
        assert!(b.is_cancelled());
        unregister("a");
        unregister("b");
        assert_eq!(active_count(), 0);
        reset_for_tests();
    }

    #[test]
    fn duplicate_exec_ids_are_refused() {
        let _lock = test_lock();
        reset_for_tests();
        assert!(register("dup", CancellationToken::new()));
        assert!(!register("dup", CancellationToken::new()));
        unregister("dup");
        reset_for_tests();
    }
}
